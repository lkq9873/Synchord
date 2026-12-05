import { describe, expect, it } from "vitest";

import { CHOICE_TEXT, KEPT_IN_ENGLISH, choiceText, localizedModel, localizedOptionChoice, localizedOptions, sandboxUnavailableNote } from "./choiceText";
import type { SessionConfigOption } from "./generated/SessionConfigOption";

const agentdSources = Object.values(import.meta.glob("../../../crates/agentd/src/**/*.rs", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>).join("\n");

/**
 * What agentd itself writes for every Agent's settings, as a build
 * served it: the approval modes of all five, the options' names,
 * Claude Code's effort words and both fast-mode lines.
 */
const AGENTD_WORDS = [
  "Model", "Reasoning effort", "Mode", "Permission mode", "Permissions", "Approval mode", "Fast mode", "Context window",
  "Full access", "Approve for me", "Ask for approval",
  "Unrestricted access to the internet and any file on your computer",
  "Only ask for actions detected as potentially unsafe",
  "Always ask to edit external files and use the internet",
  "Default", "Use Claude Code's normal rules and ask when native policy requires approval.",
  "Plan", "Plan and inspect without making project changes.",
  "Accept edits", "Allow native file-edit operations while retaining other permission checks.",
  "Auto", "Use Claude's safety classifier without prompts; requires an eligible account, model, and provider.",
  "Don't ask", "Do not open new permission prompts; unapproved operations remain unavailable.",
  "Bypass permissions", "Run tools without Claude's permission checks. Use only in an isolated environment.",
  "Approves every tool call and runs without Grok's sandbox",
  // Claude Code's advisor and auto-compact window (advisor.rs, autocompact.rs).
  "Advisor", "Lets Claude consult a stronger model at key moments, in this conversation. Claude Code applies an advisor at least as strong as the conversation's model.",
  "Auto-compact", "How full this conversation's context gets before Claude Code summarizes it, in tokens.", "Claude Code's own: its settings, or the window it tunes for the model",
  // Antigravity's Orchestrator on 2.34.0+ (orchestrator.rs).
  "Plans with one model and carries out the plan with another", "Plan model", "Choose the Antigravity model that plans and reviews each Orchestrator turn",
  "Plan reasoning effort", "Choose the reasoning effort for the Orchestrator's plan model", "Execution model",
  "Choose the Antigravity model that carries out each Orchestrator plan", "Execution reasoning effort", "Choose the reasoning effort for the Orchestrator's execution model",
  // Grok Build 1.0.89's modes fixed at the start (grok_approval.rs).
  "Auto-review", "Lets a classifier approve a routine tool call and asks the person before a call it will not allow, including a write to Grok's own config.",
  "Read only", "Blocks writes outside ~/.grok and temporary directories, and blocks child-process network on Linux, while reads stay allowed.",
  "Strict sandbox", "Blocks reads outside the workspace, system paths and ~/.grok, blocks writes outside the workspace, ~/.grok/sessions and temporary directories, and blocks child-process network on Linux.",
  "Minimal sandbox", "Blocks writes to the workspace and to temporary directories, blocks reads outside the workspace, ~/.grok and the paths Grok needs to start, and blocks child-process network on Linux.",
  "Chosen when the Grok session starts. Full access runs without Grok's sandbox. Always approve in sandbox uses the workspace profile. Asking is applied before the first user turn. Auto-review, read-only, strict and minimal are fixed for the process or the session and are not a live switch.",
  "Fixed when this conversation started. A classifier approves a routine tool call and the person is asked before a call it will not allow. This is not a live switch.",
  "Always approve in sandbox",
  "Automatically decide if commands run. Terminal commands automatically proceed inside the sandbox. A command that needs to leave the sandbox proceeds only if an agent judges it reversible, and otherwise requests review. Each file-tool write into Antigravity's customization folders or Git's configuration requests review. A command in the sandbox can still write a hook, and hooks and plugins run outside it.",
  "Unavailable without the terminal sandbox: the server falls back to asking before commands run (Ask before actions).",
  "Approves every tool call inside Grok's workspace sandbox: writes stay in the workspace, ~/.grok and temp; network stays allowed",
  "Ask before edits",
  "Asks before file edits, following Grok's observed ACP file-edit policy. Command execution may still run without asking.",
  "Run every tool call without asking and without Muse's sandbox, as muse --yolo does.",
  "Allow all in sandbox", "Run every tool call without asking, inside Muse's sandbox.",
  "Ask unless a rule allows", "Ask when no configured rule already allows the call.",
  "Ask on request", "Ask only when the Agent requests approval.",
  "Deny unless a rule allows", "Refuse anything no configured rule already allows.",
  "Automatically executes tools without the terminal sandbox",
  "Automatic in sandbox",
  "Automatically executes commands in the terminal sandbox; additional access still requires a decision, as does each file-tool write into Antigravity's customization folders or Git's configuration. A command in the sandbox can still write a hook, and hooks and plugins run outside it",
  "Ask before actions",
  "Native permission requests require approval; conversation grants apply only to the action approved",
  "Agent default",
  "Dynamic workflows at any effort, for this conversation only: Claude plans multi-agent workflows for substantive tasks and uses much more of your plan.",
  "Off", "On", "Fast", "Default speed, normal usage", "1.5x speed, increased usage",
  // Grok Build's live approval and its web search, Muse Code's profile.
  "Approval", "Ask", "Ask before file edits", "Auto-approve", "Approve tool calls in this conversation",
  "Ask before file edits, or approve tool calls, for this conversation. Grok's /always-approve. The sandbox stays the one this conversation started with.",
  "Web search",
  "Search and fetch the web in this conversation. Chosen when it starts. Off starts a process without those tools.",
  // Grok Build's plugin directory, kept on the conversation it started.
  "Plugin directory",
  "Plugins from this directory for this conversation. Chosen when it starts. That directory's hooks and MCP servers are trusted.",
  "Permission profile",
  "Muse's own permission profiles, applied to the running session. A profile sets Muse's filesystem, network, approval and reviewer behavior together; the approval mode above remains the mode Muse reports separately.",
  "Muse's own permission profiles, applied to the running session. This conversation currently runs under Muse's launch settings with no profile named; picking one applies it from here on.",
  // Claude Code's own agent and output style.
  "Choose the agent for a new conversation.", "Use Claude Code's configured agent.",
  "Output style", "Change how Claude Code responds, starting with the next message.",
];

describe("every Agent's settings in the reader's language", () => {
  it("finds each of agentd's own words in its sources, so a reworded one is noticed", () => {
    expect(AGENTD_WORDS.filter((text) => !agentdSources.includes(`"${text}"`))).toEqual([]);
  });

  it.each(Object.keys(CHOICE_TEXT) as (keyof typeof CHOICE_TEXT)[])("translates all of agentd's words for %s", (locale) => {
    expect(AGENTD_WORDS.filter((text) => !(text in CHOICE_TEXT[locale]))).toEqual([]);
  });

  // The top tiers are names: untranslated and capitalised everywhere.
  it("names Codex's Ultra and Claude Code's Ultracode as names in every language", () => {
    for (const locale of ["en", "zh-Hans", "ja"] as const) {
      expect(choiceText(locale, "ultra")).toBe("Ultra");
      expect(choiceText(locale, "ultracode")).toBe("Ultracode");
    }
    const effort: SessionConfigOption = { id: "reasoning_effort", name: "Reasoning effort", currentValue: "ultra", changeBehavior: "live",
      choices: [{ value: "high", name: "high" }, { value: "ultra", name: "ultra" }] };
    expect(localizedOptions("en", [effort])[0].choices.map((choice) => choice.name)).toEqual(["high", "Ultra"]);
    expect(localizedOptions("zh-Hans", [effort])[0].choices.map((choice) => [choice.value, choice.name])).toEqual([["high", "高"], ["ultra", "Ultra"]]);
  });

  it("reads Codex's fast tier as its catalog words it for each model", () => {
    expect(choiceText("zh-Hans", "2x speed, increased usage")).toBe("2 倍速度，用量更多");
    expect(choiceText("ja", "1.5x speed, increased usage")).toBe("1.5 倍の速度、使用量は増えます");
    expect(choiceText("en", "2x speed, increased usage")).toBe("2x speed, increased usage");
  });

  it("covers the same English in Chinese and Japanese", () => {
    expect(Object.keys(CHOICE_TEXT.ja).sort()).toEqual(Object.keys(CHOICE_TEXT["zh-Hans"]).sort());
  });

  it("leaves English, unknown words and Muse's contributor words as they are", () => {
    expect(choiceText("en", "Full access")).toBe("Full access");
    expect(choiceText("zh-Hans", "Full access")).toBe("完全访问");
    expect(choiceText("ja", "Full access")).toBe("フルアクセス");
    expect(choiceText("zh-Hans", "Something an Agent says tomorrow")).toBe("Something an Agent says tomorrow");
    for (const words of KEPT_IN_ENGLISH) {
      expect(choiceText("zh-Hans", words)).toBe(words);
      expect(choiceText("ja", words)).toBe(words);
      expect(Object.values(CHOICE_TEXT).some((table) => words in table)).toBe(false);
    }
  });

  it("translates names and descriptions but never a value, and never a model's name", () => {
    const options: SessionConfigOption[] = [
      { id: "permission_mode", name: "Permission mode", currentValue: "agent-full-access", changeBehavior: "live",
        choices: [{ value: "agent-full-access", name: "Full access", description: "Unrestricted access to the internet and any file on your computer" }] },
      { id: "reasoning_effort", name: "Reasoning effort", currentValue: "xhigh", changeBehavior: "live", choices: [{ value: "xhigh", name: "Extra High" }] },
      // A model that happened to be called what a mode is called keeps its name.
      { id: "model", name: "Model", currentValue: "auto", changeBehavior: "live",
        choices: [{ value: "auto", name: "Auto", description: "Fast variant. 2x the price." }] },
    ];
    const [mode, effort, model] = localizedOptions("zh-Hans", options);
    expect(mode).toMatchObject({ name: "审批模式", currentValue: "agent-full-access", choices: [{ value: "agent-full-access", name: "完全访问", description: "不受限制地访问互联网和电脑上的任何文件" }] });
    expect(effort.choices).toEqual([{ value: "xhigh", name: "超高" }]);
    expect(model.choices).toEqual([{ value: "auto", name: "Auto", description: "快速版，价格是两倍。" }]);
    expect(localizedOptions("en", options)).toBe(options);
    const disclosure = [...KEPT_IN_ENGLISH][0];
    expect(localizedModel("zh-Hans", { id: "muse-spark-1.2-contributor", name: "Muse Spark 1.2 (Contributor)", description: disclosure }).description).toBe(disclosure);
  });

  // A release check: Claude Code's own agent "Plan" read 计划.
  it("keeps Claude Code's agents and output styles as Claude Code names them, translating only agentd's Default", () => {
    const options: SessionConfigOption[] = [
      { id: "agent_variant", name: "Agent", description: "Choose the agent for a new conversation.", currentValue: "", changeBehavior: "new_session",
        choices: [
          { value: "", name: "Default", description: "Use Claude Code's configured agent." },
          { value: "Plan", name: "Plan", description: "Software architect agent for designing implementation plans." },
          { value: "Explore", name: "Explore", description: "Fast agent specialized for exploring codebases." },
        ] },
      { id: "output_style", name: "Output style", description: "Change how Claude Code responds, starting with the next message.", currentValue: "default", changeBehavior: "live",
        choices: [{ value: "default", name: "Default" }, { value: "Auto", name: "Auto" }, { value: "Explanatory", name: "Explanatory" }] },
    ];
    for (const locale of ["zh-Hans", "ja"] as const) {
      const [agent, style] = localizedOptions(locale, options);
      expect(agent.name).toBe("Agent");
      expect(agent.description).toBe(CHOICE_TEXT[locale]["Choose the agent for a new conversation."]);
      expect(agent.choices).toEqual([
        { value: "", name: CHOICE_TEXT[locale].Default, description: CHOICE_TEXT[locale]["Use Claude Code's configured agent."] },
        options[0].choices[1], options[0].choices[2],
      ]);
      expect(style.name).toBe(CHOICE_TEXT[locale]["Output style"]);
      // "Auto" is an approval mode's word elsewhere; as a style it is Claude Code's name.
      expect(style.choices).toEqual([{ value: "default", name: CHOICE_TEXT[locale].Default }, options[1].choices[1], options[1].choices[2]]);
      expect(localizedOptionChoice(locale, "agent_variant", options[0].choices[1]).name).toBe("Plan");
      expect(localizedOptionChoice(locale, "permission_mode", { value: "plan", name: "Plan" }).name).toBe(CHOICE_TEXT[locale].Plan);
    }
  });
});

/**
 * Muse's host says when it cannot enforce its sandbox, and the adapter adds
 * it to the approval mode's description; the
 * picker says it short, in the reader's words.
 */
describe("Muse's sandbox that cannot run here", () => {
  const windows = "Applied to the running session. Muse enforces the mode itself and asks Synchord when a call needs a decision. Full access also turns Muse's sandbox off, which restarts this conversation's Muse host. Muse reports its sandbox is unavailable on this host, so shell commands cannot run in this conversation until Muse Code's own elevated sandbox setup has run once: run `muse sandbox windows setup` outside Synchord (Windows may ask for administrator approval); Synchord does not run it for you. File tools inside the workspace are unaffected, and Full access runs without the sandbox.";
  it("is read from the adapter's own words and said in the reader's", () => {
    // Held to the sentence the adapter sends: reworded there, this fails rather than going quiet.
    expect(agentdSources).toContain("Muse reports its sandbox is unavailable on this host");
    expect(agentdSources).toContain("run `muse sandbox windows setup` outside Synchord");
    expect(sandboxUnavailableNote("zh-Hans", windows)).toContain("在 Synchord 外运行一次 `muse sandbox windows setup`");
    expect(sandboxUnavailableNote("en", "Muse reports its sandbox is unavailable on this host (bubblewrap is unavailable on this host), so shell commands cannot run in this conversation.")).toContain("(bubblewrap is missing)");
    expect(sandboxUnavailableNote("ja", "Applied to the running session.")).toBeUndefined();
  });
});

