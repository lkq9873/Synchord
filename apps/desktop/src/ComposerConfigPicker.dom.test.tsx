// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { ComposerConfigPicker, ComposerModePicker } from "./ComposerConfigPicker";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import { LocaleProvider } from "./locale";

afterEach(cleanup);
// The model menu as Claude's desktop app has it: the
// models one line each, the effort a row whose tiers open beside the menu, the
// Agent's own options under it.
const control = () => screen.getByTitle("Model and reasoning effort") as HTMLButtonElement;
const menu = () => screen.getByRole("group", { name: "Model and reasoning effort" });
const panel = (name: string) => screen.getByRole("listbox", { name });
const onOff = [{ value: "off", name: "Off" }, { value: "on", name: "On" }];
const options: SessionConfigOption[] = [
  { id: "model", name: "Model", currentValue: "model-a", changeBehavior: "live",
    choices: [{ value: "model-a", name: "Model A", description: "The first one" }, { value: "model-b", name: "Model B" }] },
  { id: "reasoning_effort", name: "Reasoning effort", currentValue: "low", choices: [{ value: "low", name: "Low" }, { value: "high", name: "High" }], changeBehavior: "new_session" },
];
const open = () => fireEvent.click(control());

/**
 * The picker as a page holds it: a choice comes back as the option's value,
 * and a model with the rows its Agent gives it.
 */
function Held({ initial, rowsOf, onChange, changing }: { initial: SessionConfigOption[]; rowsOf?: (model: string) => SessionConfigOption[]; onChange: (id: string, value: string) => void; changing?: string }) {
  const [held, setHeld] = useState(initial);
  return <ComposerConfigPicker changing={changing} disabled={false} options={held} onNewSession={vi.fn()} onChange={(id, value) => {
    onChange(id, String(value));
    setHeld((current) => id === "model" && rowsOf
      ? [{ ...current.find((option) => option.id === "model")!, currentValue: value }, ...rowsOf(String(value))]
      : current.map((option) => option.id === id ? { ...option, currentValue: value } : option));
  }} />;
}

it("lists the models one line each, what each is in its tooltip, and applies the one chosen", () => {
  const onChange = vi.fn();
  render(<Held initial={options} onChange={onChange} />);
  open();
  const models = within(menu()).getByRole("listbox", { name: "Model" });
  const first = within(models).getByRole("option", { name: "Model A" });
  expect(first.getAttribute("aria-selected")).toBe("true");
  expect(first.getAttribute("title")).toBe("Model A\nThe first one");
  expect(first.textContent).not.toContain("The first one");
  // Opened, the focus is on the chosen model.
  expect(document.activeElement).toBe(first);
  fireEvent.click(within(models).getByRole("option", { name: "Model B" }));
  expect(onChange).toHaveBeenCalledExactlyOnceWith("model", "model-b");
  // A model with the same rows closes the menu and gives the focus back to its control.
  expect(screen.queryByRole("group", { name: "Model and reasoning effort" })).toBeNull();
  expect(document.activeElement).toBe(control());
});

/** A model with no tiers, one with tiers, and one with tiers and Grok Build's context window. */
const plain: SessionConfigOption[] = [{ id: "model", name: "Model", currentValue: "model-a", changeBehavior: "live",
  choices: [{ value: "model-a", name: "Model A" }, { value: "model-b", name: "Model B" }, { value: "model-c", name: "Model C" }] }];
const tiered = { id: "reasoning_effort", name: "Reasoning effort", currentValue: "low", choices: [{ value: "low", name: "Low" }, { value: "high", name: "High" }], changeBehavior: "live" } satisfies SessionConfigOption;
const windowed = { id: "context_window", name: "Context window", currentValue: "256000", changeBehavior: "live", choices: [{ value: "256000", name: "256k" }, { value: "2000000", name: "2M" }] } satisfies SessionConfigOption;
const rowsOf = (model: string): SessionConfigOption[] => model === "model-a" ? [] : model === "model-b" ? [tiered] : [tiered, windowed];

