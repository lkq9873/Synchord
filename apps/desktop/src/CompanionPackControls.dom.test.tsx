// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { CompanionPackStatus } from "./desktopHostContract";

const host = vi.hoisted(() => ({
  status: undefined as CompanionPackStatus | undefined,
  calls: [] as [string, unknown][],
  listeners: new Set<(status: CompanionPackStatus) => void>(),
}));
vi.mock("./desktopHost", () => ({
  invokeHost: vi.fn(async (command: string, payload: unknown) => {
    host.calls.push([command, payload]);
    return host.status;
  }),
  listenHost: vi.fn(async (_event: string, handler: (status: CompanionPackStatus) => void) => {
    host.listeners.add(handler);
    return () => { host.listeners.delete(handler); };
  }),
}));

import { CompanionPackControls } from "./CompanionPackControls";
import { packBytes } from "./companionPacks";

const BYTES = packBytes("gpt");
const status = (state: CompanionPackStatus["state"], extra: Partial<CompanionPackStatus> = {}): CompanionPackStatus => ({ pet: "gpt", state, bytes: BYTES, received: 0, ...extra });
const said = (next: CompanionPackStatus) => act(() => { for (const listener of host.listeners) listener(next); });

beforeEach(() => {
  host.status = status("absent");
  host.calls = [];
  host.listeners.clear();
});
afterEach(cleanup);

// A character's clips are downloaded when she is chosen.
describe("choosing a companion whose clips are downloaded", () => {
  it("says her size, chooses her and fetches her set, then shows it arriving and stops it", async () => {
    const onChoose = vi.fn();
    render(<CompanionPackControls chosen={false} name="GPT" onChoose={onChoose} pet="gpt" />);
    const size = `${Math.round(BYTES / 1e6)} MB`;
    fireEvent.click(await screen.findByRole("button", { name: `Download and choose · ${size}` }));
    expect(onChoose).toHaveBeenCalledOnce();
    expect(host.calls).toContainEqual(["companionPackDownload", { pet: "gpt" }]);
    said(status("downloading", { received: 42e6 }));
    expect((screen.getByRole("progressbar", { name: "Downloading GPT" }) as HTMLProgressElement).value).toBe(42e6);
    expect(screen.getByText(`Downloading… 42 MB of ${size}`)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(host.calls).toContainEqual(["companionPackCancel", { pet: "gpt" }]);
  });

  it("says why a download stopped and tries again", async () => {
    host.status = status("failed", { error: "gpt-wave.webm: the server answered 503." });
    render(<CompanionPackControls chosen name="GPT" onChoose={vi.fn()} pet="gpt" />);
    expect((await screen.findByRole("alert")).textContent).toBe("The download stopped: gpt-wave.webm: the server answered 503.");
    fireEvent.click(screen.getByRole("button", { name: /^Try again/ }));
    expect(host.calls).toContainEqual(["companionPackDownload", { pet: "gpt" }]);
  });

  it("chooses a downloaded companion at once, and deletes her set while another is worn", async () => {
    host.status = status("ready", { received: BYTES });
    const onChoose = vi.fn();
    const view = render(<CompanionPackControls chosen={false} name="GPT" onChoose={onChoose} pet="gpt" />);
    fireEvent.click(await screen.findByRole("button", { name: "Select" }));
    expect(onChoose).toHaveBeenCalledOnce();
    expect(host.calls.some(([command]) => command === "companionPackDownload")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: /^Delete download/ }));
    expect(host.calls).toContainEqual(["companionPackRemove", { pet: "gpt" }]);
    // Worn, she is not deleted from under herself.
    view.rerender(<CompanionPackControls chosen name="GPT" onChoose={onChoose} pet="gpt" />);
    await waitFor(() => expect(screen.queryByRole("button", { name: /^Delete download/ })).toBeNull());
    expect((screen.getByRole("button", { name: "Selected" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("offers only the download where she is worn but her set is not here", async () => {
    render(<CompanionPackControls chosen name="GPT" onChoose={vi.fn()} pet="gpt" />);
    expect(await screen.findByRole("button", { name: /^Download · / })).toBeTruthy();
  });
});
