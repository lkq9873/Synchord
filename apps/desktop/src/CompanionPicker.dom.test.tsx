// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { CompanionPackStatus } from "./desktopHostContract";

const host = vi.hoisted(() => ({ statuses: {} as Record<string, CompanionPackStatus> }));
vi.mock("./desktopHost", () => ({
  invokeHost: vi.fn(async (command: string, payload: { pet?: string }) => command === "companionPackStatus" && payload.pet ? host.statuses[payload.pet] : undefined),
  listenHost: vi.fn(async () => () => undefined),
}));

import { CompanionPicker } from "./CompanionPicker";
import { packBytes, type PackPet } from "./companionPacks";
import { COMPANION_PICKER_IDS, type CompanionPet } from "./desktopSettings";
import { uiText } from "./i18n";

const copy = uiText.customization;
const status = (pet: PackPet, state: CompanionPackStatus["state"], received = 0): CompanionPackStatus => ({ pet, state, bytes: packBytes(pet), received });
const mb = (pet: PackPet) => Math.round(packBytes(pet) / 1e6);

function open(chosen: CompanionPet) {
  const onChoose = vi.fn();
  const onReorder = vi.fn();
  render(<CompanionPicker chosen={chosen} onChoose={onChoose} onReorder={onReorder} order={[...COMPANION_PICKER_IDS]} />);
  return { onChoose, onReorder };
}
/** Her cell in the row, by her name. */
const cell = (name: string) => screen.getByRole("button", { name: new RegExp(`^${name}`) }).closest("li")!;
const look = (name: string) => fireEvent.click(screen.getByRole("button", { name: new RegExp(`^${name}`) }));
const art = () => document.querySelector<HTMLImageElement>(".pet-stage-art > img")?.getAttribute("src") ?? "";
const playing = () => document.querySelector<HTMLElement>(".pet-stage-art .companion-video");
const moves = () => screen.getByRole("region", { name: copy.petMoves });
const move = (name: string) => within(moves()).getByRole("button", { name: new RegExp(`^${name}`) });

