import { describe, expect, it } from "vitest";

// Read through Vite rather than node:fs -- the same `?raw` mechanism
// crossCuttingGuards uses for CSS, and it keeps this file free of the Node
// type dependencies the desktop tsconfig does not carry.
import agentRegistrySource from "../../../crates/agentd/src/agent_registry.rs?raw";
// Antigravity's one route is described by its own adapter.
import antigravityServerSource from "../../../crates/agentd/src/antigravity_server/account.rs?raw";
import { LOCALES } from "./i18n";

/**
 * A ratchet, not a sweep.
 *
 * Phase 10 moved user-facing copy into the resource layer, but every round
 * since has added surfaces that skipped it — the Code/Chat switch, the session
 * actions menu's dialogs, the Chat toolbar, and the Bypass confirmation, which
 * is the most safety-critical dialog in the product and was English-only for a
 * Simplified Chinese user.
 *
 * Localising the remaining strings is ordinary work that can happen in any
 * round. What this test protects is the direction: the count may fall, never
 * rise. Lower the ceiling when you localise a batch.
 */

/** Values that must stay exact: native commands, product names, protocols,
 *  model ids, paths. An earlier decision keeps these untranslated on purpose. */
const EXACT =
  /^(ACP|native|agentd|Synchord|WSL|Windows|Git|git|MCP|PTY|RPC|JSON|CSV|UTF-8|Codex|Claude Code|Claude|Antigravity|Grok Build|Grok|Muse Code|Muse|Copilot|Tailscale|[a-z_]+\.[a-z_]+|--?[a-z-]+|\/.*|[A-Z_]{2,})$/;

function hardcodedStrings(source: string): string[] {
  const found: string[] = [];
  for (const match of source.matchAll(/>([A-Z][A-Za-z][^<>{}\n]{3,60})</g)) {
    const text = match[1].trim();
    if (/[A-Za-z]{3}/.test(text) && !EXACT.test(text)) found.push(text);
  }
  for (const match of source.matchAll(/(?:title|aria-label|placeholder|alt)=\{?"([^"]{4,70})"/g)) {
    const text = match[1].trim();
    if (!EXACT.test(text) && !text.includes("${")) found.push(text);
  }
  return found;
}

/**
 * The ratchet above globs `./*.tsx`, so a whole class of user-facing English
 * was never counted: `agentErrors.ts` alone holds 17 title/action pairs — the
 * entire text a reader gets when an Agent fails — and it scored zero because it
 * is not a component. Six logic modules speak English at the reader.
 *
 * Named rather than counted. A number says the debt did not grow; a list says
 * which file to open next, and shrinks visibly when one is done.
 */
/**
 * A safety warning must not name one vendor when the rule covers several.
 *
 * An earlier change widened `requiresDangerousConfigConfirmation` from Claude's
 * `bypassPermissions` to Codex's `agent-full-access` and Antigravity's `yolo`,
 * because switching off the approval boundary is dangerous whoever offers it.
 * The copy did not follow. A user turning on Codex full access read "Claude
 * bypass permissions is active" and "Anthropic recommends…", which names the
 * wrong product for the thing they just enabled.
 *
 * The ratchet could not have caught it: two of those strings were hardcoded
 * English longer than its 60-character window, and the rest were in the
 * resource layer, which it does not inspect. So this reads the copy itself.
 */
describe("danger copy names the boundary, not a vendor", () => {
  const source = Object.entries(
    import.meta.glob("./i18n.ts", { query: "?raw", import: "default", eager: true }) as Record<string, string>,
  )[0]?.[1] ?? "";

  const VENDORS = ["Claude", "Anthropic", "Codex", "Antigravity", "Grok", "Muse", "Copilot"];

  it("reads the resource file, so an empty match cannot pass", () => {
    expect(source).toContain("bypassBody");
  });

  it.each(["bypassKicker", "bypassTitle", "bypassEnable", "bypassActive", "bypassActiveNote", "bypassBody", "bypassStateDetail", "bypassDetail"])(
    "%s applies to every Agent whose approval boundary can be switched off",
    (key) => {
      for (const line of source.split("\n").filter((entry) => entry.includes(`${key}:`))) {
        for (const vendor of VENDORS) {
          expect(line, `${key} names ${vendor}, but the mode it warns about is not only theirs`).not.toContain(vendor);
        }
      }
    },
  );

  it("still leaves the specific mode visible somewhere", () => {
    // General copy must not become vaguer copy: the dialog names the Agent and
    // the mode value it is about to switch on.
    expect(source).toContain("bypassMode:");
  });
});


