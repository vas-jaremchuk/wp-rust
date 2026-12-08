//! Install an empty WordPress 6.8 database.
//!
//! Connection settings come from the same environment variables as
//! `wp-config.php` (`DB_NAME`, `DB_USER`, `DB_PASSWORD`, `DB_HOST`,
//! `DB_CHARSET`, `WP_TABLE_PREFIX`). The site arguments are flags.

use std::env;
use std::process::ExitCode;
use wp_db::Db;
use wp_db::install::{InstallParams, install};

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "usage: wp-install --url URL --title TITLE --admin-user USER --admin-password PASSWORD --admin-email EMAIL [--public 1|0] [--sample-content 1|0]"
        );
        return ExitCode::SUCCESS;
    }
    match run(&args).await {
        Ok(()) => {
            println!("installed");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("wp-install: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let params = InstallParams {
        url: flag(args, "--url")?,
        title: flag(args, "--title")?,
        admin_user: flag(args, "--admin-user")?,
        admin_password: flag(args, "--admin-password")?,
        admin_email: flag(args, "--admin-email")?,
        public: optional_bool(args, "--public")?.unwrap_or(true),
        sample_content: optional_bool(args, "--sample-content")?.unwrap_or(true),
    };
    let known = [
        "--url",
        "--title",
        "--admin-user",
        "--admin-password",
        "--admin-email",
        "--public",
        "--sample-content",
    ];
    for (index, arg) in args.iter().enumerate() {
        if arg.starts_with("--") && !known.contains(&arg.as_str()) {
            return Err(format!("unknown argument {arg}").into());
        }
        if known.contains(&arg.as_str()) && args.get(index + 1).is_none() {
            return Err(format!("missing value for {arg}").into());
        }
    }
    let config = wp_db::Config::from_env()?;
    let db = Db::connect(&config).await?;
    install(&db, params).await?;
    Ok(())
}

fn flag(args: &[String], name: &str) -> Result<String, String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].clone())
        .ok_or_else(|| format!("missing {name}"))
}

fn optional_bool(args: &[String], name: &str) -> Result<Option<bool>, String> {
    let Some(value) = args
        .windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].as_str())
    else {
        return Ok(None);
    };
    match value {
        "1" | "true" | "yes" => Ok(Some(true)),
        "0" | "false" | "no" => Ok(Some(false)),
        _ => Err(format!("{name} must be 1 or 0")),
    }
}
