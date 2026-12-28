import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { App } from "./App";
import { LightCard } from "./LightCard";
import { LightStore } from "./light-store";
import { bulb, mockApi } from "./test/fixtures";

afterEach(cleanup);

test("shows only supported controls and sends a power change by device ID", () => {
  const full = bulb();
  const device = bulb({
    info: full.info && {
      ...full.info,
      capabilities: {
        ...full.info.capabilities,
        brightness: false,
        rgb: false,
        tunable_white: false,
      },
    },
  });
  const change = vi.fn();
  render(
    <LightCard
      light={{
        device,
        name: "Desk lamp",
        state: device.confirmed_state,
        pending: false,
      }}
      reachable
      onChange={change}
      onRename={vi.fn()}
    />,
  );
  expect(screen.queryByRole("slider")).toBeNull();
  expect(screen.queryByRole("button", { name: "Custom" })).toBeNull();
  fireEvent.click(screen.getByRole("switch", { name: "Desk lamp power" }));
  expect(change).toHaveBeenCalledExactlyOnceWith(
    device.id,
    { power: true },
    true,
  );
});

test("uses the color presets, exposes an interactive picker and leaves white controls available", () => {
  const device = bulb();
  const change = vi.fn();
  render(
    <LightCard
      light={{
        device,
        name: "Desk lamp",
        state: device.confirmed_state,
        pending: false,
      }}
      reachable
      onChange={change}
      onRename={vi.fn()}
    />,
  );
  expect(
    screen.getByRole("slider", { name: "Desk lamp white temperature" }),
  ).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Color" }));
  fireEvent.click(
    screen.getByRole("button", { name: "Lilac color for Desk lamp" }),
  );
  expect(change).toHaveBeenCalledExactlyOnceWith(
    device.id,
    { rgb: { red: 182, green: 156, blue: 255 } },
    true,
  );
  fireEvent.click(screen.getByRole("button", { name: "Custom" }));
  expect(screen.getByRole("textbox", { name: "Hex color" })).toBeTruthy();
  expect(screen.getAllByRole("slider").length).toBeGreaterThan(1);
});

test("discovers devices and applies global power only to reachable lights", async () => {
  const online = bulb();
  const offline = bulb({
    id: "02000000ab02",
    name: "Hallway",
    availability: "unavailable",
  });
  const { api } = mockApi([online, offline]);
  api.update.mockResolvedValue(online);
  render(<App store={new LightStore(api)} />);
  expect(screen.getByRole("heading", { name: "Loading lights" })).toBeTruthy();
  const light = await screen.findByRole("article", { name: "Hallway" });
  expect(
    (within(light).getByRole("switch") as HTMLButtonElement).disabled,
  ).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Discover lights" }));
  expect(api.discover).toHaveBeenCalledOnce();
  fireEvent.click(screen.getByRole("button", { name: "Turn all on" }));
  expect(api.update).toHaveBeenCalledExactlyOnceWith(online.id, {
    power: true,
  });
});
