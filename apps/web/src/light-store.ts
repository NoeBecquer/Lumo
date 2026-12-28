import { ApiError, errorMessage } from "./api";
import type {
  Device,
  DeviceEvent,
  LightApi,
  LightPatch,
  LightState,
} from "./api";
import { applyPatch, CommandQueue } from "./command-queue";

type Connection = "loading" | "live" | "reconnecting" | "offline" | "locked";
type Notice = { tone: "info" | "error"; message: string };

export type LightView = {
  device: Device;
  state: LightState | null;
  name: string;
  pending: boolean;
  error?: string;
};

type View = {
  lights: LightView[];
  connection: Connection;
  discovering: boolean;
  session: boolean;
  notice?: Notice;
};

export class LightStore {
  private readonly api: LightApi;
  private readonly queue: CommandQueue;
  private readonly listeners = new Set<() => void>();
  private readonly devices = new Map<string, Device>();
  private readonly renames = new Map<string, { name: string }>();
  private readonly errors = new Map<string, string>();
  private view: View = {
    lights: [],
    connection: "loading",
    discovering: false,
    session: false,
  };
  private generation = 0;
  private dataVersion = 0;
  private active = false;
  private reached = false;
  private loaded = false;
  private live = false;
  private locked = false;
  private session = false;
  private discovering = false;
  private notice?: Notice;
  private refreshTask?: Promise<void>;
  private disconnect?: () => void;
  private reconnectTimer?: ReturnType<typeof setTimeout>;
  private handshakeTimer?: ReturnType<typeof setTimeout>;
  private backoff = 500;