// What a choice brings is set in the same open menu, not after opening it again.
it("keeps the menu open on the first row a model brings, its choices beside it", () => {
  const onChange = vi.fn();
  render(<Held initial={plain} onChange={onChange} rowsOf={rowsOf} />);
  open();
  fireEvent.click(screen.getByRole("option", { name: "Model B" }));
  expect(onChange).toHaveBeenCalledExactlyOnceWith("model", "model-b");
  const effortRow = within(menu()).getByRole("button", { name: /^Reasoning effort/ });
  expect(document.activeElement).toBe(effortRow);
  fireEvent.click(within(panel("Reasoning effort")).getByRole("option", { name: /^High/ }));
  expect(onChange).toHaveBeenLastCalledWith("reasoning_effort", "high");
  // Then the next model brings a row the last one had not: it is the one in focus.
  open();
  fireEvent.click(screen.getByRole("option", { name: "Model C" }));
  expect(document.activeElement).toBe(within(menu()).getByRole("button", { name: /^Context window/ }));
  expect(panel("Context window")).toBeTruthy();
  // And one with fewer rows closes it, as any choice does.
  fireEvent.click(within(menu()).getByRole("option", { name: "Model B" }));
  expect(screen.queryByRole("group", { name: "Model and reasoning effort" })).toBeNull();
});

it("in a conversation, waits for the Agent's answer before it closes or leads on", () => {
  const onChange = vi.fn();
  const onC = [{ ...plain[0], currentValue: "model-c" }, ...rowsOf("model-c")];
  const view = (held: SessionConfigOption[], changing?: string) => <ComposerConfigPicker changing={changing} disabled={false} options={held} onChange={onChange} onNewSession={vi.fn()} />;
  const { rerender } = render(view(plain));
  open();
  fireEvent.click(screen.getByRole("option", { name: "Model C" }));
  // Asked, not yet applied: the menu waits, its rows held still while the Agent applies it.
  expect(menu()).toBeTruthy();
  rerender(view(plain, "model"));
  expect(within(menu()).getByRole("option", { name: "Model C" }).hasAttribute("disabled")).toBe(true);
  rerender(view(onC));
  expect(document.activeElement).toBe(within(menu()).getByRole("button", { name: /^Reasoning effort/ }));

  // Refused, the model is as it was: the menu closes as after any choice.
  cleanup();
  const again = render(view(plain));
  open();
  fireEvent.click(screen.getByRole("option", { name: "Model C" }));
  again.rerender(view(plain, "model"));
  again.rerender(view(plain));
  expect(screen.queryByRole("group", { name: "Model and reasoning effort" })).toBeNull();
});

it("closes as after any choice when the change never begins", () => {
  vi.useFakeTimers();
  try {
    // A page that keeps the model as it was: its conversation could not start.
    render(<ComposerConfigPicker disabled={false} options={plain} onChange={vi.fn()} onNewSession={vi.fn()} />);
    open();
    fireEvent.click(screen.getByRole("option", { name: "Model B" }));
    expect(menu()).toBeTruthy();
    act(() => { vi.advanceTimersByTime(4000); });
    expect(screen.queryByRole("group", { name: "Model and reasoning effort" })).toBeNull();
    expect(document.activeElement).toBe(control());
  } finally {
    vi.useRealTimers();
  }
});

it("names a model with the version its Agent puts in what it says of it", () => {
  const claude: SessionConfigOption[] = [{ id: "model", name: "Model", currentValue: "opus", changeBehavior: "live", choices: [
    { value: "opus", name: "Opus", description: "Opus 5.5 · Best for everyday, complex tasks · $4/$20 per Mtok" },
    { value: "custom", name: "Custom", description: "Custom model · 2" },
  ] }];
  render(<ComposerConfigPicker disabled={false} options={claude} onChange={vi.fn()} onNewSession={vi.fn()} />);
  expect(control().textContent).toContain("Opus 5.5");
  open();
  expect(screen.getByRole("option", { name: "Opus 5.5" })).toBeTruthy();
  expect(screen.getByRole("option", { name: "Custom" })).toBeTruthy();
});

