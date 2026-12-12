use std::{
    io::{IsTerminal, Write},
    path::Path,
    time::Duration,
};

use anyhow::{Result, bail, ensure};
use zdesk_core::tailscale::{HostedLogin, HostedLoginStatus};

pub(super) async fn run(config: &Path, hostname: &str, json: bool) -> Result<()> {
    ensure!(
        json || std::io::stdout().is_terminal(),
        "Run Tailscale sign-in in an interactive terminal"
    );
    let mut login = HostedLogin::start(config, hostname)?;
    let mut offered = None;
    if json {
        event("waiting", None)?;
    } else {
        println!("Waiting for Tailscale sign-in…");
    }
    loop {
        match login.poll()? {
            HostedLoginStatus::Waiting => {}
            HostedLoginStatus::OpenBrowser(url) if offered.as_ref() != Some(&url) => {
                if json {
                    event("browser", Some(&url))?;
                } else {
                    println!("Open this link in your browser to authorize this host:\n{url}");
                }
                offered = Some(url);
            }
            HostedLoginStatus::OpenBrowser(_) => {}
            HostedLoginStatus::Ready => {
                if json {
                    event("ready", None)?;
                } else {
                    println!(
                        "Tailscale is ready. Pass this configuration to zdesk-host serve with --tailscale-config."
                    );
                }
                return Ok(());
            }
        }
        tokio::select! {
            signal = tokio::signal::ctrl_c() => {
                signal?;
                bail!("Tailscale sign-in canceled");
            }
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

fn event(state: &str, url: Option<&str>) -> Result<()> {
    let mut output = std::io::stdout().lock();
    writeln!(
        output,
        "{}",
        serde_json::json!({"state": state, "url": url})
    )?;
    output.flush()?;
    Ok(())
}
