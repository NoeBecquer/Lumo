# Architecture

Lumo runs on a host that can reach the bulbs on the local network. Clients use HTTP and WebSocket to talk to Lumo. The backend uses local UDP to communicate with WiZ devices.

## Components

| Path                  | Responsibility                                                                                               |
| --------------------- | ------------------------------------------------------------------------------------------------------------ |
| `crates/wiz-protocol` | WiZ discovery and identification, JSON messages over UDP, device commands, and bounded timeouts and retries. |
| `crates/core`         | Device registry, rooms, scheduling, state reconciliation, and persistent configuration.                      |
| `crates/server`       | Axum API, WebSocket events, static web assets, tracing and access policy.                                    |
| `apps/web`            | React and TypeScript light dashboard and installable PWA.                                                    |

The server calls the application services in `lumo-core`. The core uses a transport interface for WiZ bulbs and simulated devices. The independent `wiz-protocol` crate owns the UDP transport and WiZ wire format, so a CLI or a protocol integration test can use it directly.

## WiZ UDP client

Discovery sends a registration probe with registration disabled, listens for replies during a fixed window, and keeps the latest address per MAC. Direct exchanges use a separate socket per operation. The client matches replies by endpoint and method, and retries up to the configured attempt count with a pause between attempts. Higher layers can use the client concurrently across devices and will sequence writes for each device.

`getPilot` reads state, `setPilot` applies a partial update, and the system and model configuration replies supply identity and capability hints. A positive `setPilot` acknowledgement means the bulb accepted the request. The CLI reads state afterward to report the bulb's actual values. Capability hints can be unknown, and scene IDs are model-specific.

The UDP message shapes were cross-checked against the [WiZ local-control reference](https://gitlab.com/wizlighting/wiz-local-control/-/blob/master/README.md) and [pywizlight](https://github.com/sbidy/pywizlight). The loopback simulator and automated tests exercise the local UDP exchange with no hardware.

## Device identity and state

A MAC address is the persistent device identifier within a transport mode. SQLite stores device endpoints, names, room assignments and settings. Rediscovery updates a device's endpoint without replacing its name or room. Simulated and real records use separate namespaces. Availability and confirmed lamp state are held in memory and start as unknown when the server restarts.

The backend sequences commands for a single bulb and runs work for different bulbs concurrently. Room state updates take a snapshot of room membership and return per-device outcomes. A write verifies the reported MAC at the current endpoint before sending, then reads the state back after acknowledgement. Discovery and polling run periodically. Polling skips busy bulbs and polls unavailable bulbs less frequently.

The API keeps the last confirmed state separate from availability. An unavailable bulb may still have a last known state. WebSocket clients receive a fresh snapshot on connection and when registry data changes or events fall behind. Between snapshots, individual device updates carry the current registry view for that MAC.

## Local deployment

Axum serves the built app and API from the same origin. During development, Vite proxies REST and WebSocket traffic without rewriting the browser origin. The service worker precaches the application shell and static assets. Live state and commands require a backend connection.

The dashboard overlays pending edits on the latest confirmed state. It keeps at most one request in flight and one coalesced update per light. A rejected request removes its optimistic edit, and a lost connection discards unsent edits. The dashboard reconnects to the WebSocket with bounded backoff and refreshes the registry through REST when the stream is unavailable.

The server binds to loopback by default. A direct LAN listener requires explicit configuration, bearer authentication and an origin allowlist. A reverse proxy can terminate HTTPS and WSS. A browser exchanges the configured token for a Secure, HttpOnly cookie only from an allowed HTTPS origin that matches Host. Cookie-authenticated writes and WebSocket upgrades require that same origin.

## Implementation order

1. Establish the workspaces, tooling and CI.
2. Verify the WiZ UDP protocol against public references, then implement discovery, basic commands, a CLI and integration tests with a simulated bulb.
3. Implement the device registry, persistence, REST API and WebSocket events.
4. Build the dashboard and PWA on top of the backend.