it("lists the effort's tiers beside the menu, the row pointed at, and routes a launch-only one to a new conversation", () => {
  const onChange = vi.fn(), onNewSession = vi.fn();
  render(<ComposerConfigPicker disabled={false} options={options} onChange={onChange} onNewSession={onNewSession} />);
  open();
  expect(screen.queryByRole("listbox", { name: "Reasoning effort" })).toBeNull();
  const row = within(menu()).getByRole("button", { name: /Reasoning effort/ });
  expect(row.textContent).toContain("Low");
  fireEvent.mouseEnter(row);
  expect(row.getAttribute("aria-expanded")).toBe("true");
  const tiers = panel("Reasoning effort");
  expect(within(tiers).getAllByRole("option").map((each) => each.textContent)).toEqual(["Low", "HighUses more"]);
  expect(within(tiers).getByRole("option", { name: "Low" }).getAttribute("aria-selected")).toBe("true");
  // It can change only in a new conversation, and says so.
  expect(screen.getAllByText("New session only").length).toBeGreaterThan(0);
  fireEvent.click(within(tiers).getByRole("option", { name: /High/ }));
  expect(onNewSession).toHaveBeenCalledExactlyOnceWith("reasoning_effort", "high");
  expect(onChange).not.toHaveBeenCalled();
});

it("keeps the panel a moment while the pointer crosses another row, and takes it away after", () => {
  vi.useFakeTimers();
  try {
    render(<ComposerConfigPicker disabled={false} options={options} onChange={vi.fn()} onNewSession={vi.fn()} />);
    open();
    fireEvent.mouseEnter(within(menu()).getByRole("button", { name: /Reasoning effort/ }));
    fireEvent.mouseEnter(screen.getByRole("option", { name: "Model B" }));
    expect(screen.getByRole("listbox", { name: "Reasoning effort" })).toBeTruthy();
    // Reaching the panel keeps it.
    fireEvent.mouseEnter(screen.getByRole("listbox", { name: "Reasoning effort" }).parentElement!);
    act(() => { vi.advanceTimersByTime(400); });
    expect(screen.getByRole("listbox", { name: "Reasoning effort" })).toBeTruthy();
    fireEvent.mouseEnter(screen.getByRole("option", { name: "Model B" }));
    act(() => { vi.advanceTimersByTime(400); });
    expect(screen.queryByRole("listbox", { name: "Reasoning effort" })).toBeNull();
  } finally {
    vi.useRealTimers();
  }
});

it("goes into the panel and back with the arrow keys", () => {
  render(<ComposerConfigPicker disabled={false} options={options} onChange={vi.fn()} onNewSession={vi.fn()} />);
  open();
  fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
  fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
  const row = within(menu()).getByRole("button", { name: /Reasoning effort/ });
  expect(document.activeElement).toBe(row);
  fireEvent.keyDown(row, { key: "ArrowRight" });
  expect(document.activeElement).toBe(screen.getByRole("option", { name: "Low" }));
  fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
  expect(document.activeElement).toBe(row);
});

it("switches Claude Code's Ultracode beside the tiers, at whatever tier is chosen", () => {
  const onChange = vi.fn();
  const claude: SessionConfigOption[] = [
    { ...options[0] },
    { id: "reasoning_effort", name: "Reasoning effort", currentValue: "low", changeBehavior: "live", choices: ["default", "low", "high", "xhigh", "max"].map((value) => ({ value, name: value === "default" ? "Agent default" : value })) },
    { id: "ultracode", name: "Ultracode", currentValue: "off", changeBehavior: "live", choices: onOff },
  ];
  const { rerender } = render(<ComposerConfigPicker disabled={false} options={claude} onChange={onChange} onNewSession={vi.fn()} />);
  open();
  fireEvent.mouseEnter(within(menu()).getByRole("button", { name: /Reasoning effort/ }));
  fireEvent.click(screen.getByRole("switch", { name: "Ultracode" }));
  expect(onChange).toHaveBeenCalledExactlyOnceWith("ultracode", "on");
  // A switch leaves the menu open.
  expect(screen.getByRole("listbox", { name: "Reasoning effort" })).toBeTruthy();
  rerender(<ComposerConfigPicker disabled={false} options={[claude[0], claude[1], { ...claude[2], currentValue: "on" }]} onChange={onChange} onNewSession={vi.fn()} />);
  expect(screen.getByRole("switch", { name: "Ultracode" }).getAttribute("aria-checked")).toBe("true");
  // The closed control names it beside the tier, which is not at full.
  expect(control().querySelector(".effort-ultra")?.textContent).toBe("Ultracode");
  expect(control().querySelector(".composer-config-effort")?.textContent).toBe("low · Ultracode");
  expect(screen.getByRole("option", { name: "Agent default" })).toBeTruthy();
});