describe("transport copy stays tied to the source it translates", () => {
  /**
   * The transport descriptions the new-session dialog shows originate in
   * `crates/agentd/src/agent_registry.rs`. `agentd` is platform-neutral and
   * answers in English; localising what it says is the Desktop's job, so the
   * resource layer holds a translation keyed by Agent and transport.
   *
   * That arrangement has one failure mode, and it is silent: someone rewords
   * the Rust string, English updates because it comes from the backend, and the
   * Chinese translation goes on describing the previous behaviour. So the
   * English entries are held verbatim and checked against the Rust file. If
   * this fails, the backend copy changed and both locales need revisiting --
   * that is the point, not an obstacle.
   */
  const rust = `${agentRegistrySource}\n${antigravityServerSource}`;
  const source = Object.entries(
    import.meta.glob("./i18n.ts", { query: "?raw", import: "default", eager: true }) as Record<string, string>,
  )[0]?.[1] ?? "";

  it("reads both files, so an empty match cannot pass", () => {
    expect(rust).toContain("SessionTransport::Native");
    expect(source).toContain("transportCopy");
  });

  // Derived from the Rust rather than listed here. A written list has the same
  // silent failure the verbatim check exists to prevent, one step earlier: Muse
  // gained two transports and a hardcoded list went on passing while both
  // shipped untranslated. What the backend declares is what must be covered.
  it.each(
    [...new Set([...source.matchAll(/"((?:[a-z]+):(?:acp|native|msp|antigravity_server))":/g)].map((m) => m[1]))],
  )("%s is translated in every locale", (key) => {
    // One occurrence per locale, counted from LOCALES rather than written as a
    // number: adding Japanese made a hardcoded 2 fail, and a hardcoded 3 would
    // have let the next locale ship with these six strings missing.
    expect(source.split(`"${key}":`).length - 1, `${key} is not in every locale`).toBe(LOCALES.length);
  });

  it("still quotes the Rust descriptions word for word", () => {
    const all = [...source.matchAll(/"(?:[a-z]+):(?:acp|native|msp|antigravity_server)": "([^"]+)"/g)]
      .map((match) => match[1]);
    // Six entries per locale. Split on script rather than on position, so
    // reordering the locales cannot make this compare the wrong half. Kana are
    // matched as well as Han: Japanese shares the Han block with Chinese, and
    // a Japanese line without kana would otherwise be checked against Rust.
    const english = all.filter((text) => !/[\u3040-\u30ff\u4e00-\u9fff]/.test(text));
    // Eight now, and counted from the resource rather than written down, for
    // the same reason the locale count is.
    const perLocale = all.length / LOCALES.length;
    expect(Number.isInteger(perLocale), "a locale is missing entries").toBe(true);
    expect(english, "one locale is missing entries").toHaveLength(perLocale);
    for (const description of english) {
      expect(rust, `agentd no longer says: ${description}`).toContain(description);
    }
  });
});

