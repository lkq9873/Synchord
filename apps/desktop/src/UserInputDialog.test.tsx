// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { UserInputDialog, inputValid } from "./UserInputDialog";
import { LocaleProvider } from "./locale";
import type { UserInputRequest } from "./generated/UserInputRequest";
const request: UserInputRequest = { inputId: "input-1", sessionId: "session-1", turnId: "turn-1", title: "Choose format", fields: [
  { id: "format", label: "Format", description: "Select an output", kind: "single_select", choices: [{ value: "short", label: "Summary", description: "Short output" }, { value: "long", label: "Detailed", description: "Full output" }], required: true, minimum: null, maximum: null, minLength: null, maxLength: null, alternativeTo: null, minItems: null, maxItems: null },
  { id: "custom", label: "Other", description: "Your answer", kind: "text", choices: [], required: false, minimum: null, maximum: null, minLength: null, maxLength: null, alternativeTo: null, minItems: null, maxItems: null },
] };
describe("UserInputDialog", () => {
  it("requires a deliberate answer and sends choices plus free text", () => {
    const answer=vi.fn(); const view=render(<LocaleProvider locale="en"><UserInputDialog request={request} agentName="Codex" sending={false} failed={false} onAnswer={answer} /></LocaleProvider>);
    expect((screen.getByRole("button",{name:"Send answers"}) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("radio",{name:/Summary/}) as HTMLInputElement).checked).toBe(false);
    fireEvent.click(screen.getByRole("radio",{name:/Summary/}));fireEvent.change(screen.getByRole("textbox",{name:"Other"}),{target:{value:"Keep code examples"}});
    fireEvent.click(screen.getByRole("button",{name:"Send answers"}));expect(answer).toHaveBeenCalledWith({action:"accept",values:{format:"short",custom:"Keep code examples"}});view.unmount();
  });
  it("accepts a Muse custom answer instead of required selections and enforces multi-select limits", () => {
    const multi = { ...request.fields[0], kind: "multi_select" as const, minItems: 1, maxItems: 1 };
    const custom = { ...request.fields[1], alternativeTo: "format", maxLength: 500 };
    expect(inputValid([multi, custom], { format: ["short", "long"] })).toBe(false);
    expect(inputValid([multi, custom], { custom: "自己的答案" })).toBe(true);
    expect(inputValid([multi, custom], { custom: "x".repeat(501) })).toBe(false);
    const answer = vi.fn();
    const view = render(<LocaleProvider locale="zh-Hans"><UserInputDialog request={{ ...request, fields: [multi, custom] }} agentName="Muse Code" sending={false} failed={false} onAnswer={answer} /></LocaleProvider>);
    fireEvent.click(screen.getByRole("checkbox", { name: /Summary/ }));
    fireEvent.change(screen.getByRole("textbox", { name: "自定义回答" }), { target: { value: "自己的答案" } });
    expect((screen.getByRole("checkbox", { name: /Summary/ }) as HTMLInputElement).checked).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "发送回答" }));
    expect(answer).toHaveBeenCalledWith({ action: "accept", values: { custom: "自己的答案" } });
    view.unmount();
  });
  it("Escape cancels without accepting or leaking the draft", () => {
    const answer=vi.fn();const view=render(<LocaleProvider locale="zh-Hans"><UserInputDialog request={request} agentName="Claude Code" sending={false} failed={false} onAnswer={answer} /></LocaleProvider>);
    fireEvent.change(screen.getByRole("textbox",{name:"Other"}),{target:{value:"Unsent"}});fireEvent.keyDown(document,{key:"Escape"});expect(answer).toHaveBeenCalledWith({action:"cancel",values:{}});view.unmount();
  });
  it("skip is independent of required fields", () => {
    const answer=vi.fn();const view=render(<LocaleProvider locale="ja"><UserInputDialog request={request} agentName="Agent" sending={false} failed={false} onAnswer={answer} /></LocaleProvider>);
    fireEvent.click(screen.getByRole("button",{name:"スキップ"}));expect(answer).toHaveBeenCalledWith({action:"decline",values:{}});view.unmount();
  });
  it("names the MCP server that asks, and opens its page only on the person's word", () => {
    const opened = vi.spyOn(window, "open").mockImplementation(() => null);
    const answer = vi.fn();
    const page: UserInputRequest = { inputId: "input-2", sessionId: "session-1", turnId: "turn-1", title: "Sign in to Probe", fields: [], askedBy: "probe", url: "https://probe.example/login?state=1" };
    const view = render(<LocaleProvider locale="en"><UserInputDialog request={page} agentName="Claude Code" sending={false} failed={false} onAnswer={answer} /></LocaleProvider>);
    expect(screen.getByText("Asked by the MCP server probe")).toBeTruthy();
    expect(screen.getByText("probe.example")).toBeTruthy();
    expect(opened).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Open in browser" }));
    expect(opened).toHaveBeenCalledWith("https://probe.example/login?state=1", "_blank", "noopener");
    expect(answer).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(answer).toHaveBeenCalledWith({ action: "accept", values: {} });
    fireEvent.click(screen.getByRole("button", { name: "Decline" }));
    expect(answer).toHaveBeenLastCalledWith({ action: "decline", values: {} });
    view.unmount();
    opened.mockRestore();
  });

  it("replies in the person's own words where the Agent takes that instead", () => {
    const onAnswer = vi.fn();
    const request = { inputId: "i", sessionId: "s", turnId: "t", title: "Which style?", clarifies: true,
      fields: [{ id: "style", label: "Style", kind: "single_select" as const, required: true, choices: [{ value: "A", label: "A" }, { value: "B", label: "B" }] }] } as unknown as UserInputRequest;
    render(<LocaleProvider locale="en"><UserInputDialog agentName="Muse Code" failed={false} onAnswer={onAnswer} request={request} sending={false} /></LocaleProvider>);
    fireEvent.click(screen.getByRole("button", { name: "Reply in your own words instead" }));
    const reply = screen.getByRole("textbox", { name: "Your reply" });
    expect((screen.getByRole("button", { name: "Send reply" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(reply, { target: { value: "  Neither: keep the current one. " } });
    fireEvent.click(screen.getByRole("button", { name: "Send reply" }));
    expect(onAnswer).toHaveBeenCalledWith({ action: "accept", values: {}, clarification: "Neither: keep the current one." });
    cleanup();
    // Not offered where the Agent takes no such reply.
    render(<LocaleProvider locale="en"><UserInputDialog agentName="Codex" failed={false} onAnswer={vi.fn()} request={{ ...request, clarifies: undefined } as unknown as UserInputRequest} sending={false} /></LocaleProvider>);
    expect(screen.queryByRole("button", { name: "Reply in your own words instead" })).toBeNull();
  });
  // Grok Build's plan mode (1.0.77, grok_questions.rs): its own two ways out;
  // a reply in the person's words would never reach Grok.
  it("offers Grok Build's plan mode Chat about this and Skip interview, not a reply in words", () => {
    cleanup();
    const onAnswer = vi.fn();
    const asked = { inputId: "i", sessionId: "s", turnId: "t", title: "Which letter?", clarifies: true,
      fields: [{ id: "letter", label: "Which letter?", kind: "single_select" as const, required: true, choices: [{ value: "A", label: "A" }, { value: "B", label: "B" }] }] } as unknown as UserInputRequest;
    render(<LocaleProvider locale="en"><UserInputDialog agent="grok" agentName="Grok Build" failed={false} onAnswer={onAnswer} request={asked} sending={false} /></LocaleProvider>);
    expect(screen.queryByRole("button", { name: "Reply in your own words instead" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Skip" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Chat about this" }));
    expect(onAnswer).toHaveBeenLastCalledWith({ action: "accept", values: {}, clarification: "Chat about this" });
    fireEvent.click(screen.getByRole("button", { name: "Skip interview" }));
    expect(onAnswer).toHaveBeenLastCalledWith({ action: "decline", values: {} });
    cleanup();
    // In Chinese, and outside plan mode Grok's question is the plain one.
    render(<LocaleProvider locale="zh-Hans"><UserInputDialog agent="grok" agentName="Grok Build" failed={false} onAnswer={vi.fn()} request={asked} sending={false} /></LocaleProvider>);
    expect(screen.getByRole("button", { name: "先聊聊" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "跳过提问" })).toBeTruthy();
    cleanup();
    render(<LocaleProvider locale="en"><UserInputDialog agent="grok" agentName="Grok Build" failed={false} onAnswer={vi.fn()} request={{ ...asked, clarifies: undefined } as unknown as UserInputRequest} sending={false} /></LocaleProvider>);
    expect(screen.queryByRole("button", { name: "Chat about this" })).toBeNull();
    expect(screen.getByRole("button", { name: "Skip" })).toBeTruthy();
  });
  // Grok Build 1.0.77 (grok_questions.rs): a single choice's snippet, shown
  // for the choice focused or chosen, never in its label or the answer.
  it("shows a choice's preview for the one focused or chosen, apart from its label", () => {
    cleanup();
    const onAnswer = vi.fn();
    const asked = { inputId: "i", sessionId: "s", turnId: "t", title: "Which snippet should stay?",
      fields: [{ id: "keep", label: "Which snippet should stay?", kind: "single_select" as const, required: true, choices: [
        { value: "Keep the guard", label: "Keep the guard", description: "", preview: "if items.is_empty() { return; }" },
        { value: "Keep the loop", label: "Keep the loop", description: "", preview: "for item in items { visit(item); }" }] }] } as unknown as UserInputRequest;
    render(<LocaleProvider locale="en"><UserInputDialog agent="grok" agentName="Grok Build" failed={false} onAnswer={onAnswer} request={asked} sending={false} /></LocaleProvider>);
    expect(document.querySelector(".user-input-preview")).toBeNull();
    fireEvent.focus(screen.getByRole("radio", { name: /Keep the loop/ }));
    expect(document.querySelector(".user-input-preview")?.textContent).toBe("for item in items { visit(item); }");
    fireEvent.click(screen.getByRole("radio", { name: /Keep the guard/ }));
    fireEvent.focus(screen.getByRole("radio", { name: /Keep the guard/ }));
    expect(document.querySelector(".user-input-preview")?.textContent).toBe("if items.is_empty() { return; }");
    expect(screen.getByRole("radio", { name: /Keep the guard/ }).closest("label")?.textContent).not.toContain("is_empty");
    fireEvent.click(screen.getByRole("button", { name: "Send answers" }));
    expect(onAnswer).toHaveBeenCalledWith({ action: "accept", values: { keep: "Keep the guard" } });
  });
  it("names the subagent that asks", () => {
    const asked = { ...request, turnId: undefined, subagent: "Shell Command Runner" } as UserInputRequest;
    render(<LocaleProvider locale="en"><UserInputDialog agentName="Antigravity" failed={false} onAnswer={vi.fn()} request={asked} sending={false} /></LocaleProvider>);
    expect(screen.getByText("Asked by the subagent Shell Command Runner")).toBeTruthy();
    cleanup();
    render(<LocaleProvider locale="zh-Hans"><UserInputDialog agentName="Antigravity" failed={false} onAnswer={vi.fn()} request={asked} sending={false} /></LocaleProvider>);
    expect(screen.getByText("子代理 Shell Command Runner 在问")).toBeTruthy();
    cleanup();
  });
});
