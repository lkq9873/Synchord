import { describe, expect, it } from "vitest";

import type { AgentDescriptor } from "./generated/AgentDescriptor";
import appSource from "./App.tsx?raw";
import transportSource from "./agentTransports.ts?raw";
import { catalogModelChoices, defaultSessionTransport, isRetiredRoute, launchModelChoices, launchReasoningEfforts, selectedSessionTransport, sessionTransportName, sessionTransportTag, transportMustBeChosen } from "./agentTransports";

const antigravity: AgentDescriptor = {
  id: "antigravity",
  name: "Antigravity",
  available: true,
  capabilities: [],
  models: [],
  reasoningEfforts: [],
  transports: [
    { id: "acp", name: "Official ACP", available: true, preferred: true, capabilities: ["approvals"], models: ["gemini"], reasoningEfforts: [], description: "approval transport" },
    { id: "native", name: "Antigravity CLI", available: true, preferred: false, capabilities: [], models: ["claude"], reasoningEfforts: [], description: "native companion" },
  ],
};

describe("Agent transport selection", () => {
  it("prefers available official ACP while preserving one Antigravity product", () => {
    expect(defaultSessionTransport(antigravity)).toBe("acp");
    expect(selectedSessionTransport(antigravity, "native")?.models).toEqual(["claude"]);
  });

  it("visibly falls back only at selection time when preferred ACP is unavailable", () => {
    const unavailable = {
      ...antigravity,
      transports: antigravity.transports?.map((transport) => transport.id === "acp" ? { ...transport, available: false } : transport),
    };
    expect(defaultSessionTransport(unavailable)).toBe("native");
    expect(selectedSessionTransport(unavailable, "acp")?.available).toBe(false);
  });
});

describe("Antigravity on its desktop server", () => {
  const server = (available: boolean): AgentDescriptor => ({
    id: "antigravity", name: "Antigravity", available, capabilities: [], models: [], reasoningEfforts: [],
    transports: [{ id: "antigravity_server", name: "Antigravity desktop server", available, preferred: true, capabilities: ["approvals"],
      models: available ? ["Gemini 3.6 Flash (Low)"] : [], reasoningEfforts: [], description: "" }],
  });

  it("is the route a new conversation takes, installed or not, so nothing falls back to the retired CLI", () => {
    expect(defaultSessionTransport(server(true))).toBe("antigravity_server");
    // Not installed yet: still its route, and the start page says what is missing.
    expect(defaultSessionTransport(server(false))).toBe("antigravity_server");
    expect(selectedSessionTransport(server(false), "antigravity_server")?.available).toBe(false);
    expect(transportMustBeChosen(server(false))).toBe(true);
    expect(launchReasoningEfforts(server(true), "Gemini 3.6 Flash (Low)", "antigravity_server")).toEqual([]);
  });

  it("leaves conversations of its two earlier routes as history, under their own names", () => {
    expect(isRetiredRoute("antigravity", "native")).toBe(true);
    expect(isRetiredRoute("antigravity", "acp")).toBe(true);
    expect(isRetiredRoute("antigravity", "antigravity_server")).toBe(false);
    expect(isRetiredRoute("codex", "native")).toBe(false);
    const copy = { officialAcp: "Official ACP", officialAcpAdapter: "Official ACP adapter" };
    expect(sessionTransportName("antigravity", "antigravity_server", copy)).toBe("Antigravity language server");
    expect(sessionTransportName("antigravity", "native", copy)).toBe("Antigravity CLI");
    expect(sessionTransportName("antigravity", "acp", copy)).toBe("Official ACP");
    expect(sessionTransportName("codex", "native", copy)).toBe("Codex app-server");
    expect(["antigravity_server", "native", "acp"].map((id) => sessionTransportTag(id as never))).toEqual(["language server", "native", "ACP"]);
  });
});

