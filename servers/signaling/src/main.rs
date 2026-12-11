use std::{
    io::Read,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use clap::Parser;
use serde::Deserialize;
use tokio::net::TcpListener;
use zdesk_core::{
    identity::{Identity, decode_certificate},
    rendezvous::{Route, Server},
    rtc::private_address,
};

#[derive(Parser)]
#[command(version)]
struct Args {
    #[arg(long)]
    bind: SocketAddr,
    #[arg(long)]
    identity: PathBuf,
    #[arg(long)]
    routes: PathBuf,
    #[arg(long)]
    allow_public_bind: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostRoute {
    host: String,
    clients: Vec<String>,
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let args = Args::parse();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    ensure!(
        private_address(args.bind.ip()) || args.allow_public_bind,
        "use a private listener or explicitly enable public binding"
    );
    let identity = Identity::load(&args.identity)?;
    let listener = TcpListener::bind(args.bind).await?;
    let broker = load_routes(&identity, &args.routes)?;
    eprintln!("ZDesk rendezvous listening on {}", listener.local_addr()?);
    run(&listener, broker, &identity, &args.routes).await
}

async fn run(
    listener: &TcpListener,
    mut broker: Server,
    identity: &Identity,
    routes: &Path,
) -> Result<()> {
    #[cfg(unix)]
    let mut hup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
    loop {
        let serving = broker.serve(listener);
        tokio::pin!(serving);
        broker = loop {
            tokio::select! {
                result = &mut serving => return result,
                _ = async {
                    #[cfg(unix)]
                    hup.recv().await;
                    #[cfg(not(unix))]
                    std::future::pending::<()>().await;
                } => match load_routes(identity, routes) {
                    Ok(next) => {
                        eprintln!("ZDesk rendezvous routes reloaded");
                        break next;
                    }
                    Err(error) => eprintln!("Rendezvous reload rejected: {error}"),
                },
            }
        };
    }
}

fn load_routes(identity: &Identity, routes: &Path) -> Result<Server> {
    const MAX_ROUTE_BYTES: usize = 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(routes)?
        .take(MAX_ROUTE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_ROUTE_BYTES,
        "rendezvous routes exceed size limit"
    );
    let routes: Vec<HostRoute> = serde_json::from_slice(&bytes)?;
    let routes = routes
        .into_iter()
        .map(|route| {
            Ok(Route {
                host: decode_certificate(&route.host)?,
                clients: route
                    .clients
                    .iter()
                    .map(|cert| decode_certificate(cert))
                    .collect::<Result<_>>()?,
            })
        })
        .collect::<Result<_>>()?;
    Server::new(identity, routes)
}
