# Lumo

Lumo is a local-first controller for WiZ smart lights. The goal is to control bulbs over the local network without an account or Internet access after their initial setup.

The foundation includes the Rust and pnpm workspaces, formatting and linting, and GitHub Actions. See the [architecture](docs/architecture.md) for the planned component boundaries and device data flow.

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

Use `cargo fmt --all` and `pnpm format` to apply formatting. The web workspace currently contains package metadata and shared tooling. The WiZ discovery and control CLI is planned for phase 2.