describe("launchReasoningEfforts", () => {
  const agent = (id: string, reasoningEfforts: string[], transports?: AgentDescriptor["transports"]): AgentDescriptor => ({
    id: id as AgentDescriptor["id"],
    name: id,
    available: true,
    capabilities: [],
    models: [],
    reasoningEfforts,
    transports,
  });

  it("offers nothing for an Agent that reports nothing", () => {
    expect(launchReasoningEfforts(undefined, "")).toEqual([]);
    expect(launchReasoningEfforts(agent("codex", []), "gpt-5.6-luna")).toEqual([]);
  });

  it("selects Muse MSP even when it is the only declared transport", () => {
    const models = ["muse-spark-1.3", "muse-spark-1.2"];
    // What Muse's own catalog reports per model: the 1.3 pair takes max, 1.2
    // does not, and no model takes ultra. `max` and `ultra` are two distinct
    // wire values and neither stands in for the other.
    const muse = agent("muse", ["minimal", "low", "medium", "high", "xhigh", "max"], [
      { id: "msp", name: "MSP", available: true, preferred: true, capabilities: [], models,
        reasoningEfforts: ["minimal", "low", "medium", "high", "xhigh", "max"], description: "",
        modelReasoningEfforts: [
          { model: "muse-spark-1.3", efforts: ["minimal", "low", "medium", "high", "xhigh", "max"] },
          { model: "muse-spark-1.2", efforts: ["minimal", "low", "medium", "high", "xhigh"] },
        ] },
    ]);
    expect(defaultSessionTransport(muse)).toBe("msp");
    expect(transportMustBeChosen(muse)).toBe(true);
    expect(launchReasoningEfforts(muse, "muse-spark-1.3", "msp")).toContain("max");
    expect(launchReasoningEfforts(muse, "muse-spark-1.2", "msp")).not.toContain("max");
    expect(launchReasoningEfforts(muse, "unknown-model", "msp")).toEqual([]);
    expect(launchReasoningEfforts(muse, "", "msp")).toEqual([]);
    for (const model of models) expect(launchReasoningEfforts(muse, model, "msp")).not.toContain("ultra");
  });

  it("lets a transport's own list win over the Agent's", () => {
    // A composed product's two transports do not have to agree, so the one
    // being launched decides.
    const composed = agent("codex", ["low", "medium", "high"], [
      { id: "acp", name: "ACP", available: true, preferred: true, capabilities: [], models: [], reasoningEfforts: ["minimal"], description: "" },
      { id: "native", name: "native", available: true, preferred: false, capabilities: [], models: [], reasoningEfforts: [], description: "" },
    ]);
    expect(launchReasoningEfforts(composed, "gpt", "acp")).toEqual(["minimal"]);
    // An unknown or unselected transport falls back to the Agent's own list
    // rather than to nothing.
    expect(launchReasoningEfforts(composed, "gpt")).toEqual(["low", "medium", "high"]);
  });

  /**
   * Antigravity encodes the effort in the model id's own suffix, so a model
   * offers exactly the one it names -- but `agentd` is what resolves that,
   * against the model catalog and the effort range the installed CLI reports.
   * This file used to re-derive it from the id here, which meant a model the
   * backend had described as taking none could still be offered one.
   */
  it("takes the Antigravity per-model answer from the Agent, not from the id", () => {
    const antigravityAgent = agent("antigravity", ["low", "medium", "high"], [
      { id: "native", name: "Antigravity CLI", available: true, preferred: true, capabilities: [],
        models: ["gemini-3.8-flash-low", "claude-opus-4-6-thinking", "gpt-oss-120b-medium"],
        reasoningEfforts: ["low", "medium", "high"], description: "",
        modelReasoningEfforts: [
          { model: "gemini-3.8-flash-low", efforts: ["low"] },
          { model: "claude-opus-4-6-thinking", efforts: [] },
          { model: "gpt-oss-120b-medium", efforts: [] },
        ] },
    ]);
    expect(launchReasoningEfforts(antigravityAgent, "gemini-3.8-flash-low", "native")).toEqual(["low"]);
    // A reported empty answer stands. Reading `-thinking` off the id here
    // would offer a value `--effort` does not take.
    expect(launchReasoningEfforts(antigravityAgent, "claude-opus-4-6-thinking", "native")).toEqual([]);
    expect(launchReasoningEfforts(antigravityAgent, "gpt-oss-120b-medium", "native")).toEqual([]);
    // No selected model means no per-model evidence for a separate effort.
    expect(launchReasoningEfforts(antigravityAgent, "", "native")).toEqual([]);
  });

  it("is not decided by an Agent id and a model name", () => {
    // Read from the source: the suffix rule lived here once and produced an
    // effort for a model whose Agent had reported none.
    expect(transportSource).not.toMatch(/endsWith\(`-\$\{effort\}`\)/);
  });

  /**
   * Grok Build 1.0.5 reports `xhigh` in its catalog, but `grok-4.5` does not
   * accept it -- the model-specific split is recorded.
   */
  it("withholds xhigh from grok-4.5 and from nothing else", () => {
    const grok = agent("grok", ["low", "high", "xhigh"]);
    expect(launchReasoningEfforts(grok, "grok-4.5")).toEqual(["low", "high"]);
    expect(launchReasoningEfforts(grok, "grok-4.6")).toEqual(["low", "high", "xhigh"]);
    const codex = agent("codex", ["low", "high", "xhigh"]);
    expect(launchReasoningEfforts(codex, "grok-4.5")).toEqual(["low", "high", "xhigh"]);
  });
});

