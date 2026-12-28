# Architecture

Lumo runs on a host that can reach the bulbs on the local network. The browser will talk to that host over HTTP and WebSocket. The backend will use local UDP to communicate with WiZ devices.

## Components

| Path                  | Responsibility                                                                                               |
| --------------------- | ------------------------------------------------------------------------------------------------------------ |
| `crates/wiz-protocol` | WiZ discovery and identification, JSON messages over UDP, device commands, and bounded timeouts and retries. |
| `crates/core`         | Device registry, rooms, scheduling, state reconciliation, and persistent configuration.                      |
| `crates/server`       | Axum API, WebSocket events, and serving the compiled web application.                                        |
| `apps/web`            | React and strict TypeScript PWA built with Vite and Tailwind CSS.                                            |

The server will call the application services in `lumo-core`. The core will use a device interface for both WiZ bulbs and simulated devices. The independent `wiz-protocol` crate will own the UDP transport and WiZ wire format, so a CLI or a protocol integration test can use it directly.

## WiZ UDP client

Discovery sends a registration probe with registration disabled, listens for replies during a fixed window, and keeps the latest address per MAC. Direct exchanges use a separate socket per operation. The client matches replies by endpoint and method, and retries up to the configured attempt count with a pause between attempts. Higher layers can use the client concurrently across devices and will sequence writes for each device.

`getPilot` reads state, `setPilot` applies a partial update, and the system and model configuration replies supply identity and capability hints. A positive `setPilot` acknowledgement means the bulb accepted the request. The CLI reads state afterward to report the bulb's actual values. Capability hints can be unknown, and scene IDs are model-specific.

The UDP message shapes were cross-checked against the [WiZ local-control reference](https://gitlab.com/wizlighting/wiz-local-control/-/blob/master/README.md) and [pywizlight](https://github.com/sbidy/pywizlight). The loopback simulator and automated tests exercise the local UDP exchange with no hardware.

## Device identity and state

A device's MAC address will be its persistent identifier. Its current IP address will be tracked separately and refreshed during discovery. SQLite with SQLx will store device names, room assignments and application settings.

The backend will sequence commands per device and issue commands to different devices concurrently. Rapid brightness and color changes can be coalesced before transmission. Network timeouts and retries will be bounded. Discovery and polling will refresh contact details and availability over time.

The API will distinguish requested values, confirmed state, unknown state and unavailability. The web client will show pending updates and reconcile them with confirmed state. After reconnecting to the event stream, it will refresh its device snapshot.

## Local deployment

The production server will serve the built web app and API from the same origin. During development, Vite will proxy API and WebSocket traffic. The PWA will cache the application shell and static assets. Live state and commands will always require a backend connection.

The server will bind to loopback by default. LAN access will require explicit configuration, authentication and origin checks. The local deployment documentation will cover HTTPS for mobile PWA installation.

## Implementation order

1. Establish the workspaces, tooling and CI.
2. Verify the WiZ UDP protocol against public references, then implement discovery, basic commands, a CLI and integration tests with a simulated bulb.
3. Implement the device registry, persistence, REST API and WebSocket events.
4. Build the dashboard and PWA on top of the backend.
