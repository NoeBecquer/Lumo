import { afterEach, expect, test, vi } from "vitest";
import { ApiError } from "./api";
import type { Device } from "./api";
import { LightStore } from "./light-store";
import { bulb, deferred, mockApi } from "./test/fixtures";

afterEach(() => vi.useRealTimers());

test("shows optimistic state while a command runs and rolls back a rejection", async () => {
  const device = bulb();
  const { api, emit } = mockApi([device]);
  const result = deferred<Device>();
  api.update.mockReturnValue(result.promise);
  const store = new LightStore(api);
  const stop = store.start();
  await vi.waitFor(() => expect(api.events).toHaveBeenCalled());
  emit({ type: "snapshot", devices: [device] });
  store.change(device.id, { power: true }, true);
  expect(store.getSnapshot().lights[0]).toMatchObject({
    state: { power: true },
    pending: true,
  });

  // An unrelated read from the WebSocket cannot erase the pending input.
  emit({ type: "device_updated", device });
  expect(store.getSnapshot().lights[0].state?.power).toBe(true);
  result.reject(
    new ApiError(422, "device_rejected", "The device rejected the update."),
  );
  await vi.waitFor(() =>
    expect(store.getSnapshot().lights[0].pending).toBe(false),
  );
  expect(store.getSnapshot().lights[0]).toMatchObject({
    state: { power: false },
    error: "The device rejected the update.",
  });
  stop();
});

test("locks controls after network failure and reconnects using a fresh registry snapshot", async () => {
  vi.useFakeTimers();
  const device = bulb();
  const { api, emit } = mockApi([device]);
  api.update.mockRejectedValue(
    new ApiError(0, "offline", "Lumo did not respond."),
  );
  const store = new LightStore(api);
  const stop = store.start();
  await vi.advanceTimersByTimeAsync(0);
  emit({ type: "snapshot", devices: [device] });
  store.change(device.id, { brightness: 75 });
  store.change(device.id, { brightness: 85 });
  await vi.advanceTimersByTimeAsync(0);
  expect(store.getSnapshot()).toMatchObject({
    connection: "offline",
    lights: [{ state: { brightness: 50 }, pending: false }],
  });
  store.change(device.id, { brightness: 95 });
  expect(api.update).toHaveBeenCalledTimes(1);

  const updated = bulb({ name: "Reading light" });
  api.list.mockResolvedValue({ devices: [updated], session: false });
  await vi.advanceTimersByTimeAsync(500);
  expect(api.events).toHaveBeenCalledTimes(2);
  emit({ type: "snapshot", devices: [updated] });
  expect(store.getSnapshot()).toMatchObject({
    connection: "live",
    lights: [{ name: "Reading light" }],
  });
  expect(api.update).toHaveBeenCalledTimes(1);
  stop();
});

test("recovers a dropped event stream and accepts confirmed external changes", async () => {
  vi.useFakeTimers();
  const device = bulb();
  const transport = mockApi([device]);
  const store = new LightStore(transport.api);
  const stop = store.start();
  await vi.advanceTimersByTimeAsync(0);
  transport.emit({ type: "snapshot", devices: [device] });
  transport.close();
  expect(store.getSnapshot().connection).toBe("reconnecting");
  await vi.advanceTimersByTimeAsync(500);
  expect(transport.api.events).toHaveBeenCalledTimes(2);
  transport.emit({ type: "snapshot", devices: [device] });
  const changed: Device = {
    ...device,
    confirmed_state: {
      power: true,
      brightness: 58,
      rgb: null,
      temperature: 3000,
      scene: null,
    },
  };
  transport.emit({ type: "device_updated", device: changed });
  expect(store.getSnapshot()).toMatchObject({
    connection: "live",
    lights: [{ state: { power: true, brightness: 58 } }],
  });
  stop();
});