describe("a model that takes no reasoning effort", () => {
  /**
   * Reported from use: creating a Claude session with `haiku` and any effort
   * but the default failed with "Agent run failed". Claude reports
   * `supportedEffortLevels` per model and `haiku` returns none, but discovery
   * unioned every model's list into one, so the dialog offered a combination
   * the Agent rejects.
   *
   * The union is still the right answer for an Agent whose models all take the
   * same scale, and for a model this Agent said nothing about. What changed is
   * that a per-model answer, where one exists, wins.
   */
  const claude = {
    id: "claude", name: "Claude Code", available: true, capabilities: [],
    models: ["default", "haiku", "opus"],
    reasoningEfforts: ["low", "medium", "high"],
    modelReasoningEfforts: [
      { model: "default", efforts: ["low", "medium", "high"] },
      { model: "haiku", efforts: [] },
      { model: "opus", efforts: ["high"] },
    ],
    transports: [],
  } as unknown as AgentDescriptor;

  it("offers nothing for the model that accepts nothing", () => {
    expect(launchReasoningEfforts(claude, "haiku")).toEqual([]);
  });

  it("offers exactly what each other model reported, not the union", () => {
    expect(launchReasoningEfforts(claude, "opus")).toEqual(["high"]);
    expect(launchReasoningEfforts(claude, "default")).toEqual(["low", "medium", "high"]);
  });

  it("falls back to the union for a model the Agent said nothing about", () => {
    // A newly released selector the catalog has not described yet must stay
    // usable rather than silently losing its efforts.
    expect(launchReasoningEfforts(claude, "some-new-model")).toEqual(["low", "medium", "high"]);
    expect(launchReasoningEfforts(claude, "")).toEqual(["low", "medium", "high"]);
  });

  it("leaves the rule-based Agents alone", () => {
    // Antigravity encodes the effort in the model name and Grok's exclusion is
    // a rule, because neither reports a per-model list. Those paths are only
    // reached when there is no reported answer.
    const grok = {
      id: "grok", name: "Grok Build", available: true, capabilities: [],
      models: ["grok-4.6", "grok-4.5"], reasoningEfforts: ["low", "high", "xhigh"],
      modelReasoningEfforts: [], transports: [],
    } as unknown as AgentDescriptor;
    expect(launchReasoningEfforts(grok, "grok-4.5")).toEqual(["low", "high"]);
    expect(launchReasoningEfforts(grok, "grok-4.6")).toEqual(["low", "high", "xhigh"]);
  });
});

