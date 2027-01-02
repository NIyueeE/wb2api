//! The `wb2api` command line.
//!
//! The binary has one mode: `serve`. Everything an operator can do — sign an
//! account in, list the pool, refresh a token, run a welfare cycle — is an HTTP
//! route on the running service, because the service is meant to stay up. A
//! one-shot subcommand would have to be re-run against a process that is already
//! holding the accounts in memory, which is exactly the state a CLI cannot see.

use clap::{Parser, Subcommand};

use wb2api::config::Settings;
use wb2api::pool::AccountPool;
use wb2api::store::AccountStore;

/// A workbuddy.cn gateway: `OpenAI`- and Claude-compatible endpoints plus
/// automated daily welfare claiming.
#[derive(Debug, Parser)]
#[command(name = "wb2api", version, about, long_about = None)]
struct Cli {
    /// The accounts directory.
    #[arg(
        long,
        env = "WB_ACCOUNTS_DIR",
        global = true,
        default_value = "accounts"
    )]
    accounts_dir: std::path::PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the gateway: the HTTP API, the admin routes and the welfare loop.
    Serve {
        /// The interface to bind.
        #[arg(long, env = "WB_HOST")]
        host: Option<String>,
        /// The port to bind.
        #[arg(long, env = "WB_PORT")]
        port: Option<u16>,
    },
}

fn main() {
    // The ring is built before the subscriber is installed, because the
    // subscriber's job is to feed it; the same ring is handed to the router
    // further down, which is what makes the log readable over HTTP. It is not
    // called `ring` because a crate of that name is already in scope.
    let log_ring = wb2api::observe::LogRing::new();
    init_tracing(&log_ring);
    let cli = Cli::parse();
    let settings = Settings::from_env_with_accounts_dir(cli.accounts_dir);
    // The China conversation base is a process-wide setting: every request that
    // talks to the upstream has to see the same host, or a login would land on
    // one host and a chat request on another.
    wb2api::realm::set_cn_chat_base(&std::env::var("WB_CN_CHAT_UPSTREAM").unwrap_or_default());
    // The billing host moves with the conversation host: a credit snapshot and
    // a chat request have to describe the same upstream, or an operator reads a
    // balance from one machine and spends against another.
    wb2api::realm::set_cn_billing_base(
        &std::env::var("WB_CN_BILLING_UPSTREAM").unwrap_or_default(),
    );

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("wb2api: cannot start the async runtime: {err}");
            std::process::exit(1);
        }
    };

    let outcome = match cli.command {
        Command::Serve { host, port } => runtime.block_on(serve(&settings, host, port, &log_ring)),
    };
    if let Err(err) = outcome {
        eprintln!("wb2api: {err}");
        std::process::exit(1);
    }
}

/// Installs the tracing subscriber.
///
/// `RUST_LOG` wins when set; otherwise the gateway logs at `info` and its
/// dependencies stay quiet, so an operator sees the gateway's own progress
/// without a wall of connection chatter. The same events are copied into the
/// ring, which is the log the admin routes serve — one log, two readers.
fn init_tracing(ring: &wb2api::observe::LogRing) {
    use tracing_subscriber::EnvFilter;
    use tracing_subscriber::prelude::*;
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("wb2api=info,warn"));
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(wb2api::observe::RingLayer::new(ring.clone()))
        .try_init();
}

