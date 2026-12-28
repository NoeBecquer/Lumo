use std::{
    error::Error,
    net::{Ipv4Addr, SocketAddrV4},
    num::NonZeroU8,
    process::ExitCode,
    time::Duration,
};

use clap::{ArgGroup, Parser, Subcommand, ValueEnum};
use tokio::net::UdpSocket;
use wiz_protocol::{Client, ClientOptions, DiscoveryOptions, LightMode, PORT, Rgb, StateUpdate};

#[path = "../support/simulator.rs"]
mod simulator;

#[derive(Parser)]
#[command(about = "Discover and control WiZ lights over local UDP")]
struct Args {
    /// Local IPv4 interface. By default the OS picks the interface.
    #[arg(long, global = true, default_value = "0.0.0.0")]
    bind_ip: Ipv4Addr,
    /// Timeout per unicast attempt in milliseconds.
    #[arg(long, global = true, default_value_t = 750)]
    timeout_ms: u64,
    /// Number of attempts for each unicast request.
    #[arg(long, global = true, default_value = "3")]
    attempts: NonZeroU8,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Discover lights and print their MAC addresses and endpoints.
    Discover {
        /// Broadcast address or a single endpoint in IP[:PORT] form.
        #[arg(long, default_value = "255.255.255.255", value_parser = parse_endpoint)]
        target: SocketAddrV4,
        /// Local UDP port. Use 0 for an ephemeral port.
        #[arg(long, default_value_t = PORT)]
        listen_port: u16,
        /// Discovery window in milliseconds.
        #[arg(long, default_value_t = 3000)]
        window_ms: u64,
    },
    /// Read the current light state.
    Get {
        #[arg(value_parser = parse_endpoint)]
        target: SocketAddrV4,
    },
    /// Read the device identity, firmware and capability hints.
    Info {
        #[arg(value_parser = parse_endpoint)]
        target: SocketAddrV4,
    },
    /// Apply a partial state update and read back the reported state.
    #[command(group(ArgGroup::new("update").required(true).multiple(true).args(["power", "brightness", "rgb", "temperature", "scene"])))]
    Set {
        #[arg(value_parser = parse_endpoint)]
        target: SocketAddrV4,
        #[arg(long, value_enum)]
        power: Option<Power>,
        /// Brightness percentage.
        #[arg(long)]
        brightness: Option<u8>,
        /// RGB channel values, each from 0 through 255.
        #[arg(long, num_args = 3, value_names = ["RED", "GREEN", "BLUE"], conflicts_with_all = ["temperature", "scene"])]
        rgb: Vec<u8>,
        /// White temperature in Kelvin.
        #[arg(long, conflicts_with = "scene")]
        temperature: Option<u16>,
        /// Device-specific WiZ scene ID.
        #[arg(long)]
        scene: Option<u16>,
    },
    /// Run one simulated WiZ light on loopback.
    Simulate {
        /// Local UDP port. Use 0 for an ephemeral port.
        #[arg(long, default_value_t = 38999)]
        port: u16,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Power {
    On,
    Off,
}

fn parse_endpoint(input: &str) -> Result<SocketAddrV4, String> {
    input
        .parse::<Ipv4Addr>()
        .map(|ip| SocketAddrV4::new(ip, PORT))
        .or_else(|_| input.parse())
        .map_err(|_| "expected an IPv4 address, optionally followed by :PORT".into())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run(Args::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args) -> Result<(), Box<dyn Error>> {
    let client = Client::new(ClientOptions {
        bind_ip: args.bind_ip,
        request_timeout: Duration::from_millis(args.timeout_ms),
        attempts: args.attempts,
        ..ClientOptions::default()
    })?;
    let output = match args.command {
        Command::Discover {
            target,
            listen_port,
            window_ms,
        } => {
            let devices = client
                .discover(DiscoveryOptions {
                    target,
                    listen_port,
                    window: Duration::from_millis(window_ms),
                })
                .await?;
            serde_json::to_string_pretty(&devices)?
        }
        Command::Get { target } => serde_json::to_string_pretty(&client.get_state(target).await?)?,
        Command::Info { target } => {
            serde_json::to_string_pretty(&client.device_info(target).await?)?
        }
        Command::Set {
            target,
            power,
            brightness,
            rgb,
            temperature,
            scene,
        } => {
            let mode = match rgb.as_slice() {
                [red, green, blue] => Some(LightMode::Rgb(Rgb {
                    red: *red,
                    green: *green,
                    blue: *blue,
                })),
                _ => temperature
                    .map(LightMode::Temperature)
                    .or_else(|| scene.map(LightMode::Scene)),
            };
            client
                .set_state(
                    target,
                    StateUpdate {
                        power: power.map(|power| matches!(power, Power::On)),
                        brightness,
                        mode,
                    },
                )
                .await?;
            let state = client.get_state(target).await.map_err(|error| {
                format!("command acknowledged, but reading the resulting state failed: {error}")
            })?;
            serde_json::to_string_pretty(&state)?
        }
        Command::Simulate { port } => {
            let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).await?;
            println!("Simulated WiZ light listening on {}", socket.local_addr()?);
            simulator::serve(socket).await?;
            return Ok(());
        }
    };
    println!("{output}");
    Ok(())
}
