//! The `wb2api` command line.
//!
//! The binary has one long-running mode (`serve`) and three one-shot modes
//! (`login`, `accounts`, `refresh`). Because the gateway is headless, `login`
//! drives the whole device-code flow from the terminal: it prints the
//! authorization URL, polls until the browser approves, and stores the account.

use clap::{Parser, Subcommand};

use wb2api::account::Account;
use wb2api::auth::AuthFlow;
use wb2api::config::Settings;
use wb2api::http::HttpClient;
use wb2api::realm::Realm;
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

    /// The command to run; defaults to printing the resolved configuration.
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the gateway: the HTTP API plus the background welfare loop.
    Serve {
        /// The interface to bind.
        #[arg(long, env = "WB_HOST")]
        host: Option<String>,
        /// The port to bind.
        #[arg(long, env = "WB_PORT")]
        port: Option<u16>,
    },
    /// Sign an account in through the device-code flow.
    Login {
        /// The region to sign in to.
        #[arg(long, default_value = "cn")]
        realm: String,
        /// The platform string the upstream records.
        #[arg(long, default_value = "CLI")]
        platform: String,
    },
    /// List the stored accounts.
    Accounts,
    /// Refresh one account's access token, or every account that needs it.
    Refresh {
        /// The account uid; defaults to every account that needs it.
        uid: Option<String>,
    },
    /// Run one welfare cycle by hand.
    Welfare {
        /// Only this account; defaults to every task-enabled China account.
        #[arg(long)]
        uid: Option<String>,
        /// Report progress without claiming the rewards.
        #[arg(long)]
        no_claim: bool,
    },
}

fn main() {
    init_tracing();
    let cli = Cli::parse();
    let mut settings = Settings::from_env();
    settings.accounts_dir = cli.accounts_dir;
    // The China conversation base is a process-wide setting: every command that
    // talks to the upstream has to see the same host, or a login would land on
    // one host and a chat request on another.
    wb2api::realm::set_cn_chat_base(&std::env::var("WB_CN_CHAT_UPSTREAM").unwrap_or_default());

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("wb2api: cannot start the async runtime: {err}");
            std::process::exit(1);
        }
    };

    let outcome = match cli.command {
        None => {
            print_configuration(&settings);
            Ok(())
        }
        Some(Command::Serve { host, port }) => runtime.block_on(serve(&settings, host, port)),
        Some(Command::Login { realm, platform }) => {
            runtime.block_on(login(&settings, &realm, &platform))
        }
        Some(Command::Accounts) => list_accounts(&settings),
        Some(Command::Refresh { uid }) => runtime.block_on(refresh(&settings, uid.as_deref())),
        Some(Command::Welfare { uid, no_claim }) => {
            runtime.block_on(welfare(&settings, uid.as_deref(), !no_claim))
        }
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
/// without a wall of connection chatter.
fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("wb2api=info,warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

/// Prints the resolved configuration.
fn print_configuration(settings: &Settings) {
    println!(
        "wb2api {} — resolved configuration",
        env!("CARGO_PKG_VERSION")
    );
    println!("  bind            {}", settings.bind_address());
    println!("  accounts dir    {}", settings.accounts_dir.display());
    println!("  config file     {}", settings.config_path().display());
    println!("  api keys        {}", settings.api_keys.len());
    println!("  max concurrent  {}", settings.max_concurrent_chat);
    println!(
        "  welfare         {}",
        if settings.welfare_enabled {
            "on"
        } else {
            "off"
        }
    );
    println!(
        "  welfare gap     {:.2}s",
        settings.welfare_gap.as_secs_f64()
    );
    println!("  checkin hours   {:?}", settings.scheduler.checkin_hours);
    match AccountStore::open(&settings.accounts_dir) {
        Ok(store) => println!("  accounts        {}", store.len()),
        Err(err) => eprintln!(
            "  accounts        unreadable ({}): {err}",
            settings.accounts_dir.display()
        ),
    }
}

/// Runs one welfare cycle over the selected accounts.
async fn welfare(settings: &Settings, uid: Option<&str>, claim: bool) -> wb2api::error::Result<()> {
    let client = HttpClient::new()?;
    let runner = wb2api::welfare::WelfareRunner::with_gap(client, settings.welfare_gap);
    let store = AccountStore::open(&settings.accounts_dir)?;
    let targets: Vec<Account> = match uid {
        Some(uid) => store
            .get(uid)
            .cloned()
            .map(|account| vec![account])
            .unwrap_or_default(),
        None => store
            .task_accounts()
            .into_iter()
            .filter(|account| account.realm_enum() == Realm::Cn)
            .cloned()
            .collect(),
    };
    if targets.is_empty() {
        println!("no task-enabled China accounts — run `wb2api login --realm cn`");
        return Ok(());
    }
    let mut store = store;
    for mut account in targets {
        let label = if account.nickname.is_empty() {
            account.uid.clone()
        } else {
            account.nickname.clone()
        };
        println!("== {label} ({})", account.uid);
        match runner.run(&mut account, claim).await {
            Ok(report) => {
                for line in &report.logs {
                    println!("   {line}");
                }
                if let Err(err) = store.update(&account.uid, |stored| {
                    stored.last_checkin.clone_from(&account.last_checkin);
                    stored
                        .last_activity_report
                        .clone_from(&account.last_activity_report);
                }) {
                    eprintln!("wb2api: cannot persist the account state: {err}");
                }
            }
            Err(err) => eprintln!(
                "wb2api: the welfare cycle failed for {}: {err}",
                account.uid
            ),
        }
    }
    Ok(())
}

/// Runs the gateway until the process is asked to stop.
async fn serve(
    settings: &Settings,
    host: Option<String>,
    port: Option<u16>,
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
    // One pool shared by the API layer and the channel: two pools over the same
    // directory would each keep their own selection state and their own view of
    // an account added at runtime.
    let pool = std::sync::Arc::new(wb2api::pool::AccountPool::new(store));
    let channel = std::sync::Arc::new(wb2api::upstream::WorkBuddyChannel::new(
        std::sync::Arc::clone(&pool),
        settings.account_slot_wait,
    ));
    let state = wb2api::api::AppState::with_pool(
        std::sync::Arc::new(settings.clone()),
        std::sync::Arc::clone(&pool),
        channel,
    );

    let router = wb2api::api::router(state);
    let listener = tokio::net::TcpListener::bind(settings.bind_address())
        .await
        .map_err(|err| {
            wb2api::error::Error::Io(std::io::Error::other(format!(
                "cannot bind {}: {err}",
                settings.bind_address()
            )))
        })?;
    tracing::info!("wb2api listening on {}", settings.bind_address());
    println!(
        "wb2api: serving {} account(s) from {} on {}",
        accounts,
        settings.accounts_dir.display(),
        settings.bind_address()
    );
    if settings.api_keys.is_empty() {
        println!(
            "wb2api: no API key configured — the gateway is open; set WB_API_KEYS to close it"
        );
    }

    let shutdown = tokio_util::sync::CancellationToken::new();
    let scheduler_shutdown = shutdown.clone();
    let scheduler_pool = std::sync::Arc::clone(&pool);
    let scheduler_settings = std::sync::Arc::new(settings.clone());
    let scheduler = tokio::spawn(async move {
        wb2api::scheduler::Scheduler::new(scheduler_settings, scheduler_pool)
            .run(scheduler_shutdown)
            .await
    });

    let server = axum::serve(listener, router).with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("shutdown signal received");
    });
    let outcome = server.await;
    shutdown.cancel();
    let _ = scheduler.await;
    outcome.map_err(|err| wb2api::error::Error::Io(std::io::Error::other(err.to_string())))?;
    println!("wb2api: stopped");
    Ok(())
}

