// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import { MuseHealthDialog } from "./MuseHealthDialog";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

// Muse Code's health, read only (session.museMaintenance.read).
it("shows what Muse Code reports of itself, and what could not be checked, with nothing to repair", async () => {
  vi.mocked(callAgentd).mockResolvedValue({
    sessionId: "m1", version: "1.4.24",
    config: { generation: "7", schemaVersion: 2, sources: [{ plane: "enterprise", sourceClass: "file", state: "absent" }, { plane: "user", sourceClass: "file", state: "present" }] },
    modelProfile: { model: "muse-spark-1.2", text: "reasoning: medium (default)\ncontext: 256k" },
    note: "No enterprise configuration document is present, so `muse config validate` has nothing to check.",
  });
  render(<LocaleProvider locale="en"><MuseHealthDialog onClose={vi.fn()} sessionId="m1" /></LocaleProvider>);
  expect(await screen.findByText("1.4.24")).toBeTruthy();
  expect(callAgentd).toHaveBeenCalledWith("session.museMaintenance.read", { sessionId: "m1" });
  expect(screen.getByText("Generation 7")).toBeTruthy();
  expect(screen.getByText("Model profile: muse-spark-1.2")).toBeTruthy();
  expect(screen.getByText(/reasoning: medium/)).toBeTruthy();
  expect(screen.getByRole("note").textContent).toContain("has nothing to check");
  // Read only: Close is the one thing to press.
  expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual(["Close"]);
});
