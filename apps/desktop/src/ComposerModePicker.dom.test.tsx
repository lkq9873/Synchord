// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ComposerModePicker } from "./ComposerConfigPicker";
import { LocaleProvider } from "./locale";
import type { SessionConfigOption } from "./generated/SessionConfigOption";

afterEach(cleanup);

/**
 * Grok's approval policy is the process's `--always-approve` flag. An earlier change found
 * `/always-approve` reported `yolo: true` for `on`, `off`, and bare alike, so
 * no ACP call can take it back. The composer therefore has two jobs and only
 * two: say which policy this session is running under, and send anyone who
 * wants a different one to a new session.
 */
const grok: SessionConfigOption[] = [{
  id: "permission_mode",
  name: "Permission mode",
  category: "mode",
  currentValue: "always-approve",
  choices: [
    { value: "default", name: "Default", description: "Grok asks before running tools" },
    { value: "always-approve", name: "Always approve", description: "Auto-approves every tool execution" },
  ],
  changeBehavior: "new_session",
}];

describe("a launch-only mode in the composer", () => {
  function open(onChange = vi.fn(), onNewSession = vi.fn()) {
    render(<ComposerModePicker disabled={false} onChange={onChange} onNewSession={onNewSession} options={grok} />);
    fireEvent.click(screen.getByRole("button", { expanded: false }));
    return { onChange, onNewSession };
  }

  it("marks the running policy as the selected one", () => {
    open();
    expect(screen.getByRole("button", { name: /Always approve/, pressed: true })).not.toBeNull();
    expect(screen.getByRole("button", { name: /Default/, pressed: false })).not.toBeNull();
    expect(screen.getByText("New session only")).not.toBeNull();
  });

  it("never applies a change to the live session, only offers a new one", () => {
    const { onChange, onNewSession } = open();
    fireEvent.click(screen.getByRole("button", { name: /Default/ }));
    // A live apply here would report a policy the running process is not under.
    expect(onChange).not.toHaveBeenCalled();
    expect(onNewSession).toHaveBeenCalledWith("permission_mode", "default");
  });
});

/**
 * Dimensions that name themselves and say what they are: Grok
 * Build's live ask or auto beside its launch sandbox, Muse Code's permission
 * profile beside its approval mode, a new Grok conversation's web search.
 */