it("switches Codex's Ultra as its effort, standing at the top tier it runs at", () => {
  const onChange = vi.fn();
  const codex = (value: string): SessionConfigOption[] => [{ ...options[0] },
    { id: "reasoning_effort", name: "Reasoning effort", currentValue: value, changeBehavior: "live", choices: ["low", "high", "max", "ultra"].map((each) => ({ value: each, name: each === "ultra" ? "Ultra" : each })) }];
  const { rerender } = render(<ComposerConfigPicker disabled={false} options={codex("high")} onChange={onChange} onNewSession={vi.fn()} />);
  open();
  fireEvent.mouseEnter(within(menu()).getByRole("button", { name: /Reasoning effort/ }));
  expect(within(panel("Reasoning effort")).getAllByRole("option").map((each) => each.getAttribute("aria-label") ?? each.textContent)).toEqual(["low", "high", "maxUses more"]);
  fireEvent.click(screen.getByRole("switch", { name: "Ultra" }));
  expect(onChange).toHaveBeenLastCalledWith("reasoning_effort", "ultra");
  rerender(<ComposerConfigPicker disabled={false} options={codex("ultra")} onChange={onChange} onNewSession={vi.fn()} />);
  expect(screen.getByRole("option", { name: /max/ }).getAttribute("aria-selected")).toBe("true");
  fireEvent.click(screen.getByRole("switch", { name: "Ultra" }));
  expect(onChange).toHaveBeenLastCalledWith("reasoning_effort", "max");
  // The closed control: the tier it runs at, its flame, then Ultra.
  expect(control().querySelector(".composer-config-effort")?.textContent).toBe("max · Ultra");
  expect(control().querySelector(".composer-config-effort .icon")).not.toBeNull();
});

