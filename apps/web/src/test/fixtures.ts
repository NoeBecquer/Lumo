import { vi } from "vitest";
import type { Device, DeviceEvent, LightApi } from "../api";

export function bulb(overrides: Partial<Device> = {}): Device {
  return {
    id: "02000000ab01",
    name: "Desk lamp",
    endpoint: "127.0.0.1:39001",
    room_id: null,
    mode: "simulated",
    availability: "online",
    confirmed_state: {
      power: false,
      brightness: 50,
      rgb: null,
      temperature: 3000,
      scene: null,
    },
    info: {
      module: "SIMULATED_RGB",
      capabilities: {
        brightness: true,
        rgb: true,
        tunable_white: true,
        min_brightness: 10,
        temperature_range: { min: 2700, max: 6500 },
      },
    },
    ...overrides,
  };
}

export function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((success, failure) => {
    resolve = success;
    reject = failure;
  });
  return { promise, resolve, reject };
}

export function mockApi(devices: Device[]) {
  let receive: ((event: DeviceEvent) => void) | undefined;
  let disconnect: (() => void) | undefined;
  const api = {
    list: vi
      .fn<LightApi["list"]>()
      .mockResolvedValue({ devices, session: false }),
    events: vi.fn<LightApi["events"]>((onEvent, onClose) => {
      receive = onEvent;
      disconnect = onClose;
      return () => {
        receive = undefined;
        disconnect = undefined;
      };
    }),
    login: vi.fn<LightApi["login"]>().mockResolvedValue(undefined),
    logout: vi.fn<LightApi["logout"]>().mockResolvedValue(undefined),
    discover: vi.fn<LightApi["discover"]>().mockResolvedValue(devices),
    update: vi.fn<LightApi["update"]>(),
    rename: vi.fn<LightApi["rename"]>(),
  };
  return {
    api,
    emit: (event: DeviceEvent) => receive?.(event),
    close: () => disconnect?.(),
  };
}