  constructor(api: LightApi) {
    this.api = api;
    this.queue = new CommandQueue(
      (id, patch) => this.api.update(id, patch),
      (device) => this.confirmState(device),
      (id, error) => this.deviceError(id, error),
      () => this.publish(),
    );
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getSnapshot = () => this.view;

  start = () => {
    this.active = true;
    window.addEventListener("online", this.retry);
    window.addEventListener("offline", this.browserOffline);
    document.addEventListener("visibilitychange", this.onVisibility);
    void this.refresh();
    return () => {
      this.active = false;
      this.generation++;
      this.refreshTask = undefined;
      this.discovering = false;
      this.closeSocket();
      this.clearReconnect();
      this.queue.clearAll();
      this.renames.clear();
      window.removeEventListener("online", this.retry);
      window.removeEventListener("offline", this.browserOffline);
      document.removeEventListener("visibilitychange", this.onVisibility);
    };
  };

  retry = () => {
    this.clearReconnect();
    this.backoff = 500;
    void this.refresh();
  };

  dismissNotice = () => {
    this.notice = undefined;
    this.publish();
  };

  change = (id: string, patch: LightPatch, urgent = false) => {
    if (!this.reached || this.devices.get(id)?.availability !== "online")
      return;
    this.errors.delete(id);
    this.queue.enqueue(id, patch, urgent);
  };

  setAll = (power: boolean) => {
    for (const device of this.devices.values()) {
      const state = applyPatch(
        device.confirmed_state,
        this.queue.pending(device.id),
      );
      if (state?.power !== power) this.change(device.id, { power }, true);
    }
  };

  rename = async (id: string, value: string) => {
    const device = this.devices.get(id);
    const name = value.trim();
    if (!this.reached || !device || !name || this.renames.has(id)) return;
    if (device.name === name) return;
    const pending = { name };
    this.renames.set(id, pending);
    this.errors.delete(id);
    this.publish();
    try {
      const updated = await this.api.rename(id, name);
      const current = this.devices.get(id);
      if (current && this.renames.get(id) === pending) {
        this.devices.set(id, { ...current, name: updated.name });
        this.dataVersion++;
      }
    } catch (error) {
      if (this.renames.get(id) === pending) this.deviceError(id, error);
    } finally {
      if (this.renames.get(id) === pending) {
        this.renames.delete(id);
        this.publish();
      }
    }
  };

  discover = async () => {
    if (!this.reached || this.discovering) return;
    const generation = this.generation;
    this.discovering = true;
    this.notice = undefined;
    this.publish();
    try {
      const found = await this.api.discover();
      if (generation !== this.generation) return;
      if (found.length === 0) {
        this.notice = {
          tone: "info",
          message: "No lights responded to this scan.",
        };
      }
      await this.refresh();
    } catch (error) {
      if (generation === this.generation && !this.connectionError(error)) {
        this.notice = { tone: "error", message: errorMessage(error) };
      }
    } finally {
      if (generation === this.generation) {
        this.discovering = false;
        this.publish();
      }
    }
  };

  login = async (token: string) => {
    await this.api.login(token.trim());
    this.locked = false;
    await this.refresh();
    if (this.locked) {
      throw new ApiError(
        401,
        "unauthorized",
        "The browser session could not be established.",
      );
    }
  };

  logout = async () => {
    try {
      await this.api.logout();
      this.lock();
    } catch (error) {
      if (!this.connectionError(error)) {
        this.notice = { tone: "error", message: errorMessage(error) };
      }
      this.publish();
    }
  };

  private refresh() {
    if (!this.active || this.locked) return Promise.resolve();
    if (this.refreshTask) return this.refreshTask;
    const generation = this.generation;
    const version = this.dataVersion;
    const task = this.api
      .list()
      .then(
        ({ devices, session }) => {
          if (generation !== this.generation) return;
          this.reached = true;
          this.loaded = true;
          this.session = session;
          if (version === this.dataVersion) this.replaceDevices(devices);
          this.connect();
          this.publish();
        },
        (error: unknown) => {
          if (generation !== this.generation) return;
          if (!this.connectionError(error)) {
            this.markOffline();
            this.notice = { tone: "error", message: errorMessage(error) };
            this.publish();
          }
        },
      )
      .finally(() => {
        if (this.refreshTask === task) this.refreshTask = undefined;
      });
    this.refreshTask = task;
    return task;
  }

  private connect() {
    if (this.disconnect || this.reconnectTimer) return;
    const generation = this.generation;
    const disconnected = () => {
      if (generation !== this.generation) return;
      this.closeSocket();
      this.publish();
      this.scheduleReconnect();
    };
    try {
      this.disconnect = this.api.events((event) => {
        if (generation === this.generation) this.receive(event);
      }, disconnected);
      this.handshakeTimer = setTimeout(disconnected, 8_000);
    } catch {
      disconnected();
    }
  }

  private receive(event: DeviceEvent) {
    if (this.handshakeTimer) clearTimeout(this.handshakeTimer);
    this.handshakeTimer = undefined;
    this.live = true;
    this.reached = true;
    this.backoff = 500;
    if (event.type === "snapshot") this.replaceDevices(event.devices);
    else this.acceptDevice(event.device);
    this.dataVersion++;
    this.publish();
  }

  private replaceDevices(devices: Device[]) {
    const currentIds = new Set(devices.map((device) => device.id));
    for (const id of this.devices.keys()) {
      if (currentIds.has(id)) continue;
      this.devices.delete(id);
      this.queue.clear(id);
      this.errors.delete(id);
      this.renames.delete(id);
    }
    for (const device of devices) this.acceptDevice(device);
  }

  private acceptDevice(device: Device) {
    if (device.availability !== "online" && this.queue.pending(device.id)) {
      this.queue.clear(device.id);
      this.errors.set(device.id, "This light is no longer reachable.");
    }
    this.devices.set(device.id, device);
  }

  private confirmState(device: Device) {
    const current = this.devices.get(device.id);
    if (!current || current.endpoint !== device.endpoint) return;
    this.devices.set(device.id, {
      ...current,
      confirmed_state: device.confirmed_state,
      availability: device.availability,
      info: device.info ?? current.info,
    });
    this.dataVersion++;
  }

  private deviceError(id: string, error: unknown) {
    if (this.connectionError(error)) return;
    this.errors.set(id, errorMessage(error));
    const device = this.devices.get(id);
    if (
      device &&
      error instanceof ApiError &&
      error.code === "device_unavailable"
    ) {
      this.devices.set(id, { ...device, availability: "unavailable" });
      this.queue.clear(id);
      this.dataVersion++;
    }
    this.publish();
  }

  private connectionError(error: unknown) {
    if (error instanceof ApiError && error.status === 401) {
      this.lock();
      return true;
    }
    if (error instanceof ApiError && error.status === 0) {
      this.markOffline();
      return true;
    }
    return false;
  }

  private lock() {
    this.generation++;
    this.refreshTask = undefined;
    this.locked = true;
    this.reached = false;
    this.session = false;
    this.discovering = false;
    this.notice = undefined;
    this.devices.clear();
    this.renames.clear();
    this.errors.clear();
    this.queue.clearAll();
    this.closeSocket();
    this.clearReconnect();
    this.publish();
  }

  private markOffline() {
    this.reached = false;
    this.loaded = true;
    this.closeSocket();
    this.queue.clearAll();
    this.publish();
    this.scheduleReconnect();
  }

  private browserOffline = () => {
    // Discard any late list response sent before the browser lost connectivity.
    this.generation++;
    this.refreshTask = undefined;
    this.discovering = false;
    this.renames.clear();
    this.markOffline();
  };

  private onVisibility = () => {
    if (document.visibilityState !== "visible") return;
    if (this.live) void this.refresh();
    else this.retry();
  };

  private closeSocket() {
    this.live = false;
    this.disconnect?.();
    this.disconnect = undefined;
    if (this.handshakeTimer) clearTimeout(this.handshakeTimer);
    this.handshakeTimer = undefined;
  }

  private clearReconnect() {
    if (this.reconnectTimer) clearTimeout(this.reconnectTimer);
    this.reconnectTimer = undefined;
  }

  private scheduleReconnect() {
    if (!this.active || this.locked || this.reconnectTimer) return;
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = undefined;
      void this.refresh();
    }, this.backoff);
    this.backoff = Math.min(this.backoff * 2, 10_000);
  }

  private publish() {
    const previous = new Map(
      this.view.lights.map((light) => [light.device.id, light]),
    );
    this.view = {
      lights: Array.from(this.devices.values(), (device) => {
        const patch = this.queue.pending(device.id);
        const rename = this.renames.get(device.id);
        const name =
          rename?.name ??
          device.name ??
          `WiZ light ${device.id.slice(-4).toUpperCase()}`;
        const pending = Boolean(patch || rename);
        const error = this.errors.get(device.id);
        const last = previous.get(device.id);
        if (
          !patch &&
          last?.device === device &&
          last.state === device.confirmed_state &&
          last.name === name &&
          last.pending === pending &&
          last.error === error
        )
          return last;
        return {
          device,
          state: applyPatch(device.confirmed_state, patch),
          name,
          pending,
          error,
        };
      }).sort((a, b) => a.device.id.localeCompare(b.device.id)),
      connection: this.locked
        ? "locked"
        : this.live
          ? "live"
          : this.reached
            ? "reconnecting"
            : this.loaded
              ? "offline"
              : "loading",
      discovering: this.discovering,
      session: this.session,
      notice: this.notice,
    };
    for (const listener of this.listeners) listener();
  }
}