beforeEach(() => {
  host.statuses = { claude: status("claude", "ready", packBytes("claude")) };
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

// Busts in a row above, the one looked at below.
describe("the companion picker's row", () => {
  it("says under each bust what she is to this computer", async () => {
    host.statuses = {
      claude: status("claude", "ready", packBytes("claude")),
      gpt: status("gpt", "downloading", 31e6),
      gemini: status("gemini", "absent"),
      grok: status("grok", "failed"),
      muse: status("muse", "absent"),
    };
    open("gpt");
    await waitFor(() => expect(cell("Muse-chan").dataset.status).toBe("absent"));
    expect(cell("Synchord-chan").dataset.status).toBe("built-in");
    expect(cell("Synchord-chan").textContent).toContain("Built in");
    expect(cell("Claude-chan").textContent).toContain("Downloaded");
    expect(cell("Gemini-chan").textContent).toContain(`Download · ${mb("gemini")} MB`);
    // A download that stopped leaves her set still to fetch.
    expect(cell("Grok-chan").textContent).toContain(`Download · ${mb("grok")} MB`);
    // Choosing her started it: her cell shows how far, her name that she is worn.
    const gpt = cell("GPT-chan");
    expect(gpt.dataset.status).toBe("downloading");
    expect(gpt.textContent).toContain(`Downloading 31/${mb("gpt")} MB`);
    expect(gpt.querySelector<HTMLElement>(".pet-thumb-bar > i")!.style.width).toBe(`${Math.round(31e6 / packBytes("gpt") * 100)}%`);
    expect(document.querySelector(".pet-stage-head")!.textContent).toBe("GPT-chanIn use");
  });

  it("says the one worn is in use, and nothing of a set before the host has said", async () => {
    host.statuses = { claude: status("claude", "ready", packBytes("claude")) };
    open("claude");
    expect(cell("Gemini-chan").dataset.status).toBe("unknown");
    await waitFor(() => expect(cell("Claude-chan").dataset.status).toBe("in-use"));
    expect(cell("Claude-chan").querySelector(".pet-thumb-status.is-strong")!.textContent).toBe("In use");
    expect(cell("Synchord-chan").dataset.status).toBe("built-in");
  });

  it("drags a bust to change the order", () => {
    const { onReorder } = open("synchord");
    fireEvent.dragStart(cell("Muse-chan"));
    fireEvent.dragOver(cell("Synchord-chan"));
    expect(onReorder).toHaveBeenCalledWith(["muse", "synchord", "claude", "gpt", "gemini", "grok"]);
  });
});

describe("the one looked at", () => {
  it("opens on her everyday look with her focused one a click away, Synchord-chan's too", () => {
    open("synchord");
    expect(art()).toMatch(/synchord\.webp$/);
    fireEvent.click(within(screen.getByRole("group", { name: copy.petForms })).getByRole("button", { name: copy.petFormAgent }));
    expect(art()).toMatch(/synchord-agent\.webp$/);
    look("Claude-chan");
    expect(art()).toMatch(/claude\.webp$/);
    expect(within(screen.getByRole("group", { name: copy.petForms })).getByRole("button", { name: copy.petFormPlain }).getAttribute("aria-pressed")).toBe("true");
  });

  it("plays a row on her picture once her clips are here, and again or not at all", async () => {
    open("synchord");
    fireEvent.click(move("Thinking"));
    expect(playing()?.dataset).toMatchObject({ scene: "thinking", part: "enter" });
    expect(move("Thinking").getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(move("Done"));
    expect(playing()?.dataset).toMatchObject({ scene: "completed", part: "once" });
    // Hers begins with her change into her focus form, as the five's do.
    fireEvent.click(move("Long task"));
    expect(playing()?.dataset).toMatchObject({ scene: "agent", part: "before" });
    fireEvent.click(move("Dozing"));
    expect(playing()?.dataset).toMatchObject({ scene: "doze", part: "enter" });
    // Pressed again, it stops: her picture is back.
    fireEvent.click(move("Dozing"));
    expect(playing()).toBeNull();
    expect(art()).toMatch(/synchord\.webp$/);
    // The five's long task begins with her change into her focused form.
    look("Claude-chan");
    await waitFor(() => expect(move("Long task").hasAttribute("disabled")).toBe(false));
    fireEvent.click(move("Long task"));
    expect(playing()?.dataset).toMatchObject({ scene: "agent", part: "before" });
    // Her look's switch gives her picture back.
    fireEvent.click(within(screen.getByRole("group", { name: copy.petForms })).getByRole("button", { name: copy.petFormAgent }));
    expect(playing()).toBeNull();
    expect(art()).toMatch(/claude-agent\.webp$/);
  });

  it("keeps the rows read only until her set is here, and says so", async () => {
    host.statuses = { gpt: status("gpt", "downloading", 31e6), gemini: status("gemini", "absent") };
    open("synchord");
    for (const name of ["Gemini-chan", "GPT-chan"]) {
      look(name);
      await act(async () => { await Promise.resolve(); });
      const rows = within(moves()).getAllByRole("button");
      expect(rows).toHaveLength(8);
      for (const row of rows) expect(row.hasAttribute("disabled"), name).toBe(true);
      expect(moves().textContent).toContain(copy.petMovesNote);
    }
    // Her long-task row is her own, the five's in their focused form.
    expect(move("Long task").textContent).toContain("Focused after ~2 mins; relaxes when done");
  });

  it("gives her picture back when the clip does not play", () => {
    vi.useFakeTimers();
    open("synchord");
    fireEvent.click(move("Working"));
    expect(playing()?.dataset.scene).toBe("working");
    act(() => { vi.advanceTimersByTime(12_000); });
    expect(playing()).toBeNull();
    expect(art()).toMatch(/synchord\.webp$/);
  });
});
