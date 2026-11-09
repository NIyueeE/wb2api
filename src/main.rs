//! The `wb2api` command line.
//!
//! The binary has one long-running mode (`serve`) and three one-shot modes
//! (`login`, `accounts`, `welfare`). Until the gateway modules land, running
//! with no subcommand prints the resolved configuration, which is the fastest
//! way to check that the environment is being read the way an operator expects.

use clap::Parser;

/// A workbuddy.cn gateway: `OpenAI`- and Claude-compatible endpoints plus
/// automated daily welfare claiming.
#[derive(Debug, Parser)]
#[command(name = "wb2api", version, about, long_about = None)]
struct Cli {
    /// The accounts directory.
    #[arg(long, env = "WB_ACCOUNTS_DIR", default_value = "accounts")]
    accounts_dir: std::path::PathBuf,
}

fn main() {
    let cli = Cli::parse();
    let mut settings = wb2api::Settings::from_env();
    if cli.accounts_dir.as_os_str() != "accounts" {
        settings.accounts_dir = cli.accounts_dir;
    }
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
    match wb2api::AccountStore::open(&settings.accounts_dir) {
        Ok(store) => println!("  accounts        {}", store.len()),
        Err(err) => {
            eprintln!(
                "wb2api: cannot read {}: {err}",
                settings.accounts_dir.display()
            );
            std::process::exit(1);
        }
    }
}
