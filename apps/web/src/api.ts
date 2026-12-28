export type Rgb = { red: number; green: number; blue: number };

export type LightState = {
  power: boolean;
  brightness: number | null;
  rgb: Rgb | null;
  temperature: number | null;
  scene: number | null;
};

export type Capabilities = {
  brightness: boolean | null;
  rgb: boolean | null;
  tunable_white: boolean | null;
  min_brightness: number | null;
  temperature_range: { min: number; max: number } | null;
};

export type Device = {
  id: string;
  endpoint: string;
  name: string | null;
  room_id: number | null;
  mode: "real" | "simulated";
  availability: "unknown" | "online" | "unavailable";
  confirmed_state: LightState | null;
  info: { module: string | null; capabilities: Capabilities } | null;
};

export type LightPatch = Partial<{
  power: boolean;
  brightness: number;
  rgb: Rgb;
  temperature: number;
}>;

export type DeviceEvent =
  | { type: "snapshot"; devices: Device[] }
  | { type: "device_updated"; device: Device };

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

export interface LightApi {
  list(): Promise<{ devices: Device[]; session: boolean }>;
  discover(): Promise<Device[]>;
  update(id: string, patch: LightPatch): Promise<Device>;
  rename(id: string, name: string): Promise<Device>;
  login(token: string): Promise<void>;
  logout(): Promise<void>;
  events(
    onEvent: (event: DeviceEvent) => void,
    onClose: () => void,
  ): () => void;
}

async function request(
  path: string,
  options: RequestInit = {},
  timeout = 8_000,
) {
  let response: Response;
  try {
    response = await fetch(`/api${path}`, {
      ...options,
      cache: "no-store",
      credentials: "same-origin",
      signal: AbortSignal.timeout(timeout),
    });
  } catch {
    throw new ApiError(
      0,
      "offline",
      "Lumo did not respond. Check the server connection.",
    );
  }
  if (!response.ok) {
    const body = await response.json().catch(() => null);
    throw new ApiError(
      response.status,
      body?.error?.code ?? "request_failed",
      body?.error?.message ?? `Lumo returned HTTP ${response.status}.`,
    );
  }
  return response;
}

function patch(path: string, body: unknown): Promise<Device> {
  return request(
    path,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
    30_000,
  ).then((response) => response.json());
}

export const browserApi: LightApi = {
  async list() {
    const response = await request("/devices");
    const devices: Device[] = await response.json();
    return {
      devices,
      session: response.headers.get("x-lumo-session") === "active",
    };
  },
  async discover() {
    const response = await request(
      "/devices/discover",
      { method: "POST" },
      70_000,
    );
    return response.json();
  },
  update: (id, value) =>
    patch(`/devices/${encodeURIComponent(id)}/state`, value),
  rename: (id, value) =>
    patch(`/devices/${encodeURIComponent(id)}`, { name: value }),
  async login(token) {
    await request("/session", {
      method: "POST",
      headers: { Authorization: `Bearer ${token}` },
    });
  },
  async logout() {
    await request("/session", { method: "DELETE" });
  },
  events(onEvent, onClose) {
    const url = new URL("/api/events", location.origin);
    url.protocol = location.protocol === "https:" ? "wss:" : "ws:";
    const socket = new WebSocket(url);
    socket.onclose = onClose;
    socket.onmessage = ({ data }) => {
      if (typeof data !== "string") return;
      try {
        const event: DeviceEvent = JSON.parse(data);
        if (
          (event.type === "snapshot" && Array.isArray(event.devices)) ||
          (event.type === "device_updated" && event.device?.id)
        ) {
          onEvent(event);
        }
      } catch {
        // A bad frame should not break the existing connection.
      }
    };
    return () => {
      socket.onclose = null;
      socket.onmessage = null;
      socket.close();
    };
  },
};

export function errorMessage(error: unknown) {
  return error instanceof ApiError
    ? error.message
    : "Lumo could not complete the request.";
}