/// Runs the device-code login and stores the account.
async fn login(settings: &Settings, realm: &str, platform: &str) -> wb2api::error::Result<()> {
    let realm = Realm::parse(realm);
    let client = HttpClient::new()?;
    let flow = AuthFlow::new(client);
    let account = flow.run_to_completion(realm, platform).await?;
    let mut store = AccountStore::open(&settings.accounts_dir)?;
    store.upsert(account.clone())?;
    let name = if account.nickname.is_empty() {
        account.uid.as_str()
    } else {
        account.nickname.as_str()
    };
    println!(
        "wb2api: signed in as {name} ({}) in the {realm} region",
        account.uid
    );
    Ok(())
}

/// Lists the stored accounts with their live state.
fn list_accounts(settings: &Settings) -> wb2api::error::Result<()> {
    let store = AccountStore::open(&settings.accounts_dir)?;
    if store.is_empty() {
        println!("no accounts yet — run `wb2api login --realm cn`");
        return Ok(());
    }
    for account in store.accounts() {
        let state = if account.is_ready() {
            "ready".to_owned()
        } else {
            account.unavailable_reason()
        };
        let name = if account.nickname.is_empty() {
            account.uid.chars().take(8).collect::<String>()
        } else {
            account.nickname.clone()
        };
        println!(
            "{:<28} {:<6} {:<10} {}",
            name, account.realm, account.product, state
        );
    }
    Ok(())
}

/// Refreshes the access token of one or every account.
async fn refresh(settings: &Settings, uid: Option<&str>) -> wb2api::error::Result<()> {
    let client = HttpClient::new()?;
    let flow = AuthFlow::new(client);
    let mut store = AccountStore::open(&settings.accounts_dir)?;
    let targets: Vec<String> = match uid {
        Some(uid) => vec![uid.to_owned()],
        None => store
            .accounts()
            .iter()
            .filter(|account| account.needs_refresh())
            .map(|account| account.uid.clone())
            .collect(),
    };
    if targets.is_empty() {
        println!("nothing to refresh");
        return Ok(());
    }
    for target in targets {
        let Some(mut account) = store.get(&target).cloned() else {
            eprintln!("wb2api: no account with uid {target}");
            continue;
        };
        match flow.refresh(&mut account).await {
            Ok(()) => {
                store.update(&account.uid, |stored| {
                    *stored = account.clone();
                })?;
                println!("wb2api: refreshed {}", account.uid);
            }
            Err(err) => {
                let expired = account.token_expired;
                store.update(&target, |stored| {
                    stored.token_expired = expired;
                })?;
                eprintln!("wb2api: refresh failed for {target}: {err}");
            }
        }
    }
    Ok(())
}
