// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ServiceNotice, serviceNeedsAttention, type NoticeSide } from "./ServiceNotice";

/**
 * The corner says nothing while every service answers: one line while one does not, with what brings it back.
 */
afterEach(cleanup);

const both = (windows: NoticeSide["state"]): NoticeSide[] => [
  { side: "wsl", name: "WSL · Ubuntu", state: "connected" },
  { side: "windows", name: "Windows", state: windows },
];

function notice(props: Partial<Parameters<typeof ServiceNotice>[0]> = {}) {
  const handlers = { onConnect: vi.fn(), onConnectSide: vi.fn(), onOpenSettings: vi.fn() };
  render(<ServiceNotice busy={false} connection="connected" label="Connecting…" {...handlers} {...props} />);
  return handlers;
}

describe("while every service answers", () => {
  it("says nothing, with one service or both", () => {
    notice();
    notice({ sides: both("connected") });
    expect(screen.queryByRole("status")).toBeNull();
    expect(serviceNeedsAttention("connected", both("connected"))).toBe(false);
  });
});

describe("while one does not", () => {
  it("names the side that is down and starts that side again", () => {
    const { onConnect, onConnectSide, onOpenSettings } = notice({ sides: both("failed") });
    expect(screen.getByRole("status").textContent).toContain("The Windows service is not connected");
    fireEvent.click(screen.getByRole("button", { name: "Reconnect" }));
    expect(onConnectSide).toHaveBeenCalledWith("windows");
    expect(onConnect).not.toHaveBeenCalled();
    // Its words open where the rest of the drawer went.
    fireEvent.click(screen.getByRole("button", { name: "The Windows service is not connected" }));
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
    expect(serviceNeedsAttention("connected", both("failed"))).toBe(true);
  });

  it("says a side is starting, with nothing to press", () => {
    notice({ sides: both("connecting") });
    expect(screen.getByRole("status").textContent).toContain("The Windows service is starting…");
    expect(screen.queryByRole("button", { name: "Reconnect" })).toBeNull();
  });

  it("reconnects the whole when nothing is connected, and not while busy", () => {
    notice({ connection: "disconnected", busy: true });
    expect(screen.getByRole("status").textContent).toContain("The Synchord service is not connected");
    const reconnect = screen.getByRole<HTMLButtonElement>("button", { name: "Reconnect" });
    expect(reconnect.disabled).toBe(true);
    cleanup();
    const handlers = notice({ connection: "disconnected" });
    fireEvent.click(screen.getByRole("button", { name: "Reconnect" }));
    expect(handlers.onConnect).toHaveBeenCalledTimes(1);
    expect(serviceNeedsAttention("disconnected")).toBe(true);
  });

  it("only says what it is doing while it connects", () => {
    notice({ connection: "connecting", sides: both("failed") });
    expect(screen.getByRole("status").textContent).toBe("Connecting…");
    expect(screen.queryByRole("button")).toBeNull();
    expect(serviceNeedsAttention("connecting", both("failed"))).toBe(false);
  });
});
