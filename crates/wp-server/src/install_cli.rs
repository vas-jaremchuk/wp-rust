//! `wp-server install`: create a site in the database named by `DB_*`.
//!
//! The admin password comes from `--admin-password` or from one line on
//! stdin. It is not printed. On success the command prints the admin login URL.

use std::io::{self, Write};
use std::process::ExitCode;
use wp_core::user::validate_username;
use wp_db::Db;
use wp_db::install::{InstallParams, install};

const USAGE: &str = "\
usage: wp-server install --url URL --title TITLE --admin-user USER --admin-email EMAIL [--admin-password PASSWORD] [--sample-content]";

struct InstallArgs {
    url: String,
    title: String,
    admin_user: String,
    admin_email: String,
    /// `None` reads one line from stdin.
    password: Option<String>,
    sample_content: bool,
}

pub async fn run(args: Vec<String>) -> ExitCode {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let parsed = match parse(&args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("wp-server: {err}");
            return ExitCode::FAILURE;
        }
    };
    let password = match &parsed.password {
        Some(password) => password.clone(),
        None => match prompt_password() {
            Ok(password) => password,
            Err(err) => {
                eprintln!("wp-server: {err}");
                return ExitCode::FAILURE;
            }
        },
    };
    match install_site(&parsed, password).await {
        Ok(login_url) => {
            println!("{login_url}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("wp-server: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn install_site(args: &InstallArgs, admin_password: String) -> Result<String, wp_db::Error> {
    // WordPress's installer rejects a login `sanitize_user` would change.
    // `wp_db::install` still strips and keeps going, which would create a
    // different account than the one the operator typed.
    reject_invalid_username(&args.admin_user)?;
    let params = InstallParams {
        title: args.title.clone(),
        url: args.url.clone(),
        admin_user: args.admin_user.clone(),
        admin_email: args.admin_email.clone(),
        admin_password,
        public: true,
        sample_content: args.sample_content,
    };
    let config = wp_db::Config::from_env()?;
    let db = Db::connect(&config).await?;
    install(&db, params).await?;
    let url = match crate::load_site(&db).await {
        Ok(site) => site.url,
        Err(_) => args.url.trim().trim_end_matches('/').to_string(),
    };
    Ok(format!("{}/wp-login.php", url.trim_end_matches('/')))
}

fn parse(args: &[String]) -> Result<InstallArgs, String> {
    let mut url = None;
    let mut title = None;
    let mut admin_user = None;
    let mut admin_email = None;
    let mut password = None;
    let mut sample_content = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--sample-content" {
            sample_content = true;
            index += 1;
            continue;
        }
        if matches!(
            arg.as_str(),
            "--url" | "--title" | "--admin-user" | "--admin-email" | "--admin-password"
        ) {
            let Some(value) = args.get(index + 1) else {
                return Err(format!("missing value for {arg}"));
            };
            match arg.as_str() {
                "--url" => url = Some(value.clone()),
                "--title" => title = Some(value.clone()),
                "--admin-user" => admin_user = Some(value.clone()),
                "--admin-email" => admin_email = Some(value.clone()),
                "--admin-password" => password = Some(value.clone()),
                _ => {}
            }
            index += 2;
            continue;
        }
        if arg.starts_with("--") {
            return Err(format!("unknown argument {arg}"));
        }
        return Err("unexpected argument".into());
    }
    Ok(InstallArgs {
        url: url.ok_or("missing --url")?,
        title: title.ok_or("missing --title")?,
        admin_user: admin_user.ok_or("missing --admin-user")?,
        admin_email: admin_email.ok_or("missing --admin-email")?,
        password,
        sample_content,
    })
}

fn reject_invalid_username(username: &str) -> Result<(), wp_db::Error> {
    if validate_username(username) {
        Ok(())
    } else {
        Err(wp_db::Error::Message("The username is not valid.".into()))
    }
}

fn prompt_password() -> Result<String, String> {
    eprint!("Admin password: ");
    let _ = io::stderr().flush();
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|_| "could not read the admin password".to_string())?;
    if line.is_empty() {
        return Err("could not read the admin password".into());
    }
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    #[test]
    fn flags_parse_without_keeping_the_password_in_the_error() {
        let parsed = parse(&args(&[
            "--url",
            "http://localhost",
            "--title",
            "",
            "--admin-user",
            "admin",
            "--admin-email",
            "admin@example.com",
            "--sample-content",
        ]))
        .unwrap();
        assert_eq!(parsed.url, "http://localhost");
        assert_eq!(parsed.title, "");
        assert!(parsed.password.is_none());
        assert!(parsed.sample_content);

        let with_password = parse(&args(&[
            "--url",
            "http://localhost",
            "--title",
            "Site",
            "--admin-user",
            "admin",
            "--admin-email",
            "admin@example.com",
            "--admin-password",
            "secret-password",
        ]))
        .unwrap();
        assert_eq!(with_password.password.as_deref(), Some("secret-password"));
        assert!(!with_password.sample_content);

        let password_flag = parse(&args(&[
            "--url",
            "http://localhost",
            "--title",
            "Site",
            "--admin-user",
            "admin",
            "--admin-email",
            "admin@example.com",
            "--admin-password",
            "--secret",
        ]))
        .unwrap();
        assert_eq!(password_flag.password.as_deref(), Some("--secret"));

        let Err(missing) = parse(&args(&["--title", "Site"])) else {
            panic!("missing --url should fail");
        };
        assert_eq!(missing, "missing --url");
        assert!(!missing.contains("secret"));
        let Err(positional) = parse(&args(&[
            "--url",
            "http://localhost",
            "--title",
            "Site",
            "--admin-user",
            "admin",
            "--admin-email",
            "admin@example.com",
            "secret-password",
        ])) else {
            panic!("a positional argument should fail");
        };
        assert_eq!(positional, "unexpected argument");
        assert!(!positional.contains("secret"));

        let Err(missing_password) = parse(&args(&[
            "--url",
            "http://localhost",
            "--title",
            "Site",
            "--admin-user",
            "admin",
            "--admin-email",
            "admin@example.com",
            "--admin-password",
        ])) else {
            panic!("--admin-password without a value should fail");
        };
        assert_eq!(missing_password, "missing value for --admin-password");
        assert!(!missing_password.contains("secret"));
    }

    #[test]
    fn invalid_username_is_rejected_without_echoing_it() {
        let err = reject_invalid_username("secret-password!").unwrap_err();
        assert_eq!(err.to_string(), "The username is not valid.");
        assert!(!err.to_string().contains("secret"));
        assert!(reject_invalid_username("admin").is_ok());
        assert!(reject_invalid_username("0").is_err());
    }
}
