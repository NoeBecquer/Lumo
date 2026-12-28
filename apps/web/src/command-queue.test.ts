import { afterEach, expect, test, vi } from "vitest";
import type { Device, LightApi } from "./api";
import { CommandQueue } from "./command-queue";
import { bulb, deferred } from "./test/fixtures";

afterEach(() => vi.useRealTimers());

test("coalesces slider and color updates while preserving the newest position", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  const first = deferred<Device>();
  const send = vi
    .fn<LightApi["update"]>()
    .mockReturnValueOnce(first.promise)
    .mockResolvedValue(bulb());
  const queue = new CommandQueue(send, vi.fn(), vi.fn(), vi.fn());
  queue.enqueue("a", { brightness: 30 }, false);
  queue.enqueue("a", { brightness: 35, temperature: 3800 }, false);
  queue.enqueue(
    "a",
    { brightness: 65, rgb: { red: 200, green: 40, blue: 80 } },
    false,
  );
  expect(send).toHaveBeenCalledExactlyOnceWith("a", { brightness: 30 });
  expect(queue.pending("a")).toEqual({
    brightness: 65,
    rgb: { red: 200, green: 40, blue: 80 },
  });

  first.resolve(bulb());
  await vi.advanceTimersByTimeAsync(149);
  expect(send).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(1);
  expect(send).toHaveBeenLastCalledWith("a", {
    brightness: 65,
    rgb: { red: 200, green: 40, blue: 80 },
  });
  expect(queue.pending("a")).toBeUndefined();
});

test("sequences each light independently and sends power without the slider delay", async () => {
  const first = deferred<Device>();
  const send = vi
    .fn<LightApi["update"]>()
    .mockReturnValueOnce(first.promise)
    .mockResolvedValue(bulb());
  const queue = new CommandQueue(send, vi.fn(), vi.fn(), vi.fn());
  queue.enqueue("a", { brightness: 40 }, false);
  queue.enqueue("a", { power: true }, true);
  queue.enqueue("b", { power: true }, true);
  expect(send.mock.calls.map(([id]) => id)).toEqual(["a", "b"]);
  first.resolve(bulb());
  await first.promise;
  expect(send.mock.calls.map(([id]) => id)).toEqual(["a", "b", "a"]);
});