describe("dimensions that name themselves", () => {
  function openPicker(options: SessionConfigOption[], onChange = vi.fn()) {
    const { container } = render(<ComposerModePicker disabled={false} onChange={onChange} onNewSession={() => undefined} options={options} />);
    fireEvent.click(container.querySelector<HTMLButtonElement>(".composer-mode-trigger")!);
    return { popover: container.querySelector(".composer-mode-popover")!, onChange };
  }

  const headings = (popover: Element) => [...popover.querySelectorAll(".composer-config-heading strong")].map((heading) => heading.textContent);

  // Grok Build, 2026-10-16: ask/auto switches live; the sandbox it launched with does not.
  it("puts Grok Build's live ask or auto beside its launch mode, each under its own name", () => {
    const { popover, onChange } = openPicker([
      { id: "permission_mode", name: "Permission mode", currentValue: "always-approve", changeBehavior: "new_session",
        choices: [{ value: "always-approve", name: "Full access" }, { value: "default", name: "Ask before edits" }] },
      { id: "approval", name: "Approval", changeBehavior: "live", currentValue: "auto",
        description: "Ask before file edits, or approve tool calls, for this conversation. Grok's /always-approve. The sandbox stays the one this conversation started with.",
        choices: [{ value: "ask", name: "Ask", description: "Ask before file edits" }, { value: "auto", name: "Auto-approve", description: "Approve tool calls in this conversation" }] },
    ]);
    expect(headings(popover)).toEqual(["Permission mode", "Approval"]);
    expect(popover.querySelector(".composer-mode-note")?.textContent).toContain("The sandbox stays the one this conversation started with.");
    const ask = [...popover.querySelectorAll("button")].find((button) => button.querySelector("strong")?.textContent === "Ask")!;
    fireEvent.click(ask);
    expect(onChange).toHaveBeenCalledWith("approval", "ask");
  });

  // Muse Code's profile governs; its approval mode is one axis it reports.
  it("names Muse Code's permission profile as itself, beside its approval mode", () => {
    const { popover } = openPicker([
      { id: "permission_mode", name: "Approval mode", currentValue: "allowAll", changeBehavior: "live", choices: [{ value: "allowAll", name: "Allow all in sandbox" }] },
      { id: "permission_profile", name: "Permission profile", category: "mode", currentValue: ":auto-review", changeBehavior: "live",
        description: "Muse's own permission profiles, applied to the running session. A profile sets Muse's filesystem, network, approval and reviewer behavior together; the approval mode above remains the mode Muse reports separately.",
        choices: [{ value: ":read-only", name: "Read only" }, { value: ":auto-review", name: "Auto-review" }] },
    ]);
    expect(headings(popover)).toEqual(["Permission mode", "Permission profile"]);
    expect(popover.querySelector(".composer-mode-note")?.textContent).toContain("the approval mode above remains the mode Muse reports separately");
  });

  // Grok Build's web search is chosen beside it in the Agent menu, as its
  // conversation starts: not among how it may act.
  it("keeps Grok Build's web search out of the approval menu", () => {
    const { popover } = openPicker([
      { id: "permission_mode", name: "Permission mode", currentValue: "always-approve", changeBehavior: "live", choices: [{ value: "always-approve", name: "Full access" }] },
      { id: "web_search", name: "Web search", currentValue: "on", changeBehavior: "live", choices: [{ value: "on", name: "On" }, { value: "off", name: "Off" }] },
    ]);
    expect(headings(popover)).toEqual(["Permission mode"]);
  });

  // Codex's Default or Plan is a mode of its own, not a second approval mode
  // (a build titled both 审批模式).
  it("titles only the approval dimension as the approval mode, in the window's language", () => {
    const codex: SessionConfigOption[] = [
      { id: "mode", name: "Mode", category: "mode", currentValue: "default", changeBehavior: "live",
        choices: [{ value: "default", name: "Default" }, { value: "plan", name: "Plan" }] },
      { id: "permission_mode", name: "Permissions", category: "mode", currentValue: "agent-full-access", changeBehavior: "live",
        choices: [{ value: "agent-full-access", name: "Full access" }] },
    ];
    const { container } = render(<LocaleProvider locale="zh-Hans"><ComposerModePicker disabled={false} onChange={vi.fn()} onNewSession={() => undefined} options={codex} /></LocaleProvider>);
    fireEvent.click(container.querySelector<HTMLButtonElement>(".composer-mode-trigger")!);
    expect(headings(container.querySelector(".composer-mode-popover")!)).toEqual(["模式", "审批模式"]);
  });
});

/**
 * Claude Code's own agent: another agent is a new
 * conversation. Its output style is the model menu's, so it is not among the modes.
 */
