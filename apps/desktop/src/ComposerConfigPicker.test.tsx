import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { ComposerConfigPicker, ComposerModePicker, composerConfigOptions, composerModeOptions, composerModeSummary, nonComposerConfigOptions } from "./ComposerConfigPicker";
import type { SessionConfigOption } from "./generated/SessionConfigOption";

const options: SessionConfigOption[] = [
  { id: "model", name: "Model", currentValue: "gpt-a", choices: [{ value: "gpt-a", name: "GPT A" }], changeBehavior: "live" },
  { id: "reasoning_effort", name: "Reasoning effort", currentValue: "high", choices: [{ value: "high", name: "High" }], changeBehavior: "new_session" },
  { id: "mode", name: "Mode", currentValue: "plan", choices: [{ value: "plan", name: "Plan" }], changeBehavior: "live" },
];

describe("composer configuration", () => {
  it("separates model/reasoning, mode, and other session settings", () => {
    expect(composerConfigOptions(options).map((option) => option.id)).toEqual(["model", "reasoning_effort"]);
    expect(composerModeOptions(options).map((option) => option.id)).toEqual(["mode"]);
    expect(nonComposerConfigOptions(options)).toEqual([]);
  });

  // The model list above the effort's slider in one
  // menu was crowded, and they became two controls. On 2026-10-24 they asked
  // for one again, as Codex's and Claude's desktops have it: one closed
  // control names both, and its menu shows the models only when asked.
  it("renders the model and the effort as one closed control naming both", () => {
    const markup = renderToStaticMarkup(<ComposerConfigPicker disabled={false} onChange={() => undefined} onNewSession={() => undefined} options={options} />);
    expect(markup.match(/class="composer-config-trigger"/g)).toHaveLength(1);
    expect(markup).toContain('title="Model and reasoning effort" type="button"><span class="composer-config-model">GPT A</span><span class="composer-config-effort">High</span>');
    expect(markup.match(/aria-expanded="false"/g)).toHaveLength(1);
    expect(markup).not.toContain("Composer Model");
  });

  it("names a default model and a default effort apart, and leaves out an effort the model has none of", () => {
    const defaults = [{ ...options[0], currentValue: "", choices: [{ value: "", name: "Agent default" }, ...options[0].choices] },
      { ...options[1], currentValue: "", choices: [{ value: "", name: "Agent default" }, ...options[1].choices] }];
    const markup = renderToStaticMarkup(<ComposerConfigPicker disabled={false} onChange={() => undefined} onNewSession={() => undefined} options={defaults} />);
    expect(markup).toContain('<span class="composer-config-model">Default model</span>');
    expect(markup).toContain('<span class="composer-config-effort">Default effort</span>');
    const none = renderToStaticMarkup(<ComposerConfigPicker disabled={false} onChange={() => undefined} onNewSession={() => undefined} options={[options[0], { ...options[1], currentValue: "", choices: [] }]} />);
    expect(none.match(/class="composer-config-trigger"/g)).toHaveLength(1);
    expect(none).not.toContain("composer-config-effort");
  });

  // The top tier in the control's own colour; only
  // an Ultra's name in violet, beside the tier it runs at.
  it("keeps every tier in the control's colour, and names an Ultra in violet", () => {
    const efforts = ["low", "high", "max", "ultra"].map((value) => ({ value, name: value[0].toUpperCase() + value.slice(1) }));
    const at = (value: string) => renderToStaticMarkup(<ComposerConfigPicker disabled={false} onChange={() => undefined} onNewSession={() => undefined}
      options={[options[0], { ...options[1], currentValue: value, choices: efforts }]} />);
    // At full, the flame the top tier has had since 2026-11-15 (the warning triangle is taken).
    expect(at("max")).toMatch(/<span class="composer-config-effort">Max<svg[^>]*class="icon"/);
    expect(at("high")).toContain('<span class="composer-config-effort">High</span>');
    expect(at("ultra")).toMatch(/<span class="composer-config-effort">Max<svg.*?<\/svg> · <span class="effort-ultra">Ultra<\/span><\/span>/);
    expect(at("max")).not.toContain("effort-ultra");
  });

  // The Agent's own options a conversation can change
  // are the model menu's, so under the box every Agent has the same three.
  it("puts the Agent's own changeable options in the model menu, not among the modes", () => {
    const own: SessionConfigOption[] = [
      { id: "fast_mode", name: "Fast mode", currentValue: "off", choices: [{ value: "off", name: "Off" }, { value: "on", name: "On" }], changeBehavior: "live" },
      { id: "ultracode", name: "Ultracode", currentValue: "off", choices: [{ value: "off", name: "Off" }, { value: "on", name: "On" }], changeBehavior: "live" },
      { id: "context_window", name: "Context window", category: "context", currentValue: "256000", choices: [{ value: "256000", name: "256k" }], changeBehavior: "live" },
      { id: "output_style", name: "Output style", category: "mode", currentValue: "default", choices: [{ value: "default", name: "Default" }], changeBehavior: "live" },
      { id: "permission_mode", name: "Permission mode", category: "mode", currentValue: "default", choices: [{ value: "default", name: "Default" }], changeBehavior: "live" },
    ];
    expect(composerConfigOptions(own).map((option) => option.id)).toEqual(["fast_mode", "ultracode", "context_window", "output_style"]);
    expect(composerModeOptions(own).map((option) => option.id)).toEqual(["permission_mode"]);
    expect(nonComposerConfigOptions(own)).toEqual([]);
  });

  it("renders mode as its own composer control", () => {
    const markup = renderToStaticMarkup(<ComposerModePicker disabled={false} onChange={() => undefined} onNewSession={() => undefined} options={options} />);
    expect(markup).toContain(">Plan<");
    expect(markup).toContain('title="Mode: Plan"');
    expect(markup).toContain('aria-expanded="false"');
  });

  it("keeps multiple verified mode dimensions in the same composer entry", () => {
    const collaboration: SessionConfigOption = { id: "collaboration_mode", name: "Collaboration", currentValue: "agent", choices: [{ value: "agent", name: "Agent" }], changeBehavior: "live" };
    const markup = renderToStaticMarkup(<ComposerModePicker disabled={false} onChange={() => undefined} onNewSession={() => undefined} options={[...options, collaboration]} />);
    // The closed control shows one mode and a count rather than the join: the
    // join was always cut off at 180px, which is what made Codex on full
    // access squeeze the composer. Both are still named in the tooltip.
    //
    // "Agent" leads rather than "Plan" because `agent` is what makes the chip
    // orange, and a coloured chip that opens with the neutral mode is the
    // confusion this replaces.
    expect(markup).toContain(">Agent<");
    expect(markup).toContain('class="composer-mode-count">+1<');
    expect(markup).toContain("composer-mode-trigger warning");
    expect(markup).toContain("Mode: Plan · Collaboration: Agent");
    expect(nonComposerConfigOptions([...options, collaboration])).toEqual([]);
  });
});