describe("localisation coverage of logic modules", () => {
  const modules = import.meta.glob("./*.ts", { query: "?raw", import: "default", eager: true });
  const files = Object.entries(modules as Record<string, string>).filter(
    // Session exports are English documents and model handoff content, not UI
    // controls. Keep their explicit formatter outside the UI-copy ratchet.
    // A feature's own copy in every locale, typed against its English, is
    // resource layer as i18n.ts is; so are agentdText.ts's translations,
    // keyed by the English agentd sends and held to its sources; so are
    // serviceText.ts's, the refusals of the service and the host,
    // choiceText.ts's, every Agent's settings and its models' descriptions,
    // and claudeSettingText.ts's, what each of Claude Code's own settings does,
    // and agentSettingText.ts's, Antigravity's;
    // relocationText.ts and pullRequestText.ts are the moves' and the pull requests' own copy;
    // companionClips.ts names the video companions and says what each is, in
    // every locale, beside their clips; companionProfiles.ts says who each
    // character is, from the person's design bible, beside her art.
    ([name]) => !name.includes(".test.") && !name.endsWith("/i18n.ts") && name !== "./sessionExport.ts" && name !== "./reviewText.ts" && name !== "./collaborationText.ts" && name !== "./agentdText.ts" && name !== "./serviceText.ts" && name !== "./choiceText.ts" && name !== "./claudeSettingText.ts" && name !== "./agentSettingText.ts" && name !== "./relocationText.ts" && name !== "./pullRequestText.ts" && name !== "./companionClips.ts" && name !== "./companionProfiles.ts",
  );

  /**
   * A complete sentence addressed to a reader, not an identifier or a path.
   * Built fresh per call: a `g` regex carries `lastIndex` between `.test()`
   * calls, so a shared one would answer differently on the same input.
   */
  const sentences = (source: string) => source.match(/"[A-Z][^"]{15,}[.?]"/g) ?? [];

  const speaking = files
    .filter(([, source]) => sentences(source).length > 0)
    .map(([name]) => name.replace(/^\.\//, ""));

  it("scans the logic modules, so an empty match cannot pass this suite", () => {
    expect(files.length).toBeGreaterThan(30);
  });

  it("never adds another module that speaks English straight at the reader", () => {
    // Measured at 63f2b0b. Remove a name when its strings move into the
    // resource layer; do not add one.
    expect(speaking.sort()).toEqual([
      // agentErrors.ts removed: its seventeen title/action pairs are in the
      // resource layer, keyed by `AgentIssue`. Five modules left.
      "attachments.ts",
      "diagnostics.ts",
      "previewObservation.ts",
      "sequentialWorkflow.ts",
      "wslHost.ts",
    ]);
  });
});

describe("localisation coverage", () => {
  const modules = import.meta.glob("./*.tsx", { query: "?raw", import: "default", eager: true });
  const files = Object.entries(modules as Record<string, string>).filter(
    ([name]) => !name.includes(".test."),
  );

  it("scans every component, so a new surface cannot be skipped silently", () => {
    expect(files.length).toBeGreaterThan(20);
  });

  it("never grows the number of strings that bypass the resource layer", () => {
    const total = files.reduce((count, [, source]) => count + hardcodedStrings(source).length, 0);
    // 12, measured directly, down from a ceiling of 89 set long
    // before most of it was translated: the account dialog's Close and the
    // full-access acknowledgement moved into the resource layer, and
    // the composer menus' keys are data (`MenuKeys`). What is left is mostly
    // exact names -- fonts, keys, example values. Lower this as batches are
    // translated; do not raise it.
    expect(total).toBeLessThanOrEqual(12);
  });

  it("keeps safety-critical copy in the resource layer", () => {
    const app = files.find(([name]) => name.endsWith("/App.tsx"))?.[1] ?? "";
    expect(app.length).toBeGreaterThan(1000);
    // These carry a destructive or irreversible decision, so a reader who does
    // not read English must still be able to understand what they are agreeing
    // to. Regressing any of them is worse than an untranslated tooltip.
    for (const phrase of [
      "DANGEROUS CLAUDE MODE",
      "Bypass every permission check?",
      "Enable bypass permissions",
      "Delete this session?",
      "This permanently removes Synchord history",
      // The choice discards the Agent's own context for good. A reader who
      // cannot read English must still understand what they are agreeing to,
      // which is the same reason the Bypass dialog is on this list.
      // The acknowledgement that enables the dangerous mode: the reader must
      // read, in their language, exactly what they accept.
      "I understand this session can modify files, run commands, and access the network without asking.",
      "Continue in a new Agent conversation?",
      "Continue with a new Agent conversation",
      "AGENT CONVERSATION IS GONE",
    ]) {
      expect(app).not.toContain(`>${phrase}<`);
      expect(app).not.toContain(`"${phrase}"`);
    }
  });
});