it("keeps fast mode a switch in the menu, under a bolt when on", () => {
  const onChange = vi.fn();
  const fast: SessionConfigOption = { id: "fast_mode", name: "Fast mode", description: "1.5x speed, increased usage", currentValue: "off", changeBehavior: "live", choices: onOff };
  const { rerender } = render(<ComposerConfigPicker disabled={false} options={[...options, fast]} onChange={onChange} onNewSession={vi.fn()} />);
  open();
  expect(within(menu()).getByText("1.5x speed, increased usage")).toBeTruthy();
  fireEvent.click(within(menu()).getByRole("switch", { name: "Fast mode" }));
  expect(onChange).toHaveBeenCalledExactlyOnceWith("fast_mode", "on");
  rerender(<ComposerConfigPicker disabled={false} options={[...options, { ...fast, currentValue: "on" }]} onChange={onChange} onNewSession={vi.fn()} />);
  expect(control().querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("Fast");
});

it("offers fast mode's tiers beside the menu where the model has Ultrafast, its bolt for either", () => {
  const onChange = vi.fn();
  // As Codex's adapter sends it with both tiers (codex_session/speed.rs): no description of its own, each tier its own.
  const tiers: SessionConfigOption = { id: "fast_mode", name: "Fast mode", currentValue: "off", changeBehavior: "live", choices: [
    { value: "off", name: "Off", description: "Default speed, normal usage" },
    { value: "on", name: "Fast", description: "1.5x speed, increased usage" },
    { value: "ultrafast", name: "Ultrafast", description: "Fastest speed, highest usage" },
  ] };
  const view = (fast: SessionConfigOption) => <ComposerConfigPicker disabled={false} options={[...options, fast]} onChange={onChange} onNewSession={vi.fn()} />;
  const { rerender } = render(view(tiers));
  open();
  expect(within(menu()).queryByRole("switch", { name: "Fast mode" })).toBeNull();
  const row = within(menu()).getByRole("button", { name: /Fast mode/ });
  expect(row.textContent).toBe("Fast modeOff");
  fireEvent.mouseEnter(row);
  const choices = within(panel("Fast mode")).getAllByRole("option");
  expect(choices.map((choice) => choice.textContent)).toEqual(["OffDefault speed, normal usage", "Fast1.5x speed, increased usage", "UltrafastFastest speed, highest usage"]);
  fireEvent.click(choices[2]);
  expect(onChange).toHaveBeenCalledExactlyOnceWith("fast_mode", "ultrafast");
  rerender(view({ ...tiers, currentValue: "ultrafast" }));
  expect(control().querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("Ultrafast");
  rerender(view({ ...tiers, currentValue: "on" }));
  expect(control().querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("Fast");
  // Ultrafast alone: still a choice, Off or Ultrafast.
  cleanup();
  render(<LocaleProvider locale="zh-Hans">{view({ ...tiers, choices: [tiers.choices[0], tiers.choices[2]] })}</LocaleProvider>);
  fireEvent.click(screen.getByTitle("模型和推理强度"));
  fireEvent.click(screen.getByRole("button", { name: /快速模式/ }));
  expect(within(screen.getByRole("listbox", { name: "快速模式" })).getAllByRole("option").map((choice) => choice.firstElementChild?.firstElementChild?.textContent)).toEqual(["关", "Ultrafast"]);
});

it("offers Claude Code's advisor and auto-compact window for this conversation beside the menu", () => {
  const onChange = vi.fn();
  const claude: SessionConfigOption[] = [
    { id: "model", name: "Model", currentValue: "opus", changeBehavior: "live", choices: [{ value: "opus", name: "Opus", description: "Opus 5.5 · Best for everyday, complex tasks" }] },
    { id: "advisor", name: "Advisor", category: "model", currentValue: "opus", changeBehavior: "live", choices: [
      { value: "off", name: "Off" },
      { value: "fable", name: "Fable", description: "Fable 5.2 · Most capable for your hardest and longest tasks" },
      { value: "opus", name: "Opus", description: "Opus 5.5 · Best for everyday, complex tasks" },
    ] },
    { id: "auto_compact_window", name: "Auto-compact", category: "model", currentValue: "default", changeBehavior: "live", choices: [
      { value: "default", name: "Default", description: "Claude Code's own: its settings, or the window it tunes for the model" },
      { value: "100000", name: "100k" }, { value: "200000", name: "200k" },
    ] },
  ];
  render(<LocaleProvider locale="zh-Hans"><ComposerConfigPicker disabled={false} options={claude} onChange={onChange} onNewSession={vi.fn()} /></LocaleProvider>);
  fireEvent.click(screen.getByTitle("模型和推理强度"));
  const group = screen.getByRole("group", { name: "模型和推理强度" });
  const rows = within(group).getAllByRole("button").filter((button) => button.getAttribute("aria-haspopup")).map((button) => button.textContent);
  // The advisor named as the model list names it, the window in the reader's numbers.
  expect(rows).toEqual(["AdvisorOpus 5.5", "自动压缩默认"]);
  fireEvent.mouseEnter(within(group).getByRole("button", { name: /^Advisor/ }));
  const advisors = screen.getByRole("listbox", { name: "Advisor" });
  expect(within(advisors).getAllByRole("option").map((option) => option.textContent)).toEqual(["关", "Fable 5.2", "Opus 5.5"]);
  fireEvent.click(within(advisors).getByRole("option", { name: "Fable 5.2" }));
  expect(onChange).toHaveBeenLastCalledWith("advisor", "fable");
  fireEvent.click(screen.getByTitle("模型和推理强度"));
  fireEvent.mouseEnter(within(screen.getByRole("group", { name: "模型和推理强度" })).getByRole("button", { name: /^自动压缩/ }));
  const windows = screen.getByRole("listbox", { name: "自动压缩" });
  fireEvent.click(within(windows).getByRole("option", { name: /^20 万/ }));
  expect(onChange).toHaveBeenLastCalledWith("auto_compact_window", "200000");
});

it("offers Antigravity's Orchestrator its plan and execution models and their efforts beside the menu", () => {
  const onChange = vi.fn();
  const gemini = [
    { value: "Gemini 4 Carbon", name: "Gemini 4 Carbon", description: "Balanced reasoning" },
    { value: "Gemini 4 Hydrogen", name: "Gemini 4 Hydrogen", description: "Fast and light" },
  ];
  const tiers = [{ value: "low", name: "Low" }, { value: "high", name: "High" }];
  const orchestrator: SessionConfigOption[] = [
    { id: "model", name: "Model", currentValue: "Orchestrator", changeBehavior: "live", choices: [{ value: "Orchestrator", name: "Orchestrator", description: "Plans with one model and carries out the plan with another" }, ...gemini] },
    { id: "orchestrator_plan_model", name: "Plan model", description: "Choose the Antigravity model that plans and reviews each Orchestrator turn", category: "model", currentValue: "Gemini 4 Carbon", changeBehavior: "live", choices: gemini },
    { id: "orchestrator_plan_effort", name: "Plan reasoning effort", category: "model", currentValue: "high", changeBehavior: "live", choices: tiers },
    { id: "orchestrator_execution_model", name: "Execution model", category: "model", currentValue: "Gemini 4 Hydrogen", changeBehavior: "live", choices: gemini },
    { id: "orchestrator_execution_effort", name: "Execution reasoning effort", category: "model", currentValue: "low", changeBehavior: "live", choices: tiers },
  ];
  render(<LocaleProvider locale="zh-Hans"><ComposerConfigPicker disabled={false} options={orchestrator} onChange={onChange} onNewSession={vi.fn()} /></LocaleProvider>);
  fireEvent.click(screen.getByTitle("模型和推理强度"));
  const group = screen.getByRole("group", { name: "模型和推理强度" });
  const rows = within(group).getAllByRole("button").filter((button) => button.getAttribute("aria-haspopup")).map((button) => button.textContent);
  expect(rows).toEqual(["主模型Gemini 4 Carbon", "主模型推理强度高", "执行模型Gemini 4 Hydrogen", "执行模型推理强度低"]);
  fireEvent.mouseEnter(within(group).getByRole("button", { name: /^执行模型Gemini/ }));
  const execution = screen.getByRole("listbox", { name: "执行模型" });
  // One line each, what each is in its tooltip.
  const carbon = within(execution).getByRole("option", { name: "Gemini 4 Carbon" });
  expect(carbon.getAttribute("title")).toBe("Gemini 4 Carbon\nBalanced reasoning");
  expect(carbon.textContent).not.toContain("Balanced reasoning");
  fireEvent.click(carbon);
  expect(onChange).toHaveBeenCalledExactlyOnceWith("orchestrator_execution_model", "Gemini 4 Carbon");
});

it("greys the effort the Orchestrator's other side runs the same model at, and says so in its row", () => {
  const onChange = vi.fn();
  const tiers = [{ value: "low", name: "Low" }, { value: "medium", name: "Medium" }, { value: "high", name: "High" }];
  const row = (id: string, name: string, currentValue: string, choices: SessionConfigOption["choices"]): SessionConfigOption =>
    ({ id, name, category: "model", currentValue, changeBehavior: "live", choices });
  // As Antigravity's service lists a conversation's: a model's value is its variant.
  const orchestrator = [
    row("model", "Model", "Orchestrator", [{ value: "Orchestrator", name: "Orchestrator" }]),
    row("orchestrator_plan_model", "Plan model", "Gemini 4 Carbon (High)", [{ value: "Gemini 4 Carbon (High)", name: "Gemini 4 Carbon" }]),
    row("orchestrator_plan_effort", "Plan reasoning effort", "high", tiers),
    row("orchestrator_execution_model", "Execution model", "Gemini 4 Carbon (Low)", [{ value: "Gemini 4 Carbon (Low)", name: "Gemini 4 Carbon" }]),
    row("orchestrator_execution_effort", "Execution reasoning effort", "low", tiers),
  ];
  render(<LocaleProvider locale="zh-Hans"><ComposerConfigPicker disabled={false} options={orchestrator} onChange={onChange} onNewSession={vi.fn()} /></LocaleProvider>);
  fireEvent.click(screen.getByTitle("模型和推理强度"));
  fireEvent.mouseEnter(within(screen.getByRole("group", { name: "模型和推理强度" })).getByRole("button", { name: /^执行模型推理强度/ }));
  const efforts = within(screen.getByRole("listbox", { name: "执行模型推理强度" })).getAllByRole("option") as HTMLButtonElement[];
  expect(efforts.map((each) => [each.textContent, each.disabled])).toEqual([["低", false], ["中", false], ["高主模型在用这一档", true]]);
  fireEvent.click(efforts[2]);
  expect(onChange).not.toHaveBeenCalled();
  fireEvent.click(efforts[1]);
  expect(onChange).toHaveBeenCalledExactlyOnceWith("orchestrator_execution_effort", "medium");
});

it("offers Claude Code's output style and Grok Build's context window beside the menu", () => {
  const onChange = vi.fn();
  const own: SessionConfigOption[] = [...options,
    { id: "context_window", name: "Context window", currentValue: "256000", changeBehavior: "live", choices: [{ value: "256000", name: "256k" }, { value: "500000", name: "500k" }] },
    { id: "output_style", name: "Output style", currentValue: "default", changeBehavior: "live", choices: [{ value: "default", name: "Default" }, { value: "Concise", name: "Concise" }] },
  ];
  render(<LocaleProvider locale="en"><ComposerConfigPicker disabled={false} options={own} onChange={onChange} onNewSession={vi.fn()} /></LocaleProvider>);
  open();
  const rows = within(menu()).getAllByRole("button").filter((button) => button.getAttribute("aria-haspopup")).map((button) => button.textContent);
  expect(rows).toEqual(["Reasoning effortLow", "Context window256k", "Output styleDefault"]);
  fireEvent.mouseEnter(within(menu()).getByRole("button", { name: /Context window/ }));
  expect(screen.getByText("How much of the conversation the model keeps in view.")).toBeTruthy();
  fireEvent.click(within(panel("Context window")).getByRole("option", { name: "500k" }));
  expect(onChange).toHaveBeenLastCalledWith("context_window", "500000");
  open();
  fireEvent.click(within(menu()).getByRole("button", { name: /Output style/ }));
  fireEvent.click(within(panel("Output style")).getByRole("option", { name: "Concise" }));
  expect(onChange).toHaveBeenLastCalledWith("output_style", "Concise");
});

it("shows no context window where the model has one size", () => {
  const one: SessionConfigOption = { id: "context_window", name: "Context window", currentValue: "256000", changeBehavior: "live", choices: [{ value: "256000", name: "256k" }] };
  render(<ComposerConfigPicker disabled={false} options={[...options, one]} onChange={vi.fn()} onNewSession={vi.fn()} />);
  open();
  expect(within(menu()).queryByRole("button", { name: /Context window/ })).toBeNull();
});

it("opens on what a bare command was about", () => {
  const view = (target?: string, serial?: number) => <ComposerConfigPicker disabled={false} options={options} onChange={vi.fn()} onNewSession={vi.fn()} openRequest={serial} openTarget={target} />;
  const { rerender } = render(view());
  rerender(view("reasoning_effort", 1));
  expect(control().getAttribute("aria-expanded")).toBe("true");
  expect(document.activeElement).toBe(screen.getByRole("option", { name: "Low" }));
  rerender(view("model", 2));
  expect(screen.queryByRole("listbox", { name: "Reasoning effort" })).toBeNull();
  expect(screen.getByRole("option", { name: "Model A" })).toBeTruthy();
});

it("returns keyboard focus to the trigger on Escape and prevents changes during a turn", async () => {
  const onChange = vi.fn();
  render(<ComposerConfigPicker disabled options={options} onChange={onChange} onNewSession={vi.fn()} />);
  open();
  await userEvent.click(screen.getByRole("option", { name: "Model B" }));
  expect(onChange).not.toHaveBeenCalled();
  control().focus();
  fireEvent.keyDown(control(), { key: "Escape" });
  expect(screen.queryByRole("group", { name: "Model and reasoning effort" })).toBeNull();
  expect(document.activeElement).toBe(control());
});

it("says beside Muse's approval mode that its sandbox cannot run on this computer, and how to set it up", () => {
  const muse: SessionConfigOption[] = [{
    id: "permission_mode", name: "Approval mode", currentValue: "default", changeBehavior: "live",
    description: "Applied to the running session. Muse reports its sandbox is unavailable on this host, so shell commands cannot run in this conversation until Muse Code's own elevated sandbox setup has run once: run `muse sandbox windows setup` outside Synchord (Windows may ask for administrator approval); Synchord does not run it for you. File tools inside the workspace are unaffected, and Full access runs without the sandbox.",
    choices: [{ value: "default", name: "Default" }, { value: "yolo", name: "Full access" }],
  }];
  render(<ComposerModePicker disabled={false} onChange={vi.fn()} onNewSession={vi.fn()} options={muse} />);
  fireEvent.click(screen.getByRole("button", { expanded: false }));
  expect(screen.getByRole("note").textContent).toContain("run `muse sandbox windows setup` once outside Synchord");
});
