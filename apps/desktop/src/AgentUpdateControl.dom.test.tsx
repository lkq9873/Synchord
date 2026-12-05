// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { AgentUpdateControl } from "./AgentUpdateControl";
import type { AgentUpdateControlState } from "./useAgentUpdate";
import type { AgentUpdateSnapshot } from "./generated/AgentUpdateSnapshot";

afterEach(cleanup);

const update = (snapshot: Partial<AgentUpdateSnapshot>, rollback = vi.fn()): AgentUpdateControlState => ({
  snapshot: { target: "antigravity_server", phase: "current", installationAttempted: false, ...snapshot },
  connected: true, pending: false, unavailable: false, refreshFailed: false,
  check: vi.fn(), apply: vi.fn(), status: vi.fn(), rollback,
});

/**
 * Antigravity's server updates to its Hub's newest, tried before it is
 * switched to, and keeps the version before: gone back to in
 * one click, asked once in place.
 */
it("goes back to the version kept from before an update, asked once, and says it went back", () => {
  const rollback = vi.fn();
  const { rerender } = render(<AgentUpdateControl update={update({ currentVersion: "2.26.0", rollbackVersion: "2.22.0" }, rollback)} />);
  expect(screen.getByText(/The version before, 2\.22\.0, is kept\./)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Go back to 2.22.0" }));
  expect(rollback).not.toHaveBeenCalled();
  expect(screen.getByText(/Running conversations go on with the version they started with/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  fireEvent.click(screen.getByRole("button", { name: "Go back to 2.22.0" }));
  fireEvent.click(screen.getByRole("button", { name: "Go back to 2.22.0" }));
  expect(rollback).toHaveBeenCalledTimes(1);
  // Done: on the version kept, with none kept any more.
  rerender(<AgentUpdateControl update={update({ phase: "succeeded", currentVersion: "2.22.0", installationAttempted: true }, rollback)} />);
  expect(screen.getByText("Back on 2.22.0.")).toBeTruthy();
  expect(document.querySelector(".agent-update-state")?.textContent).toBe("Went back");
  expect(screen.queryByRole("button", { name: /Go back to/ })).toBeNull();
});

/**
 * Going back keeps the version just left, newer than the one in use, and the service may land elsewhere than asked:
 * the view says where it went, and calls the kept one newer.
 */
it("says the version a rollback reached, and the one kept after it as newer", () => {
  const rollback = vi.fn();
  const { rerender } = render(<AgentUpdateControl update={update({ currentVersion: "2.26.0", rollbackVersion: "2.22.0" }, rollback)} />);
  fireEvent.click(screen.getByRole("button", { name: "Go back to 2.22.0" }));
  fireEvent.click(screen.getByRole("button", { name: "Go back to 2.22.0" }));
  rerender(<AgentUpdateControl update={update({ phase: "succeeded", currentVersion: "2.19.1", rollbackVersion: "2.26.0", installationAttempted: true }, rollback)} />);
  expect(screen.getByText("Back on 2.19.1.")).toBeTruthy();
  expect(screen.getByText(/The newer version, 2\.26\.0, is kept\./)).toBeTruthy();
  expect(screen.getByRole("button", { name: "Go back to 2.26.0" })).toBeTruthy();
});

it("says what an upgrade of the server does before it is fetched, and offers no way back with nothing kept", () => {
  render(<AgentUpdateControl update={update({ phase: "available", checkId: "c", currentVersion: "2.22.0", targetVersion: "2.26.0" })} />);
  expect(screen.getByText(/the newest release on Antigravity's Hub/)).toBeTruthy();
  expect(screen.getByText(/tries 34 of its interfaces, without the model, before switching/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Go back to/ })).toBeNull();
});

/**
 * On Windows the service installs each Agent too:
 * Codex through npm, said as such; the vendor's own PowerShell way only where
 * the service's route is refused for a reason a retry would not change.
 */
it("says npm's way for Codex, and the vendor's PowerShell way where the service refuses", () => {
  const codex = (snapshot: Partial<AgentUpdateSnapshot>) => update({ target: "codex_cli", ...snapshot });
  const npm = { installerUrl: "https://registry.npmjs.org/@openai/codex", missingPrerequisites: [], requiresNode: true };
  const command = "npm install -g @openai/codex";
  const { rerender } = render(<AgentUpdateControl missing update={codex({ phase: "available", checkId: "c", targetVersion: "0.164.0", installation: npm })} fallback={command} />);
  expect(screen.getByText(/Installs Codex with npm \(Node\.js\), as OpenAI publishes it/)).toBeTruthy();
  expect(screen.queryByText(/install it yourself in PowerShell/)).toBeNull();
  rerender(<AgentUpdateControl missing update={codex({ phase: "failed", issue: "check_failed" })} fallback={command} />);
  expect(screen.getByText(`Or install it yourself in PowerShell with ${command}, then rescan the Agents.`)).toBeTruthy();
  // Busy is waited out, and a missing program is said as such: no fallback for those.
  rerender(<AgentUpdateControl missing update={codex({ phase: "failed", issue: "busy_sessions" })} fallback={command} />);
  expect(screen.queryByText(/install it yourself in PowerShell/)).toBeNull();
  rerender(<AgentUpdateControl missing update={codex({ phase: "failed", issue: "unsupported_installation", installation: { ...npm, missingPrerequisites: ["npm (Node.js)"] } })} fallback={command} />);
  expect(screen.getByRole("alert").textContent).toContain("npm (Node.js)");
  expect(screen.queryByText(/install it yourself in PowerShell/)).toBeNull();
});