describe("Claude Code's agent and output style", () => {
  const headings = (popover: Element) => [...popover.querySelectorAll(".composer-config-heading strong")].map((heading) => heading.textContent);
  const claude: SessionConfigOption[] = [
    { id: "permission_mode", name: "Permission mode", currentValue: "default", changeBehavior: "live", choices: [{ value: "default", name: "Default" }] },
    { id: "agent_variant", name: "Agent", category: "behavior", currentValue: "", changeBehavior: "new_session",
      choices: [{ value: "", name: "Default", description: "Use Claude Code's configured agent." }, { value: "reviewer", name: "reviewer", description: "Reviews diffs before they land" }] },
    { id: "output_style", name: "Output style", category: "behavior", currentValue: "default", changeBehavior: "live",
      choices: [{ value: "default", name: "Default" }, { value: "Concise", name: "Concise" }] },
  ];

  it("starts another agent anew, and leaves the style to the model menu", () => {
    const onChange = vi.fn();
    const onNewSession = vi.fn();
    const { container } = render(<ComposerModePicker disabled={false} onChange={onChange} onNewSession={onNewSession} options={claude} />);
    fireEvent.click(container.querySelector<HTMLButtonElement>(".composer-mode-trigger")!);
    const popover = container.querySelector(".composer-mode-popover")!;
    expect(headings(popover)).toEqual(["Permission mode", "Agent"]);
    expect([...popover.querySelectorAll(".composer-config-heading small")].map((node) => node.textContent)).toEqual(["Next send", "New session only"]);
    // The agent's own words for itself are its data, shown as they are.
    expect(screen.getByText("Reviews diffs before they land")).not.toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /reviewer/ }));
    expect(onNewSession).toHaveBeenCalledWith("agent_variant", "reviewer");
    expect(onChange).not.toHaveBeenCalled();
  });

  it("says when each applies and what it is still reading, in the window's language", () => {
    const start = claude.map((option) => ({ ...option, changeBehavior: "live" as const }));
    const { container } = render(<LocaleProvider locale="zh-Hans"><ComposerModePicker disabled={false} footer={<p className="composer-mode-note">正在读取</p>}
      notes={{ agent_variant: "开始前选，之后不能改" }} onChange={vi.fn()} onNewSession={() => undefined} options={start} /></LocaleProvider>);
    fireEvent.click(container.querySelector<HTMLButtonElement>(".composer-mode-trigger")!);
    const popover = container.querySelector(".composer-mode-popover")!;
    expect(headings(popover)).toEqual(["审批模式", "Agent"]);
    expect([...popover.querySelectorAll(".composer-config-heading small")].map((node) => node.textContent)).toEqual(["下一次发送", "开始前选，之后不能改"]);
    expect(screen.getByRole("button", { name: /用 Claude Code 设定的 agent。/ })).not.toBeNull();
    expect(popover.querySelector(".composer-mode-footer")?.textContent).toBe("正在读取");
  });
});

it("says what it is given in place of its first mode, and what it is still reading", () => {
  const { container } = render(<ComposerModePicker disabled={false} footer={<p>Reading…</p>} label="Reading…" onChange={vi.fn()} onNewSession={() => undefined} options={[]} />);
  const trigger = container.querySelector<HTMLButtonElement>(".composer-mode-trigger")!;
  expect(trigger.textContent).toBe("Reading…");
  fireEvent.click(trigger);
  expect(container.querySelector(".composer-mode-footer")?.textContent).toBe("Reading…");
});

// The next setting is chosen in the same open menu, not after opening it again.
describe("several dimensions", () => {
  const codex: SessionConfigOption[] = [
    { id: "mode", name: "Permissions", category: "mode", currentValue: "agent", changeBehavior: "live",
      choices: [{ value: "read-only", name: "Read only" }, { value: "agent", name: "Agent" }] },
    { id: "collaboration_mode", name: "Mode", category: "mode", currentValue: "default", changeBehavior: "live",
      choices: [{ value: "default", name: "Default" }, { value: "plan", name: "Plan" }] },
  ];

  it("stays open for the other dimension after a choice in one, and closes where there is one", () => {
    const onChange = vi.fn();
    const { container } = render(<ComposerModePicker disabled={false} onChange={onChange} onNewSession={() => undefined} options={codex} />);
    fireEvent.click(container.querySelector<HTMLButtonElement>(".composer-mode-trigger")!);
    fireEvent.click(screen.getByRole("button", { name: /^Plan/ }));
    expect(onChange).toHaveBeenCalledWith("collaboration_mode", "plan");
    expect(container.querySelector(".composer-mode-popover")).not.toBeNull();
    cleanup();
    const single = render(<ComposerModePicker disabled={false} onChange={vi.fn()} onNewSession={() => undefined} options={[codex[0]]} />);
    fireEvent.click(single.container.querySelector<HTMLButtonElement>(".composer-mode-trigger")!);
    fireEvent.click(screen.getByRole("button", { name: /^Read only/ }));
    expect(single.container.querySelector(".composer-mode-popover")).toBeNull();
  });
});