describe("a mode the session cannot change", () => {
  /**
   * Reported while the launch-time picker was being built: "I want the composer
   * to show the mode too, even though it cannot be changed -- otherwise it
   * feels wrong."
   *
   * Grok's approval policy is the process's `--always-approve` flag, so the
   * composer's job is to say which policy this session is running under, not to
   * offer a change no ACP call can make. Showing it is the safety half:
   * a session whose approvals are off has to say so where the user is about to
   * send.
   */
  const grok: SessionConfigOption[] = [
    { id: "model", name: "Model", currentValue: "grok-4.6", choices: [{ value: "grok-4.6", name: "Grok 4.6" }], changeBehavior: "live" },
    {
      id: "permission_mode",
      name: "Permission mode",
      category: "mode",
      currentValue: "always-approve",
      choices: [
        { value: "default", name: "Default" },
        { value: "always-approve", name: "Always approve" },
      ],
      changeBehavior: "new_session",
    },
  ];

  it("shows the running policy on the closed composer control", () => {
    const markup = renderToStaticMarkup(<ComposerModePicker disabled={false} onChange={() => undefined} onNewSession={() => undefined} options={grok} />);
    expect(markup).toContain("Always approve");
    expect(markup).toContain("Permission mode: Always approve");
    // The trigger carries the warning, and it is the resolved tone rather than
    // the arrangement: a mode that auto-approves everything reading as neutral
    // is the defect this checks for.
    expect(markup).toContain("composer-mode-trigger danger");
    expect(markup).toContain("composer-mode-indicator");
  });

  it("stays out of the model/effort control and out of the other-settings list", () => {
    expect(composerModeOptions(grok).map((option) => option.id)).toEqual(["permission_mode"]);
    expect(nonComposerConfigOptions(grok)).toEqual([]);
  });
});

