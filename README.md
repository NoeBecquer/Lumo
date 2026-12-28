# Lumo

Lumo is a local-first controller for WiZ smart lights. The goal is to control bulbs over the local network without an account or Internet access after their initial setup.

The Rust workspace includes the WiZ UDP client, a command-line example, and a loopback bulb simulator. See the [architecture](docs/architecture.md) for the component boundaries and device data flow.

## Development

Install [Rustup](https://rustup.rs/), Node.js 24 and pnpm 12.25.1. Rustup reads the repository toolchain file to select stable Rust, rustfmt and Clippy. On Windows, use `pnpm.cmd` if PowerShell blocks the pnpm script shim.

```sh
cargo build --workspace --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked

pnpm install --frozen-lockfile
pnpm format:check
pnpm lint
```

Use `cargo fmt --all` and `pnpm format` to apply formatting. The web workspace currently contains package metadata and shared tooling.

## Try the WiZ CLI

Set up the bulbs in the WiZ app first. Run the CLI from a host on the same local network. In the WiZ app, open **Settings → Security** and enable **Allow local** and **Allow all controls**. This client uses the unsigned local protocol. Keep UDP port 38899 on the local network and avoid Internet port forwarding. [WiZ local integrations](https://faq.wizconnected.com/hc/id/7-wiz-v2/faq/1178-local-integrations/)

```sh
cargo run --locked -p wiz-protocol --example wiz -- discover
cargo run --locked -p wiz-protocol --example wiz -- info 192.168.1.42
cargo run --locked -p wiz-protocol --example wiz -- get 192.168.1.42
cargo run --locked -p wiz-protocol --example wiz -- set 192.168.1.42 --power on --brightness 50
cargo run --locked -p wiz-protocol --example wiz -- set 192.168.1.42 --rgb 255 80 20
cargo run --locked -p wiz-protocol --example wiz -- set 192.168.1.42 --temperature 3200
cargo run --locked -p wiz-protocol --example wiz -- set 192.168.1.42 --scene 6
```

Replace `192.168.1.42` with the discovered device IP. With multiple network interfaces, pass `--bind-ip <local IPv4 address>` and `discover --target <subnet broadcast address>`, such as `192.168.1.255` on a `/24` subnet. If broadcast is blocked, use `get` or `info` with the device's known IP. Use `--timeout-ms` and `--attempts` to adjust unicast retries. `discover --help` lists its UDP port and collection window options.

`info` reports capabilities inferred from device configuration. A JSON `null` flag means the feature is unknown. A bulb can impose its own minimum brightness, white temperature range and scene list. `set` waits for a positive acknowledgement before requesting and printing the state reported by the bulb.

### Try it without hardware

Run the simulator in one terminal. It listens only on loopback and reports `SIMULATED_RGB` as its module name.

```sh
cargo run --locked -p wiz-protocol --example wiz -- simulate
```

Send commands from a second terminal.

```sh
cargo run --locked -p wiz-protocol --example wiz -- discover --target 127.0.0.1:38999 --listen-port 0
cargo run --locked -p wiz-protocol --example wiz -- set 127.0.0.1:38999 --power on --brightness 35
cargo test --locked -p wiz-protocol
```

The protocol and CLI have been verified with the simulator. Physical WiZ device compatibility still needs validation. The REST API, device registry and web controls are future phases.
