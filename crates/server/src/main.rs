use std::{
    env,
    error::Error,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    num::NonZeroU8,
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
};

use clap::Parser;
use lumo_core::{Controller, Settings, SimulatedTransport, Store, Transport, WizTransport};
use lumo_server::{Access, router, serve_frontend};
use tokio::{net::TcpListener, sync::watch};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(about = "Run the local Lumo lighting API")]
struct Args {
    /// HTTP listen address.
    #[arg(long, default_value = "127.0.0.1:8080")]
    listen: SocketAddr,
    /// SQLite database file.
    #[arg(long, default_value = "lumo.sqlite")]
    db: PathBuf,
    /// Directory containing the production web build.
    #[arg(long, default_value = "apps/web/dist")]
    web_dir: PathBuf,
    /// Use two simulated bulbs without making WiZ network requests.
    #[arg(long)]
    simulate: bool,
    /// Permit a non-loopback listener. Requires an origin and LUMO_API_TOKEN.
    #[arg(long)]
    allow_lan: bool,
    /// Exact allowed browser origin. Repeat to allow more than one origin.
    #[arg(long = "origin")]
    origins: Vec<String>,
    /// Local IPv4 address to bind WiZ UDP sockets.
    #[arg(long)]
    wiz_bind_ip: Option<Ipv4Addr>,
    /// WiZ broadcast destination or a single endpoint, including its UDP port.
    #[arg(long)]
    discovery_target: Option<SocketAddrV4>,
    /// Local UDP port for discovery. Use 0 for an ephemeral port.
    #[arg(long)]
    discovery_listen_port: Option<u16>,
    #[arg(long)]
    discovery_window_ms: Option<u64>,
    #[arg(long)]
    request_timeout_ms: Option<u64>,
    #[arg(long)]
    request_attempts: Option<NonZeroU8>,
    #[arg(long)]
    retry_delay_ms: Option<u64>,
    #[arg(long)]
    discovery_interval_ms: Option<u64>,
    #[arg(long)]
    poll_interval_ms: Option<u64>,
    #[arg(long)]
    offline_poll_interval_ms: Option<u64>,
}

impl Args {
    fn settings(&self, saved: Settings) -> Settings {
        Settings {
            wiz_bind_ip: self.wiz_bind_ip.unwrap_or(saved.wiz_bind_ip),
            discovery_target: self.discovery_target.unwrap_or(saved.discovery_target),
            discovery_listen_port: self
                .discovery_listen_port
                .unwrap_or(saved.discovery_listen_port),
            discovery_window_ms: self
                .discovery_window_ms
                .unwrap_or(saved.discovery_window_ms),
            request_timeout_ms: self.request_timeout_ms.unwrap_or(saved.request_timeout_ms),
            request_attempts: self.request_attempts.unwrap_or(saved.request_attempts),
            retry_delay_ms: self.retry_delay_ms.unwrap_or(saved.retry_delay_ms),
            discovery_interval_ms: self
                .discovery_interval_ms
                .unwrap_or(saved.discovery_interval_ms),
            poll_interval_ms: self.poll_interval_ms.unwrap_or(saved.poll_interval_ms),
            offline_poll_interval_ms: self
                .offline_poll_interval_ms
                .unwrap_or(saved.offline_poll_interval_ms),
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    match run(Args::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args) -> Result<(), Box<dyn Error>> {
    let token = match env::var("LUMO_API_TOKEN") {
        Ok(token) => Some(token),
        Err(env::VarError::NotPresent) => None,
        Err(error) => return Err(error.into()),
    };
    let listener = TcpListener::bind(args.listen).await?;
    let address = listener.local_addr()?;
    let access = Access::new(address, args.allow_lan, args.origins.clone(), token)?;
    let store = Store::open(&args.db).await?;
    let settings = args.settings(store.settings().await?);
    store.save_settings(&settings).await?;
    let transport: Arc<dyn Transport> = if args.simulate {
        Arc::new(SimulatedTransport::new()?)
    } else {
        Arc::new(WizTransport::new(&settings)?)
    };
    let controller = Controller::new(store, transport, settings)?;
    let (stop, shutdown) = watch::channel(false);
    info!(%address, mode = ?controller.mode(), "Lumo API listening");
    let background = controller.start_background();
    let app = serve_frontend(
        router(controller, access.clone(), shutdown),
        access,
        args.web_dir,
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            if let Err(error) = tokio::signal::ctrl_c().await {
                warn!(%error, "could not wait for shutdown signal");
            }
            drop(background);
            let _ = stop.send(true);
        })
        .await?;
    Ok(())
}