describe("naming a transport on session.create", () => {
  /**
   * `agentd` refuses to pick between two transports on the user's behalf, so
   * the Desktop must name one for any Agent that has two. It used to decide
   * that from `["antigravity", "codex", "claude"]`, and when Muse gained MSP
   * the list did not know: `undefined` went to a backend that would not guess,
   * and no Muse session could be created at all.
   */
  it("follows what the Agent declares", () => {
    const oneTransport = { ...antigravity, transports: [antigravity.transports![0]] };
    expect(transportMustBeChosen(antigravity)).toBe(true);
    expect(transportMustBeChosen(oneTransport)).toBe(true);
    expect(transportMustBeChosen(undefined)).toBe(false);
    expect(transportMustBeChosen({ ...antigravity, transports: [] })).toBe(false);
  });

  it("is not decided by a list of Agent ids", () => {
    // Read from the source, because the list was correct on the day it was
    // written and wrong two Agents later. Any reappearance fails here.
    const create = appSource.slice(appSource.indexOf("const params: CreateSessionParams"));
    const line = create.slice(0, create.indexOf("};"));
    expect(line, "the transport line reads Agent ids again").toContain("transportMustBeChosen");
    expect(line).not.toMatch(/\[[^\]]*"(codex|claude|muse|antigravity)"[^\]]*\]\.includes/);
  });
});

describe("launchModelChoices", () => {
  it("keeps a saved variant in its family's single row and supports the vendor default's efforts", () => {
    const agent: AgentDescriptor = { id: "antigravity", name: "Antigravity", available: true, capabilities: ["model_selection", "reasoning_effort"],
      models: ["Gemini 3.8 Flash (High)"], reasoningEfforts: ["low", "medium", "high"],
      modelDetails: [{ id: "Gemini 3.8 Flash (High)", name: "Gemini 3.8 Flash", aliases: ["Gemini 3.8 Flash (Low)", "Gemini 3.8 Flash (Medium)"] }],
      modelReasoningEfforts: [{ model: "", efforts: ["low", "medium", "high"] }, { model: "Gemini 3.8 Flash (Low)", efforts: ["low", "medium", "high"] }] };
    const choices = launchModelChoices(agent, undefined, "Gemini 3.8 Flash (Low)");
    expect(choices).toHaveLength(1);
    expect(choices[0].value).toBe("Gemini 3.8 Flash (Low)");
    expect(choices[0].name).toBe("Gemini 3.8 Flash");
    expect(catalogModelChoices(agent, "Gemini 3.8 Flash (Low)")).toEqual(choices);
    expect(launchReasoningEfforts(agent, "")).toEqual(["low", "medium", "high"]);
  });

  const claude: AgentDescriptor = {
    id: "claude",
    name: "Claude Code",
    available: true,
    capabilities: ["model_selection"],
    models: ["opus[1m]", "haiku", "future-model"],
    reasoningEfforts: [],
    modelDetails: [
      { id: "opus[1m]", name: "Opus (1M context)", description: "Opus 5.5 with 1M context · Best for everyday, complex tasks" },
      { id: "haiku", name: "Haiku" },
    ],
  };

  it("names an alias by the version the Agent itself reports", () => {
    expect(launchModelChoices(claude, undefined)).toEqual([
      { value: "opus[1m]", name: "Opus (1M context)", description: "Opus 5.5 with 1M context · Best for everyday, complex tasks" },
      { value: "haiku", name: "Haiku" },
      { value: "future-model", name: "future-model" },
    ]);
  });

  it("labels a transport's catalog only from that transport", () => {
    const transport = { id: "native" as const, name: "CLI", available: true, preferred: true, capabilities: [], models: ["opus[1m]"], reasoningEfforts: [], description: "native" };
    expect(launchModelChoices(claude, transport)).toEqual([{ value: "opus[1m]", name: "opus[1m]" }]);
  });
});
