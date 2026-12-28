# Lumo

Lumo is a local-first controller for WiZ smart lights. The goal is to control bulbs over the local network without an account or Internet access after their initial setup.

The Rust workspace includes the WiZ UDP client, a SQLite-backed device and room registry, and an Axum server with REST and WebSocket endpoints. See the [architecture](docs/architecture.md) for component boundaries and device data flow.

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

## Start the server on Windows

Run these commands from the repository root in PowerShell. Use Rust stable with the Visual Studio C++ Build Tools and Windows SDK for the default Windows MSVC toolchain. The server builds SQLite from source. [Rustup on Windows](https://rust-lang.github.io/rustup/installation/windows.html)

Set up the bulbs on Wi-Fi in the WiZ app, then enable **Allow local** and **Allow all controls** under **Settings → Security**. Run Lumo on the same local network. [WiZ local integrations](https://faq.wizconnected.com/hc/id/7-wiz-v2/faq/1178-local-integrations/)

```powershell
cargo run --locked -p lumo-server
```

The server listens on `127.0.0.1:8080` and opens `lumo.sqlite` in the current directory. Discovery and polling start automatically. If Windows selects a different network interface, provide the Windows host's IPv4 address and the subnet's broadcast address.

```powershell
cargo run --locked -p lumo-server -- --wiz-bind-ip 192.168.1.10 --discovery-target 192.168.1.255:38899
```

For a single known bulb, `--discovery-target 192.168.1.42:38899` uses unicast. Use `--discovery-listen-port 0` if another WiZ client has UDP port 38899 open. Run `cargo run --locked -p lumo-server -- --help` for the polling and discovery intervals, UDP timeouts, retry delay and attempt count. Network and polling overrides are saved in the selected database and reused on restart. The HTTP listener, allowed origins and token are configured each time the process starts.

To run two in-memory simulated bulbs without using Wi-Fi, start the server with `cargo run --locked -p lumo-server -- --simulate --db lumo-sim.sqlite`. Responses identify the mode as `simulated`. The real and simulated registries and rooms are separate even if they use the same database file.

### Validate the API

In another PowerShell terminal, choose a bulb that is safe to switch on. If a manual scan returns `409 busy`, wait for the startup scan to finish and retry, or read the registry with `GET /api/devices`.

```powershell
$api = 'http://127.0.0.1:8080/api'
Invoke-RestMethod "$api/health"
Invoke-RestMethod -Method Post "$api/devices/discover"
$bulbs = Invoke-RestMethod "$api/devices"
$mac = $bulbs[0].id
Invoke-RestMethod "$api/devices/$mac"

$room = Invoke-RestMethod -Method Post "$api/rooms" -ContentType 'application/json' -Body '{"name":"Study"}'
$metadata = @{ name = 'Desk lamp'; room_id = $room.id } | ConvertTo-Json -Compress
Invoke-RestMethod -Method Patch "$api/devices/$mac" -ContentType 'application/json' -Body $metadata
Invoke-RestMethod -Method Patch "$api/devices/$mac/state" -ContentType 'application/json' -Body '{"power":true,"brightness":50}'

$roomId = $room.id
Invoke-RestMethod -Method Patch "$api/rooms/$roomId/state" -ContentType 'application/json' -Body '{"power":false}'
Invoke-RestMethod "$api/rooms"
```

Use `PATCH /api/rooms/{id}` with a `name` field to rename a room. `DELETE /api/rooms/{id}` removes the room and unassigns its bulbs. Send `"room_id":null` to unassign one bulb. State patches accept `power`, `brightness` and one of `rgb` (an object with `red`, `green` and `blue`), `temperature` in Kelvin, or `scene`. A successful device command returns the state read back from the bulb. A single unavailable device returns `503`. A room command reports success or an error code for each bulb in `results`.

The WebSocket at `ws://127.0.0.1:8080/api/events` sends a `snapshot` on connection, a `device_updated` message when a device changes, and fresh snapshots after room or registry changes. To read the first message from PowerShell with default localhost access:

```powershell
$socket = [System.Net.WebSockets.ClientWebSocket]::new()
$deadline = [System.Threading.CancellationTokenSource]::new(5000)
try {
    $socket.ConnectAsync([Uri]'ws://127.0.0.1:8080/api/events', $deadline.Token).GetAwaiter().GetResult()
    $buffer = [byte[]]::new(16384)
    $message = $socket.ReceiveAsync([ArraySegment[byte]]::new($buffer), $deadline.Token).GetAwaiter().GetResult()
    [Text.Encoding]::UTF8.GetString($buffer, 0, $message.Count)
} finally {
    $socket.Dispose()
    $deadline.Dispose()
}
```

Repeat the receive while the socket is open to see a change made from another terminal. WebSocket clients should assemble fragments until `EndOfMessage` for larger snapshots.

### Optional LAN access

A non-loopback listener requires `--allow-lan`, one or more exact `--origin` values, and a strong `LUMO_API_TOKEN` set in the process environment. Every REST call and WebSocket handshake then requires `Authorization: Bearer <token>`. The server validates `Host`, any supplied `Origin`, and requires an allowed `Origin` for LAN WebSocket handshakes. Use native clients that can send these headers. The API is intended for same-origin use.

The built-in listener serves plain HTTP. For encrypted LAN access, publish a same-origin HTTPS/WSS reverse proxy in front of a loopback Lumo listener, preserve the public `Host` header, pass that HTTPS origin in `--origin`, and provide the same bearer token. Keep the token out of URLs and keep WiZ UDP traffic on your local network. [OWASP WebSocket security guidance](https://cheatsheetseries.owasp.org/cheatsheets/WebSocket_Security_Cheat_Sheet.html)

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

The protocol and CLI have been tested with physical WiZ lights on Windows. The HTTP API is covered by automated simulated-device tests, including disconnects and changing device addresses. The web interface is planned for phase 4.
