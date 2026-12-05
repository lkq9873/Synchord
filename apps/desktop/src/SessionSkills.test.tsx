// @vitest-environment jsdom
import { StrictMode } from "react";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { SessionSkillsPicker, skillDraft, useSessionSkills } from "./SessionSkills";
import type { SessionSkills } from "./generated/SessionSkills";

const rpc = vi.hoisted(() => vi.fn());
vi.mock("./rpc", () => ({ callAgentd: rpc }));
afterEach(() => { cleanup(); rpc.mockReset(); });
const catalog = (id: string): SessionSkills => ({ sessionId: id, supportsSteering: true, entries: [{ invocation: { reference: { sessionId: id, id: `${id}/skill.md` }, name: "audit", kind: "skill" }, description: "Inspect the project", inputHint: null }] });
function Picker({ id, enabled = true, select = vi.fn() }: { id: string; enabled?: boolean; select?: (entry: SessionSkills["entries"][number]) => void }) {
  return <SessionSkillsPicker {...useSessionSkills(id, enabled)} onSelect={select} />;
}
it("resolves only an unambiguous leading native selection, keeping arguments literal", () => {
  const data = catalog("a");
  expect(skillDraft("/audit /context $literal", undefined, data)).toEqual({ skill: data.entries[0], prompt: "/context $literal" });
  expect(skillDraft("$audit", undefined, data).prompt).toBe("");
  expect(skillDraft("please /audit", undefined, data).skill).toBeUndefined();
  expect(skillDraft("/audit", undefined, { ...data, entries: [...data.entries, ...data.entries] }).skill).toBeUndefined();
  expect(skillDraft("/context", data.entries[0], data).prompt).toBe("/context");
});
it("ignores a late catalog from another conversation and coalesces StrictMode reads", async () => {
  let resolveOld!: (value: SessionSkills) => void;
  rpc.mockImplementation((_method, p) => p.sessionId === "a" ? new Promise((resolve) => { resolveOld = resolve; }) : Promise.resolve(catalog("b")));
  const select = vi.fn();
  const view = render(<StrictMode><Picker id="a" select={select} /></StrictMode>);
  expect(rpc).toHaveBeenCalledTimes(1);
  view.rerender(<StrictMode><Picker id="b" select={select} /></StrictMode>);
  fireEvent.click(await screen.findByRole("button", { name: /\/audit/ }));
  expect(select).toHaveBeenLastCalledWith(catalog("b").entries[0]);
  await act(async () => resolveOld(catalog("a")));
  fireEvent.click(screen.getByRole("button", { name: /\/audit/ }));
  expect(select).toHaveBeenLastCalledWith(catalog("b").entries[0]);
  view.rerender(<Picker id="b" enabled={false} />);
  expect(screen.queryByRole("button", { name: /\/audit/ })).toBeNull();
});
it("reports a refused read, refreshes, and never presents failure as an empty catalog", async () => {
  rpc.mockRejectedValueOnce(new Error("CLI requires login")).mockResolvedValue(catalog("a"));
  render(<Picker id="a" />);
  expect((await screen.findByRole("status")).textContent).toContain("CLI requires login");
  expect(screen.queryByText("No matching invocable skills were reported.")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Refresh skills" }));
  expect(await screen.findByRole("button", { name: /\/audit/ })).toBeTruthy();
});