describe("the closed mode control has one line to spend", () => {
  /**
   * Reported from use, with a screenshot: Codex on full access squeezed the
   * composer. The label joined every mode dimension with " · " into a 180px
   * box, and Codex advertises two -- so it was always cut to the first mode
   * plus a stub, paying full width to show nothing, and the wrapped control
   * row pushed Send onto its own line.
   */
  const option = (id: string, name: string, value: string, choiceName: string): SessionConfigOption => ({
    id, name, category: "mode", currentValue: value,
    choices: [{ value, name: choiceName }], changeBehavior: "live",
  });

  it("says the whole thing when there is only one mode", () => {
    const one = [option("mode", "Mode", "plan", "Plan")];
    expect(composerModeSummary(one).label).toBe("Plan");
    expect(composerModeSummary(one).extra).toBe("");
    expect(composerModeSummary(one).title).toBe("Mode: Plan");
  });

  it("leads with the mode the colour is about, and counts the rest", () => {
    // Codex: `mode` is the dangerous one, `collaboration_mode` is ordinary.
    const codex = [
      option("collaboration_mode", "Collaboration", "pair", "Pair"),
      option("mode", "Mode", "agent-full-access", "Agent (full access)"),
    ];
    // The count is its own field, rendered outside the ellipsised span: inside
    // it, a narrow composer eats the count along with the tail of the label.
    expect(composerModeSummary(codex).label).toBe("Agent (full access)");
    expect(composerModeSummary(codex).extra).toBe("+1");
    // Nothing is hidden, only narrowed: the tooltip still names both.
    expect(composerModeSummary(codex).title).toBe("Collaboration: Pair · Mode: Agent (full access)");
  });

  it("prefers a warning over an ordinary mode when there is no danger", () => {
    const mixed = [
      option("collaboration_mode", "Collaboration", "pair", "Pair"),
      option("mode", "Mode", "acceptEdits", "Accept edits"),
    ];
    expect(composerModeSummary(mixed).label).toBe("Accept edits");
    expect(composerModeSummary(mixed).extra).toBe("+1");
  });

  it("falls back to the first mode when none carries a tone", () => {
    const plain = [
      option("mode", "Mode", "default", "Default"),
      option("collaboration_mode", "Collaboration", "pair", "Pair"),
    ];
    expect(composerModeSummary(plain).label).toBe("Default");
    expect(composerModeSummary(plain).extra).toBe("+1");
  });

  it("renders the shortened label rather than the join", () => {
    const codex = [
      option("collaboration_mode", "Collaboration", "pair", "Pair"),
      option("mode", "Mode", "agent-full-access", "Agent (full access)"),
    ];
    const markup = renderToStaticMarkup(<ComposerModePicker disabled={false} onChange={() => undefined} onNewSession={() => undefined} options={codex} />);
    expect(markup).toContain("Agent (full access)");
    expect(markup).toContain('class="composer-mode-count">+1<');
    expect(markup).not.toContain("Pair · Agent (full access)");
    expect(markup).toContain("composer-mode-trigger danger");
  });
});