/// Runs the gateway until the process is asked to stop.
async fn serve(
    settings: &Settings,
    host: Option<String>,
    port: Option<u16>,
    log_ring: &wb2api::observe::LogRing,
) -> wb2api::error::Result<()> {
    let mut settings = settings.clone();
    if let Some(host) = host {
        settings.host = host;
    }
    if let Some(port) = port {
        settings.port = port;
    }
    let store = AccountStore::open(&settings.accounts_dir)?;
    let accounts = store.len();
    // One pool shared by the API layer, the channel and the admin routes: three
    // pools over the same directory would each keep their own selection state and
    // their own view of an account added at runtime.
    let pool = std::sync::Arc::new(AccountPool::with_mode(store, settings.pool_mode));
    // One throttle registry, shared by the channel that records into it and the
    // admin routes that read it: a panel shows what dispatch is acting on.
    let throttles = std::sync::Arc::new(wb2api::throttle::Throttles::default());
    // One quota registry, shared by the channel that records into it and the
    // admin routes that read it.
    let quotas = std::sync::Arc::new(wb2api::throttle::Quotas::default());
    let channel = std::sync::Arc::new(
        wb2api::upstream::WorkBuddyChannel::new(
            std::sync::Arc::clone(&pool),
            settings.account_slot_wait,
        )
        .with_throttles(std::sync::Arc::clone(&throttles))
        .with_quotas(std::sync::Arc::clone(&quotas)),
    );
    // Bind before minting or touching the admin password. A port conflict must
    // fail without writing a first-start password nobody saw: the next start
    // would find the stored bootstrap record, print nothing, and lock the
    // operator out of their own panel.
    let listener = tokio::net::TcpListener::bind(settings.bind_address())
        .await
        .map_err(|err| {
            wb2api::error::Error::Io(std::io::Error::other(format!(
                "cannot bind {}: {err}",
                settings.bind_address()
            )))
        })?;
    // The admin password is loaded — or minted, on the very first start — before
    // the router exists, because the router's state holds it.
    let (password, minted) = wb2api::password::PasswordRecord::load_or_bootstrap(
        &settings.accounts_dir,
    )
    .map_err(|err| {
        wb2api::error::Error::Io(std::io::Error::other(format!(
            "cannot prepare the admin password in {}: {err}",
            settings.accounts_dir.display()
        )))
    })?;
    let state = wb2api::api::AppState::with_pool(
        std::sync::Arc::new(settings.clone()),
        std::sync::Arc::clone(&pool),
        channel,
    )
    .with_password(password)
    .with_logs(log_ring.clone())
    .with_stats(std::sync::Arc::new(wb2api::stats::Stats::new()))
    .with_throttles(std::sync::Arc::clone(&throttles))
    // Stream pumps record quota windows through the API state; the dispatcher
    // consults its own registry before leasing. Both must be the same one.
    .with_quotas(std::sync::Arc::clone(&quotas))
    .with_model_list(settings.advertised_models.clone());
    let still_bootstrap = state
        .password
        .lock()
        .is_ok_and(|record| record.is_bootstrap());

    let router = wb2api::api::router(state);
    tracing::info!("wb2api listening on {}", settings.bind_address());
    print_startup_notices(&settings, accounts, minted.as_deref(), still_bootstrap);

    let shutdown = tokio_util::sync::CancellationToken::new();
    let scheduler_shutdown = shutdown.clone();
    let scheduler_pool = std::sync::Arc::clone(&pool);
    let scheduler_settings = std::sync::Arc::new(settings.clone());
    let scheduler = tokio::spawn(async move {
        wb2api::scheduler::Scheduler::new(scheduler_settings, scheduler_pool)
            .run(scheduler_shutdown)
            .await
    });

    let server = axum::serve(listener, router).with_graceful_shutdown(shutdown_signal());
    let outcome = server.await;
    shutdown.cancel();
    let _ = scheduler.await;
    outcome.map_err(|err| wb2api::error::Error::Io(std::io::Error::other(err.to_string())))?;
    println!("wb2api: stopped");
    Ok(())
}

/// Resolves when the process is asked to stop: Ctrl+C on every platform and
/// SIGTERM on Unix, which is what a service manager or container runtime sends.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    tracing::info!("shutdown signal received");
}

/// Prints the one-time start notices: address, open API, missing admin key and
/// the minted bootstrap password (or the non-loopback warning while it remains).
fn print_startup_notices(
    settings: &Settings,
    accounts: usize,
    minted: Option<&str>,
    still_bootstrap: bool,
) {
    println!(
        "wb2api: serving {accounts} account(s) from {} on {}",
        settings.accounts_dir.display(),
        settings.bind_address()
    );
    println!(
        "wb2api: control panel at http://{}/",
        settings.bind_address()
    );
    let panel = wb2api::panel::PanelStore::open(&settings.accounts_dir);
    let api_open = settings.api_keys.is_empty() && !panel.api_keys_managed();
    if api_open {
        println!(
            "wb2api: API is open — no API key is configured; create one in the control panel or set WB_API_KEYS"
        );
    }
    if settings.admin_keys.is_empty() {
        println!(
            "wb2api: no admin key configured — the panel signs in with the admin password; set WB_ADMIN_KEYS for automation keys"
        );
    }
    if let Some(minted) = minted {
        println!("wb2api: no admin password was set, so one was generated. It is shown once:");
        println!("wb2api:   {minted}");
        println!(
            "wb2api: sign in with POST /admin/session {{\"password\":\"…\"}}, then change it with POST /admin/password"
        );
    } else if still_bootstrap {
        warn_bootstrap_password(settings);
    }
}

/// Warns when the first-start password is still in use.
///
/// Only worth saying when the gateway is reachable from somewhere other than
/// this machine: on a loopback bind the exposure is whoever already has the
/// shell, and repeating the warning on every start trains an operator to ignore
/// it.
fn warn_bootstrap_password(settings: &Settings) {
    let loopback = matches!(settings.host.as_str(), "127.0.0.1" | "localhost" | "::1");
    if loopback {
        return;
    }
    println!(
        "wb2api: warning — the admin password has never been changed and this gateway binds {}",
        settings.bind_address()
    );
    println!("wb2api: warning — change it with POST /admin/password before you leave it reachable");
}
