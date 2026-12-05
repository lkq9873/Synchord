// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

const rpc = vi.hoisted(() => ({ callAgentd: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: rpc.callAgentd }));

import type { AgentKind } from "./generated/AgentKind";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import { startSelection, useStartChoices } from "./useStartChoices";

afterEach(() => { cleanup(); rpc.callAgentd.mockReset(); });

/** What `agent.startOptions` answers for a folder with two agents and two styles of its own. */
function catalog(agents = ["reviewer", "planner"], style = "default"): SessionConfigOption[] {
  return [
    { id: "agent_variant", name: "Agent", category: "behavior", currentValue: "", changeBehavior: "new_session",
      choices: [{ value: "", name: "Default", description: "Use Claude Code's configured agent." }, ...agents.map((value) => ({ value, name: value, description: `${value} agent` }))] },
    { id: "output_style", name: "Output style", category: "behavior", currentValue: style, changeBehavior: "live",
      choices: [{ value: "default", name: "Default" }, { value: "Concise", name: "Concise" }] },
  ];
}

function hook(initial: { agent?: AgentKind; workspacePath?: string; enabled?: boolean } = {}) {
  return renderHook((props: { agent: AgentKind; workspacePath: string; enabled: boolean }) => useStartChoices({ transport: "native", ...props }), {
    initialProps: { agent: "claude", workspacePath: "/agent/project", enabled: true, ...initial },
  });
}

describe("Claude Code's own choices for a new conversation", () => {
  it("asks the folder's catalog and sends only what differs from Claude Code's own", async () => {
    rpc.callAgentd.mockResolvedValue({ options: catalog() });
    const { result } = hook();
    expect(result.current.loading).toBe(true);
    await waitFor(() => expect(result.current.options).toHaveLength(2));
    expect(rpc.callAgentd).toHaveBeenCalledWith("agent.startOptions", { agent: "claude", transport: "native", workspacePath: "/agent/project" });
    expect(result.current.loading).toBe(false);
    // Nothing chosen: the conversation follows Claude Code's configured agent and style.
    expect(result.current.selection).toBeUndefined();
    act(() => result.current.choose("agent_variant", "reviewer"));
    act(() => result.current.choose("output_style", "Concise"));
    expect(result.current.options.map((option) => option.currentValue)).toEqual(["reviewer", "Concise"]);
    expect(result.current.selection).toEqual({ agentVariant: "reviewer", outputStyle: "Concise" });
    // Default again names nothing.
    act(() => result.current.choose("agent_variant", ""));
    act(() => result.current.choose("output_style", "default"));
    expect(result.current.selection).toBeUndefined();
    act(() => result.current.choose("agent_variant", "planner"));
    act(() => result.current.reset());
    expect(result.current.selection).toBeUndefined();
  });

  it("asks again for another folder and keeps none of the other folder's choices", async () => {
    rpc.callAgentd.mockResolvedValueOnce({ options: catalog() }).mockResolvedValueOnce({ options: catalog(["tester"]) });
    const { result, rerender } = hook();
    await waitFor(() => expect(result.current.options).toHaveLength(2));
    act(() => result.current.choose("agent_variant", "reviewer"));
    rerender({ agent: "claude", workspacePath: "/agent/other", enabled: true });
    // Never another project's agents while this one's are read.
    expect(result.current.options).toEqual([]);
    expect(result.current.loading).toBe(true);
    await waitFor(() => expect(result.current.options[0]?.choices.map((choice) => choice.value)).toEqual(["", "tester"]));
    expect(rpc.callAgentd).toHaveBeenLastCalledWith("agent.startOptions", { agent: "claude", transport: "native", workspacePath: "/agent/other" });
    expect(result.current.selection).toBeUndefined();
  });

  it("says why it could not read them, and reads them again on request", async () => {
    rpc.callAgentd.mockRejectedValueOnce(new Error("Claude Code is not installed")).mockResolvedValueOnce({ options: catalog() });
    const { result } = hook();
    await waitFor(() => expect(result.current.error).toBe("Claude Code is not installed"));
    expect(result.current.loading).toBe(false);
    expect(result.current.options).toEqual([]);
    act(() => result.current.retry());
    await waitFor(() => expect(result.current.options).toHaveLength(2));
    expect(result.current.error).toBeUndefined();
  });

  it("takes a conversation's agent and style into the next new conversation, when this folder lists them", async () => {
    rpc.callAgentd.mockResolvedValue({ options: catalog() });
    const { result, rerender } = hook({ enabled: false });
    act(() => result.current.preset({ agent_variant: "planner", output_style: "Concise" }));
    rerender({ agent: "claude", workspacePath: "/agent/project", enabled: true });
    await waitFor(() => expect(result.current.selection).toEqual({ agentVariant: "planner", outputStyle: "Concise" }));
    // A preset this folder does not list is not chosen.
    act(() => result.current.reset());
    rerender({ agent: "claude", workspacePath: "/agent/project", enabled: false });
    act(() => result.current.preset({ agent_variant: "gone" }));
    rerender({ agent: "claude", workspacePath: "/agent/project", enabled: true });
    await waitFor(() => expect(rpc.callAgentd).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.selection).toBeUndefined();
  });

  it("asks nothing for an Agent without such choices, nor while the start page is away", async () => {
    const { result, rerender } = hook({ agent: "codex" });
    rerender({ agent: "claude", workspacePath: "/agent/project", enabled: false });
    rerender({ agent: "claude", workspacePath: "", enabled: true });
    await new Promise((resolve) => setTimeout(resolve, 450));
    expect(rpc.callAgentd).not.toHaveBeenCalled();
    expect(result.current).toMatchObject({ options: [], loading: false, error: undefined, selection: undefined });
  });

  it("names a choice only when the catalog lists it", () => {
    expect(startSelection(catalog(), { agent_variant: "nobody", output_style: "Loud" })).toBeUndefined();
    expect(startSelection(catalog(["a"], "Concise"), { output_style: "default" })).toEqual({ outputStyle: "default" });
  });
});
