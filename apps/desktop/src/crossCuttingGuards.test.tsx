import { describe, expect, it } from "vitest";

// A static ?raw import: a glob over CSS does not reliably hand back the
// original text, and a guard that silently reads processed output is worse
// than no guard.
import baseCss from "./styles.css?raw";
import workbenchCss from "./workbench.css?raw";
import reviewCss from "./review.css?raw";
import { accentColors, agentDefaultColors } from "./AgentIdentity";
import appSource from "./App.tsx?raw";
import sessionRowSource from "./SessionRow.tsx?raw";
import turnStateSource from "./TurnState.tsx?raw";
import stateMarksSource from "./stateMarks.tsx?raw";
import { DEFAULT_SKIN, skinCssVariables } from "./skinPackages";

/**
 * Guards for the mechanisms every surface has to join.
 *
 * An earlier decision records what this round found: every defect shared one shape — a new
 * surface not connecting to an existing horizontal mechanism — and every
 * regression introduced while fixing them shared the mirror shape, a horizontal
 * rule written without knowing which states its surfaces have.
 *
 * A mechanism that all surfaces must join needs a check that fails when one does
 * not. Localisation has one in i18nCoverage.test.ts and scoping has one below.
 * These two cover the other mechanisms the round exposed.
 */

const sources = import.meta.glob("./*.{ts,tsx}", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

function read(name: string): string {
  const entry = Object.entries(sources).find(([path]) => path.endsWith(`/${name}`));
  if (!entry) throw new Error(`${name} is missing`);
  return entry[1];
}

describe("presentation reaches every window", () => {
  /**
   * Synchord runs more than one WebView, and each is its own document. The Chat
   * window (retired) rendered against the raw :root defaults for its
   * whole life because it runs in a separate process and never executed the
   * effect in App that resolves the theme and applies the skin — it showed the
   * built-in mint accent under every skin and ignored light/dark entirely.
   * Nothing failed; it just looked wrong, which is exactly the kind of gap a
   * test has to hold for the windows that remain.
   */
  const entries = Object.keys(sources)
    .filter((path) => path.endsWith("Main.tsx") || path.endsWith("/main.tsx"))
    .map((path) => path.slice(path.lastIndexOf("/") + 1));

  it("finds every entry point, so a new window cannot be added unnoticed", () => {
    expect(entries.sort()).toEqual(["companionMain.tsx", "main.tsx"]);
  });

  it.each([
    ["main.tsx", "App.tsx"],
    ["companionMain.tsx", "CompanionApp.tsx"],
  ])("%s applies the theme itself or through %s", (entry, applier) => {
    const combined = read(entry) + read(applier);
    expect(combined).toMatch(/dataset\.theme/);
    expect(combined).toMatch(/applySkinPalette/);
  });
});

describe("status stays legible without colour", () => {
  /**
   * FRONTEND_DESIGN_NOTES §2 measured five status systems encoding state as
   * colour alone. The product ships a High contrast skin, so legibility is
   * already a standing promise, and §4.4 adds a second reason: on a screen
   * hosting five vendor identities a hue also reads as a vendor marker.
   *
   * Each system needs a carrier that is not colour — a drawn silhouette, a
   * generated shape, a border, or text. This asserts the carrier exists; only a
   * human can say whether it reads well.
   */
  // Collapsed so multi-line rules match as written, comments removed so a
  // mention in prose cannot satisfy a check.
  const shell = baseCss.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\s+/g, " ");
  const app = appSource;
  const row = sessionRowSource;
  const marks = stateMarksSource;

  it.each([
    ["shared silhouettes", () => /<svg/.test(marks) && /state-mark/.test(marks)],
    ["session state", () => /StateMark/.test(row)],
    ["turn state", () => /StateMark/.test(turnStateSource)],
    ["connection dot", () => /\.status-dot[^{]*\{[^}]*border/.test(shell)],
    ["turn navigator", () => /\.turn-navigator-item[^,{]*::before[^{]*\{[^}]*content:/.test(shell)],
    ["git kind", () => /\.git-kind \{[^}]*border:/.test(shell)],
    // A switch that only changed colour would be a status system encoding
    // state as hue, which is the exact thing this suite exists to prevent --
    // and it would be one we introduced while replacing tick boxes. The knob's
    // travel is the carrier, so `:checked` has to move it, not just fill it.
    ["settings switch", () => /input\[type="checkbox"\]:checked::after \{ transform:/.test(shell)],
  ])("%s carries meaning in something other than hue", (_name, carried) => {
    expect(carried()).toBe(true);
  });

  it("actually reads the stylesheet", () => {
    // Vitest stubs CSS to an empty string unless test.css is on, and every
    // assertion below would pass vacuously against "". Guard the guard.
    expect(shell.length).toBeGreaterThan(2000);
  });

  it("keeps success neutral, because OpenAI owns green", () => {
    // §4.4: a green success mark reads as a vendor marker on a screen hosting
    // five vendors, so completion takes a text token instead of a hue.
    expect(shell).toMatch(/\.file-state \{[^}]*color: var\(--text-secondary\)/);
    expect(shell).toMatch(/\.count-badge \{[^}]*color: var\(--text-secondary\)/);
  });

  it("never redefines a skin-owned token, which an inline style would beat anyway", () => {
    // skinPackages applies the palette with root.style.setProperty, so a
    // stylesheet override is dead code -- and forcing it past that would
    // overrule the user's own colour choice, which §3 puts with them.
    expect(shell).not.toMatch(/^\s*--accent(-strong|-ink|-soft)?:/m);
  });
});

describe("floating layers can be dismissed", () => {
  /**
   * A panel that opens on a trigger and closes only on the same trigger is the
   * shape of the composer pickers before this: clicking away left them open and
   * Escape did nothing, so choosing a model meant pressing the trigger a second
   * time to put the panel away.
   *
   * This guard used to read `ComposerConfigPicker.tsx` and nothing else, which
   * is the same defect the modal guard had — it checked the file that happened
   * to be open when it was written. By then four components rendered popovers
   * and one of them, `AgentIdentity`, had a hand-rolled copy of the hook that
   * differed from it in three ways.
   *
   * So it reads every component now, and finds them the way a reader would:
   * `aria-haspopup` is the attribute that says a trigger opens a floating
   * layer, so anything carrying it owes that layer a dismissal.
   */
  const componentSources = Object.entries(sources).filter(
    ([name]) => name.endsWith(".tsx") && !name.includes(".test."),
  );

  const withPopupTrigger = componentSources
    .filter(([, source]) => /aria-haspopup=/.test(source))
    .map(([name]) => name.replace(/^\.\//, ""))
    .sort();

  it("finds the popovers by their trigger, so a new one cannot be added unnoticed", () => {
    // Pinned as well as derived: a component dropping `aria-haspopup` would
    // otherwise leave this suite passing over nothing.
    expect(withPopupTrigger).toEqual([
      "AgentHealthPanel.tsx",
      "AgentIdentity.tsx",
      "ComposerConfigPicker.tsx",
      "NewProjectDialog.tsx",
      "ProjectSides.tsx",
      "StartPlace.tsx",
      "ToolsExtensionsDialog.tsx",
      "WebPagePane.tsx",
      "WorkbenchMenu.tsx",
      "WorkspaceSelector.tsx",
    ]);
  });

  it.each([...withPopupTrigger])("%s dismisses through the shared mechanism", (name) => {
    const source = sources[`./${name}`] ?? "";
    expect(source, `${name} opens a floating layer with no shared dismissal`).toContain(
      "useDismissablePopover(",
    );
  });

  it("gives every composer picker the shared dismissal behaviour", () => {
    // The composer triggers describe themselves with `aria-expanded` rather
    // than `aria-haspopup`, so they are named here rather than derived above.
    const pickers = sources["./ComposerConfigPicker.tsx"] ?? "";
    expect(pickers).toContain("useDismissablePopover");
    // Both pickers, not just the one that was reported.
    expect(pickers.match(/useDismissablePopover\(/g)?.length).toBe(2);
  });
});


describe("every modal owns focus and the Escape key", () => {
  /**
   * `useModalBehavior` is the mechanism: it traps Tab inside the topmost
   * `aria-modal` surface, restores focus on close, and routes Escape to a
   * dismissal the caller chooses. A dialog that renders `aria-modal="true"`
   * without it looks identical and behaves like a page, so Tab walks into the
   * workbench behind it and Escape does nothing.
   *
   * The first version of this guard read App.tsx alone, which was the same
   * mistake it exists to catch: eight component files render their own modal
   * surfaces and none of them were checked. It reads every component now.
   *
   * It also has to find a modal that has no ref at all, not only verify the
   * refs that exist — so the tag is located first and the ref is an assertion
   * about it, rather than part of the pattern that finds it.
   */
  const componentFiles = Object.entries(sources).filter(
    ([name]) => name.endsWith(".tsx") && !name.includes(".test."),
  );

  // `[aria-modal="true"]` inside a querySelector is a string, not a dialog.
  // Counting it reports one more modal than exists and sends the next reader
  // hunting a defect that is not there.
  const MODAL_IN_TAG = /(?<!\[)aria-modal="true"/g;

  function modalTags(source: string): string[] {
    const tags: string[] = [];
    for (const match of source.matchAll(MODAL_IN_TAG)) {
      const at = match.index ?? 0;
      const open = source.lastIndexOf("<", at);
      const close = source.indexOf(">", at);
      if (open >= 0 && close > open) tags.push(source.slice(open, close));
    }
    return tags;
  }

  const modals = componentFiles.flatMap(([name, source]) =>
    modalTags(source).map((tag) => ({ name, tag, source })),
  );

  it("finds every modal surface in the application, not just App.tsx", () => {
    const owners = [...new Set(modals.map((modal) => modal.name.replace(/^\.\//, "")))].sort();
    // Pinned: a dialog cannot be deleted and quietly take its coverage along,
    // and a new file rendering one has to be added here deliberately.
    expect(owners).toEqual([
      "AgentOwnSettingsDialog.tsx",
      "AgentSettingsDialog.tsx",
      "AgentStatusDialog.tsx",
      "AntigravitySettingsDialog.tsx",
      "App.tsx",
      "AppendPromptDialog.tsx",
      "ClaudeBatchConfirm.tsx",
      "ClaudePurgeDialog.tsx",
      "ClaudeSettingsDialog.tsx",
      "ClearBrowsingDataDialog.tsx",
      "CodexTrustDialog.tsx",
      "ConfigImportDialog.tsx",
      "DirectoryProjectDialog.tsx",
      "ExperimentalFeaturesDialog.tsx",
      "FanoutDialog.tsx",
      "GitDiffReview.tsx",
      "GitPanel.tsx",
      "GitRemoteSection.tsx",
      "GrokFeedbackDialog.tsx",
      "GrokPluginDir.tsx",
      "GrokSettingsDialog.tsx",
      "HistoryDialog.tsx",
      "ImageCropDialog.tsx",
      "ImportSetupDialog.tsx",
      "MemoriesDialog.tsx",
      "MemoryFilesDialog.tsx",
      "MuseFeedbackDialog.tsx", "MuseHealthDialog.tsx",
      "NewProjectDialog.tsx",
      "PermissionRulesDialog.tsx",
      "PresetSlots.tsx",
      "PrivacyDialog.tsx",
      "ProjectDialog.tsx",
      "ProjectWorktrees.tsx",
      "PullRequests.tsx",
      "RemoveProjectDialog.tsx",
      "ReviewRequestDialog.tsx",
      "RewindDialog.tsx",
      "ScheduledTaskEditor.tsx",
      "ScheduledTasksDialog.tsx",
      "SequentialWorkflowDialog.tsx",
      "SessionMemoryDialog.tsx",
      "SessionMove.tsx",
      "SidebarOrganize.tsx",
      "ToolImages.tsx",
      "ToolLimitsDialog.tsx",
      "ToolsExtensionsDialog.tsx",
      "UsageStatsDialog.tsx",
      "UserInputDialog.tsx",
      "WorktreeDialog.tsx",
      "WorktreeManager.tsx",
    ]);
  });

  it("gives every modal surface the shared focus and Escape behaviour", () => {
    for (const { name, tag, source } of modals) {
      const ref = /\bref=\{(\w+)\}/.exec(tag);
      expect(ref, `${name} renders aria-modal with no ref, so it has no focus trap`).not.toBeNull();
      const binding = new RegExp(`const ${ref?.[1]}\\s*=\\s*useModalBehavior\\(`);
      expect(source, `${name}: ${ref?.[1]} does not come from useModalBehavior`).toMatch(binding);
    }
  });
});

describe("a collapsed panel can always be brought back", () => {
  /**
   * `.left-rail-collapsed .navigation-panel { display: none }` removes the rail
   * outright, so a collapse control that lives only inside it takes the way
   * back with it — one click and the panel is gone for the rest of the session,
   * with nothing on screen to undo it. The redesign moves that control into the
   * rail deliberately, which is exactly the arrangement that needs a control
   * outside it too.
   *
   * This reads source rather than rendering, so it proves the escape hatch is
   * written, not that it is reachable. A real check needs the layout tree out
   * of App.tsx; until then this stops the hatch being deleted silently.
   */
  const app = read("App.tsx");
  const shellCssText = baseCss.replace(/\/\*[\s\S]*?\*\//g, "");

  it("still hides the rail outright, which is why the hatch is needed", () => {
    // If this stops being true the guard below is arguing about nothing, and
    // should be re-derived rather than left passing.
    expect(shellCssText).toMatch(/left-rail-collapsed\s+\.navigation-panel\s*\{[^}]*display:\s*none/);
  });

  it("offers a way to expand the rail while it is collapsed", () => {
    // The control has to be conditional on the collapsed state — an expander
    // rendered only when the rail is open is the bug this guards.
    expect(app).toMatch(/leftRailCollapsed\s*&&[\s\S]{0,400}?setLeftRailCollapsed\(false\)/);
  });

  it("keeps that expander out of the panel it expands", () => {
    const railStart = app.indexOf('<aside className="navigation-panel">');
    const railEnd = app.indexOf('</aside>', railStart);
    expect(railStart).toBeGreaterThan(0);
    const rail = app.slice(railStart, railEnd);
    // Inside the rail the button may only collapse. Expanding from in there
    // would be unreachable by the time it mattered.
    expect(rail).not.toContain("setLeftRailCollapsed(false)");
  });
});

describe("the switch is a switch, not a square", () => {
  /**
   * `.settings-card input` carries `min-height: 34px`, lowered to 32px in the
   * unified stylesheet -- sized for text fields, and applying to every input in the
   * dialog. `min-height` beats `height`, so a switch that sets only `height`
   * renders as a near-square with a knob covering under a quarter of it. That
   * shipped once and was reported.
   *
   * The geometry is asserted rather than described: the knob has to be most of
   * the track's height, and the travel has to land it inside the far edge.
   */
  const collapsed = baseCss.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\s+/g, " ");
  const rule = /:root \.settings-dialog input\[type="checkbox"\] \{([^}]*)\}/.exec(collapsed)?.[1] ?? "";
  const knob = /:root \.settings-dialog input\[type="checkbox"\]::after \{([^}]*)\}/.exec(collapsed)?.[1] ?? "";
  const checkedKnob = /:root \.settings-dialog input\[type="checkbox"\]:checked::after \{([^}]*)\}/.exec(collapsed)?.[1] ?? "";
  const px = (block: string, prop: string) => Number(new RegExp(`(?:^|;| )${prop}: (\\d+)px`).exec(block)?.[1]);

  it("finds both rules, so a missing match cannot pass silently", () => {
    expect(rule).toContain("appearance: none");
    expect(knob).toContain("border-radius: 50%");
  });

  it("cancels the text-field min-height it would otherwise inherit", () => {
    expect(rule, "min-height from .settings-card input will win over height").toMatch(/min-height:/);
  });

  it("beats the column-flex rule that governs every other label in the dialog", () => {
    /**
     * `.settings-card label` sets `flex-direction: column` at specificity
     * (0,1,1). A bare `.check-setting` is (0,1,0) and loses wherever both
     * apply, which stacked the switch under its own label. That shipped, and
     * it was introduced by *widening* an earlier `.settings-grid
     * .check-setting` — (0,2,0), which won — so the fix for one defect
     * silently lowered the specificity that made it work.
     *
     * Matching the element as well ties the specificity and wins on order.
     * This is the fourth defect in four rounds from a rule aimed at one member
     * of a shared class, so it is asserted rather than remembered.
     */
    expect(baseCss).toMatch(/label\.check-setting \{[^}]*flex-direction: row/);
    expect(baseCss, "a bare .check-setting loses to .settings-card label")
      .not.toMatch(/(?<![\w.-])\.check-setting \{[^}]*flex-direction: row/);
  });

  it("fills the track with its knob rather than rattling inside it", () => {
    const trackHeight = px(rule, "height");
    const knobSize = px(knob, "width");
    expect(knobSize / trackHeight).toBeGreaterThanOrEqual(0.7);
  });

  it("moves the knob exactly to the far edge", () => {
    const travel = Number(/translateX\((\d+)px\)/.exec(checkedKnob)?.[1]);
    const inset = px(knob, "left");
    expect(travel).toBe(px(rule, "width") - px(knob, "width") - inset * 2);
  });
});

describe("an empty state offers the step it describes", () => {
  /**
   * The welcome view named three steps -- connect, choose a path, create a
   * session -- and offered only the last one, disabled, with the first in small
   * print pointing at a drawer in another panel. A first-run screen that
   * describes a route without providing its first turning is a dead end with
   * instructions on it.
   *
   * The check is on the mechanism rather than the wording: whatever the copy
   * becomes, the disconnected welcome view has to carry the action it is asking
   * for.
   */
  const app = read("App.tsx");
  const start = app.indexOf('<NewConversation');
  const welcome = read("NewConversation.tsx");

  it("finds the welcome view, so an empty slice cannot pass", () => {
    expect(start).toBeGreaterThan(0);
    expect(welcome).toContain("greeting(");
  });

  it("can connect from the welcome view itself", () => {
    expect(welcome, "the welcome view describes connecting but cannot do it").toContain("onClick={onConnect}");
    expect(app.slice(start, app.indexOf("<ConversationTranscript", start))).toContain("onConnect={() => void connect()}");
  });

  it("does not picture an Agent nobody has chosen yet", () => {
    // It drew `selectedAgent`, but this view only renders when there is no
    // session, and while disconnected there is no Agent list to select from.
    expect(welcome).not.toContain("AgentAvatar");
  });


});

describe("there is one shell", () => {
  /**
   * The redesign shipped as a reversible experiment: `"current"` rendered the
   * shipped layout byte-identically, so it could be abandoned cheaply. Every
   * surface it rebuilt was reported on in use and kept, and it stopped being a
   * choice.
   *
   * The two stylesheets are now one. Exact declarations live on their base
   * selectors; additive and context-sensitive rules retain the old extra
   * class-level weight with a `:root` anchor. The attribute and the code that
   * stamped it therefore have no job left.
   */
  const app = read("App.tsx");

  it("renders one arrangement, not a choice between two", () => {
    expect(app).not.toMatch(/shellVariant\s*===/);
    expect(app).not.toContain("saveShellVariant");
  });

  it("has no shell attribute or stamping module", () => {
    expect(baseCss).not.toContain("data-shell");
    expect(app).not.toContain("applyShellVariant");
    expect(Object.keys(sources).some((path) => path.endsWith("/shellVariant.ts"))).toBe(false);
  });

  it.each(["main.tsx", "companionMain.tsx"])(
    "%s loads the unified stylesheet",
    (entry) => {
      expect(read(entry)).toContain('import "./styles.css"');
      expect(read(entry)).not.toContain("redesignShell.css");
    },
  );

  it("keeps non-mergeable presentation rules at their measured specificity", () => {
    const begin = "BEGIN ROOT-SPECIFIC PRESENTATION RULES";
    const end = "END ROOT-SPECIFIC PRESENTATION RULES";
    expect(baseCss.split(begin)).toHaveLength(2);
    expect(baseCss.split(end)).toHaveLength(2);
    const markerEnd = baseCss.indexOf("*/", baseCss.indexOf(begin));
    const presentation = baseCss.slice(markerEnd + 2, baseCss.indexOf(end));
    const withoutComments = presentation.replace(/\/\*[\s\S]*?\*\//g, "");
    const selectors = [...withoutComments.matchAll(/([^{}]+)\{/g)]
      .map((match) => match[1].trim())
      .filter((selector) => selector && !selector.startsWith("@"));
    expect(selectors.length).toBeGreaterThan(100);
    expect(selectors.filter((selector) =>
      selector.split(",").some((part) => !part.trim().startsWith(":root")),
    )).toEqual([]);
  });

  it("offers no shell control in settings", () => {
    expect(read("AgentSettingsDialog.tsx")).not.toContain("onShellVariantChange");
  });
});

describe("every state a mark can draw is distinguishable", () => {
  /**
   * The reusable half of what SessionRow proved. A shared vocabulary is only
   * worth sharing if two states never render the same shape — otherwise a
   * reader who has learned it is misled rather than helped, which is worse than
   * having no vocabulary at all.
   */
  it("draws a different silhouette for each", async () => {
    const [{ MARK_STATES, StateMark }, { renderToStaticMarkup }] = await Promise.all([
      import("./stateMarks"),
      import("react-dom/server"),
    ]);
    const drawn = MARK_STATES.map((state) => {
      const html = renderToStaticMarkup(<StateMark state={state} />);
      // Compare geometry only: the class name differs by construction and
      // would make every state look distinct even if the shapes matched.
      return html.replace(/ class="[^"]*"/g, "");
    });
    expect(new Set(drawn).size).toBe(MARK_STATES.length);
  });
});

describe("a turn the Agent started is owned by the live view", () => {
  /**
   * `call_agentd` gives every method a ceiling and the timeout drops the
   * *future*, not the request `agentd` has already been handed. `turn.start`
   * waits 15 seconds while a Git mutation may hold `agentd`'s global session
   * gate for the full 45-second budget, so the response can be abandoned while
   * the turn runs to completion.
   *
   * Everything the live view needs -- `turn` for the Stop control,
   * `conversationTurns` for the row the reply renders into -- used to be set
   * from that response alone. The Agent's whole answer rendered nowhere and the
   * running turn could not be cancelled; only reopening the session recovered
   * it, from the durable events that were there the whole time.
   *
   * `adoptStartedTurn` has its own tests in `sessionHydration.test.ts`. This
   * asserts the wiring, because a helper nothing calls is not a fix.
   */
  const app = read("App.tsx");
  // Exactly the branch that handles a rendered `turn_started`, and nothing
  // else. Two wider windows were tried first and both passed while the branch
  // was gutted: one anchored on the earlier `turn_started` that only sets an
  // activity chip for any session (the wrong-window mistake), and one that
  // reached far enough to match `setTurn(undefined)` in the `turn_completed`
  // branch below it. Comments are stripped for the same reason -- the first
  // version was satisfied by the word `adoptStartedTurn` appearing in a comment
  // that explains it.
  const start = app.indexOf('if (payload.event.event.type === "turn_started" && payload.event.turnId) {');
  const handler = app
    .slice(start, app.indexOf('if (payload.event.event.type === "turn_completed") {', start))
    .replace(/^\s*\/\/.*$/gm, "");

  it("finds the rendered turn_started branch, so an empty slice cannot pass", () => {
    expect(start).toBeGreaterThan(0);
    expect(handler).toContain("payload.event.turnId");
  });

  it("takes ownership of a turn announced only by its event", () => {
    expect(handler, "the Stop control is still reachable only through the turn.start response")
      .toMatch(/setTurn\(/);
    expect(handler, "the reply still has no conversation row unless the response arrives")
      .toMatch(/adoptStartedTurn\(/);
  });
});

describe("a streamed chunk does not re-parse the whole conversation", () => {
  /**
   * `App.tsx` re-renders on every streamed chunk, and every turn renders a
   * `RichMessage`, which re-parses its whole `children` as Markdown and
   * re-scans it for workspace references. Without a memo and a stable callback
   * that is the conversation's entire text, re-parsed per chunk -- work that
   * grows with the session and is paid at the highest possible frequency.
   *
   * Both halves have to hold together, which is why they are asserted together:
   * a memo with an inline arrow prop is not a memo.
   */
  const rich = read("RichMessage.tsx");
  const app = read("App.tsx");

  it("memoises the message renderer", () => {
    expect(rich, "RichMessage re-parses on every parent render").toMatch(/memo\(RichMessageView\)/);
  });

  it("passes it a callback that survives a render", () => {
    expect(app, "an inline arrow prop defeats the memo it is passed to")
      .not.toMatch(/<RichMessage onOpenReference=\{\(/);
    expect(app).toMatch(/const onOpenReference = useCallback\(/);
  });

  it("hands the same callback down through the transcript and the timeline", () => {
    // The conversation moved out of App.tsx; the callback now crosses two more
    // components before it reaches a RichMessage, and either could wrap it.
    // Props are sorted, so App's transcript element ends its callbacks before
    // `turns`; the avatar prop's own JSX rules out a simpler pattern.
    const transcript = app.slice(app.indexOf("<ConversationTranscript"), app.indexOf("turns={renderedTurns}"));
    expect(transcript).toContain("onOpenReference={onOpenReference}");
    for (const file of ["ConversationTranscript.tsx", "TurnTimeline.tsx"]) {
      expect(read(file), `${file} wraps onOpenReference`).not.toMatch(/onOpenReference=\{\(/);
    }
  });
});

describe("decisions moved out of App.tsx stay moved", () => {
  /**
   * `App.tsx` is 2,600 lines with roughly seventy pieces of state and no test
   * file of its own, so a decision that needs a test has to live somewhere that
   * has one. An audit item established the shape and a decision scheduled the rest of it: move
   * the rule to a module with tests, leave the wiring here.
   *
   * The failure this guards against is not the move being undone -- it is a
   * copy growing back beside the import, which is how the first one got here.
   * So it asserts the call *and* the absence of a local definition.
   */
  const app = read("App.tsx");

  const moved: Array<[string, RegExp, RegExp]> = [
    // [what, it is called here, it is not redefined here]
    ["launchReasoningEfforts", /launchReasoningEfforts\(/, /function launchReasoningEfforts\(/],
    ["recoveryNotice", /recoveryNoticeFor\(opened/, /function recoveryMessage\(/],
    ["visibleSavedSessions", /savedSessionsFor\(/, /const visibleSavedSessions = useMemo\(\(\) => \{/],
    ["projectRenderedTurns", /projectRenderedTurns\(/, /events\.filter\(\(event\) => event\.turnId ===/],
    ["adoptStartedTurn", /adoptStartedTurn\(/, /function adoptStartedTurn\(/],
  ];

  for (const [name, called, redefined] of moved) {
    it(`calls ${name} rather than keeping its own copy`, () => {
      expect(app, `${name} was extracted but App.tsx no longer calls it`).toMatch(called);
      expect(app, `${name} has grown a second definition inside App.tsx`).not.toMatch(redefined);
    });
  }

  it("imports each of them from a module that has tests", () => {
    for (const source of ["agentTransports", "sessionRecovery", "multiSession", "sessionHydration"]) {
      expect(app, `App.tsx no longer imports from ${source}`).toContain(`from "./${source}"`);
      expect(
        sources[`./${source}.test.ts`],
        `${source} holds an extracted decision but has no test file`,
      ).toBeTruthy();
    }
  });
});

describe("recovery notices can be dismissed", () => {
  it("lets the recovery banner go after it has been read", () => {
    const app = read("App.tsx");
    const banner = app.slice(app.indexOf("recoveryNotice && ("), app.indexOf("{session && !openingSessionId"));
    expect(banner, "the recovery banner cannot be dismissed").toMatch(/setRecoveryNotice\(undefined\)/);
  });
});

describe("in-page drag and drop survives the window it runs in", () => {
  /**
   * Reported from use: the built-in Agent rows would not accept a drop and
   * showed the no-drop cursor, while the keyboard reorder on the same grip
   * worked. The handlers were fine -- they were driven through CDP in real
   * Chromium and reordered correctly. The retired host defaulted to handing the
   * webview's native drag-and-drop to itself, which suppressed HTML5
   * drag-and-drop *inside* the page, so `dragover` never got to prevent the
   * default and the browser never delivered `drop`.
   *
   * On Electron the page keeps its own drag-and-drop, and the failure mode
   * inverts: a file dropped *outside* a drop zone navigates the window to
   * `file://…` and replaces the workbench with the file. The pairing is
   * therefore the same shape as before -- if any component implements in-page
   * drag-and-drop, the host has to hold the window still.
   */
  const host = Object.entries(
    import.meta.glob("../electron/main.ts", { query: "?raw", import: "default", eager: true }) as Record<string, string>,
  )[0]?.[1] ?? "";
  // The companion's window, and every other surface's, is held by the host's
  // window registry (the companion takes dropped files).
  const windows = Object.entries(
    import.meta.glob("../electron/host/desktopWindows.ts", { query: "?raw", import: "default", eager: true }) as Record<string, string>,
  )[0]?.[1] ?? "";

  const draggers = Object.entries(sources)
    .filter(([name]) => name.endsWith(".tsx") && !name.includes(".test."))
    .filter(([, source]) => /onDrop=\{/.test(source))
    .map(([name]) => name.replace(/^\.\//, ""));

  it("reads the host source, so an empty match cannot pass", () => {
    expect(host).toContain("createWorkbench");
  });

  it("finds the components that implement it", () => {
    // Named rather than counted: a reader who removes one should see why the
    // guard below exists, and adding one must not silently widen the claim.
    expect(draggers.sort()).toEqual(["AgentSettingsDialog.tsx", "App.tsx", "CompanionApp.tsx", "ConversationProjectGroup.tsx", "SessionRow.tsx"]);
  });

  it("keeps a missed drop from navigating the workbench away", () => {
    const navigation = host.slice(host.indexOf('window.webContents.on("will-navigate"'));
    expect(navigation.slice(0, 200)).toContain("event.preventDefault()");
    expect(navigation.slice(0, 200)).toContain('isSurfaceUrl(url, "workbench"');
  });

  it("keeps a file missed on the companion from navigating its window away", () => {
    const registered = windows.slice(windows.indexOf("private register("));
    expect(registered.slice(0, 500)).toContain('on("will-navigate"');
    expect(registered.slice(0, 500)).toContain("if (!isSurfaceUrl(url, surface");
    expect(windows).toContain('this.register(window, "companion")');
  });
});

describe("the avatar swatch shows the colour the avatar uses", () => {
  /**
   * Reported from use: choosing the default accent previewed the theme colour,
   * but the avatar beside it stayed its own.
   *
   * `accentColors.default` is `undefined` on purpose -- it means "set no
   * `--agent-local-accent`" so the mark falls through to the per-Agent
   * `--agent-color` in the stylesheet. The swatch read that `undefined` as "no
   * colour" and substituted `var(--accent)`, which is not what any avatar
   * renders.
   *
   * The fix moves those colours into TypeScript, which creates the risk this
   * codebase keeps finding: two lists that agree by accident. So the guard
   * reads the stylesheet and holds them together.
   */
  const css = baseCss;

  it("reads the stylesheet, so an empty match cannot pass", () => {
    expect(css).toContain("--agent-local-accent");
  });

  it("agrees with every per-Agent colour the stylesheet declares", () => {
    const declared = new Map<string, string>();
    for (const match of css.matchAll(/\.agent-avatar-mark\.([a-z]+)\s*\{[^}]*--agent-color:\s*([^;}]+?)\s*;/g)) {
      declared.set(match[1], match[2].toLowerCase());
    }
    expect(declared.size).toBeGreaterThan(3);
    for (const [agent, color] of declared) {
      expect(agentDefaultColors[agent as keyof typeof agentDefaultColors], `${agent}'s swatch would preview a colour its avatar does not use`).toBe(color);
    }
  });

  it("gives every Agent a colour of its own, so none falls back to the base", () => {
    for (const agent of Object.keys(agentDefaultColors)) {
      expect(css, `${agent} has no colour rule`).toMatch(new RegExp(`\\.agent-avatar-mark\\.${agent}\\s*\\{[^}]*--agent-color:`));
    }
  });

  it("still means no local accent, rather than painting the default on", () => {
    // The other half: `default` must stay `undefined` so the mark keeps
    // inheriting. Turning it into a colour would freeze every avatar at its
    // current shade and break the skins that redefine it.
    expect(accentColors.default).toBeUndefined();
  });
});

describe("an added line is green whatever the theme's accent", () => {
  /**
   * Added lines, `+N` counts, added and untracked files, a clean tree and a
   * finished step took the accent. Cloud's accent is grey, and an added
   * line then looked like any other. They take `--success`, which no
   * skin carries, defined once per light and dark.
   */
  it("defines the colour for both modes", () => {
    expect(baseCss.match(/--success:\s*#[0-9a-f]{6}/gi)).toHaveLength(2);
  });

  it.each([".diff-line.addition", ".tool-diff-stat .added", ".tool-file-change.added", ".git-kind.added", ".inspector-empty.clean"])("%s does not take the accent", (selector) => {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const rule = baseCss.match(new RegExp(`${escaped}[^{]*\\{([^}]*)\\}`))?.[1];
    expect(rule, `${selector} has no rule`).toBeTruthy();
    expect(rule).toContain("var(--success)");
    expect(rule).not.toMatch(/var\(--accent/);
  });
});

describe("a relaxed approval mode is marked, not shouted", () => {
  /**
   * An earlier decision keeps a warning visible while Bypass or full access is active. The
   * label used to turn red with a circled "!" beside it, all day for a user
   * who works in full access by choice: the warning is the mark's
   * colour now, and the label reads like the controls beside it.
   */
  it("colours the mark by the mode's tone", () => {
    expect(baseCss).toMatch(/\.composer-mode-trigger\.danger \.composer-mode-indicator \{[^}]*color: var\(--danger\)/);
    expect(baseCss).toMatch(/\.composer-mode-trigger\.warning \.composer-mode-indicator \{[^}]*color: var\(--warning\)/);
  });

  it("leaves the label its ordinary colour", () => {
    expect(baseCss).not.toMatch(/\.composer-mode-trigger\.(danger|warning)\s*\{[^}]*color:/);
  });
});

describe("an element hidden by attribute stays hidden", () => {
  /**
   * The browser hides `[hidden]` with its own `display: none`, which any
   * `display` on the element's class beats. The Tools & extensions tabs showed every Agent's panel at once for that reason. Each
   * element toggled with `hidden={...}` names its first class; that class
   * needs its own `[hidden]` rule.
   */
  const toggled = Object.entries(sources).flatMap(([path, source]) => [...source.matchAll(/(?<![\w-])hidden=\{/g)].map((match) => {
    const tag = source.slice(source.lastIndexOf("<", match.index), match.index + 400);
    const className = tag.match(/className=(?:"|\{`)([\w-]+)/)?.[1];
    return { path, className };
  })).filter(({ path }) => !path.endsWith(".test.tsx"));
  const css = `${baseCss}\n${workbenchCss}`;

  it("finds the toggled elements, so an empty match cannot pass", () => {
    expect(toggled.length).toBeGreaterThan(3);
  });

  it("gives each toggled element's class a [hidden] rule", () => {
    for (const { path, className } of toggled) {
      expect(className, `${path} toggles hidden on an element without a class`).toBeTruthy();
      expect(css, `${path}: .${className} has no [hidden] rule`).toMatch(new RegExp(`\\.${className}\\[hidden\\]\\s*\\{[^}]*display:\\s*none`));
    }
  });
});

describe("corners and breakpoints stay on their scales", () => {
  /**
   * L6 measured 16 corner radii and 8 one-off breakpoints; they
   * are on one scale now. A new surface picks from it.
   */
  const css = [baseCss, workbenchCss, reviewCss].join("\n");

  it("rounds a corner from the scale, or as a pill, a circle or a detail", () => {
    const parts = [...css.matchAll(/border-radius:\s*([^;}]+)/g)].flatMap((match) => match[1].trim().split(/\s+/));
    expect(parts.length).toBeGreaterThan(200);
    expect(parts.filter((part) => !/^(0|inherit|50%|999px|[1-3]px|var\(--radius-(xs|sm|md|lg|xl)\))$/.test(part))).toEqual([]);
  });

  it("changes the layout at the window's and the conversation's steps", () => {
    const window = [...css.matchAll(/@media \((?:max|min)-width: (\d+)px\)/g)].map((match) => Number(match[1]));
    const column = [...css.matchAll(/@container[^({]*\((?:max|min)-width: (\d+)px\)/g)].map((match) => Number(match[1]));
    expect(window.length).toBeGreaterThan(5);
    expect(window.filter((width) => ![620, 760, 900, 1080].includes(width))).toEqual([]);
    expect(column.filter((width) => ![480, 630].includes(width))).toEqual([]);
  });
});

// Appearance's hand cursor (switching it changed nothing to
// see, for most buttons never had the hand): one variable says it, every rule reads it.
describe("every hand cursor follows the Appearance switch", () => {
  const sheets = import.meta.glob("./*.css", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

  it("reads the stylesheets, so an empty scan cannot pass", () => {
    expect(Object.keys(sheets).length).toBeGreaterThan(8);
    expect(Object.values(sheets).join("\n")).toContain("cursor: var(--cursor-control)");
  });

  it("writes the hand nowhere as itself", () => {
    const fixed = Object.entries(sheets).flatMap(([name, css]) => [...css.matchAll(/cursor:\s*pointer/g)].map(() => name));
    expect(fixed).toEqual([]);
  });

  it("gives every control the switch's cursor, the arrow when it is off", () => {
    expect(baseCss).toContain(":root { --cursor-control: pointer; }");
    expect(baseCss).toContain(':root[data-pointer-cursor="false"] { --cursor-control: default; }');
    expect(baseCss).toMatch(/button:not\(:disabled\), summary[^{]*\[role="menuitem"\][^{]*\{ cursor: var\(--cursor-control\); \}/);
  });
});

// A-021: a custom property that nothing defines invalidates the declaration
// reading it (CSS Variables, "invalid at computed-value time"), so the border,
// colour or font it names silently disappears. Nine such names had
// accumulated -- retired tokens and ones that never existed.
describe("every design token a style reads is defined", () => {
  const css = [baseCss, workbenchCss, reviewCss].join("\n");
  const defined = new Set([...css.matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)].map((match) => match[1]));
  // Set from code: the theme writer, the background and layout variables.
  const code = Object.entries(sources).filter(([name]) => !name.includes(".test.")).map(([, source]) => source).join("\n");
  for (const match of code.matchAll(/["'`](--[a-zA-Z0-9-]+)["'`]/g)) defined.add(match[1]);
  const read = [...new Set([...css.matchAll(/var\((--[a-zA-Z0-9-]+)\)/g)].map((match) => match[1]))];

  it("finds the tokens, so an empty scan cannot pass", () => {
    expect(read.length).toBeGreaterThan(40);
    expect(defined.has("--accent")).toBe(true);
  });

  it("reads none that nothing defines", () => {
    expect(read.filter((name) => !defined.has(name))).toEqual([]);
  });
});

// On 1.26.0: a blank band under the composer, the
// sidebar whole and the conversation pushed up by a quarter of its pane, with
// nothing to bring it back. Three things made it, measured in an acceptance
// run of that build. The pane hid its overflow, and a box that hides overflow
// can still be scrolled by the browser, though not by the person. The words
// kept for a screen reader beside each step's mark are positioned, and with
// no positioned parent they stood outside the transcript's own scrolling:
// 15,612px under a 716px pane. And choosing a turn asked the browser to bring
// it into view, which scrolls every box that can be. jsdom lays nothing out,
// so these hold the sources to it.
describe("the stylesheet's own colours are the default theme's", () => {
  /**
   * Until a profile is read the stylesheet's own values are what shows: the
   * window's first paint, the phone page, any window that applies no theme.
   * They are the default theme's, written out by hand in four files, and this
   * is what says which lines to change when the default or its colours do.
   */
  const lightAt = baseCss.indexOf(':root[data-theme="light"] {');
  const own = { dark: baseCss.slice(0, lightAt), light: baseCss.slice(lightAt, baseCss.indexOf("\n}", lightAt)) };
  const raw = (pattern: Record<string, string>) => Object.values(pattern)[0] ?? "";

  it.each(["dark", "light"] as const)("%s", (theme) => {
    for (const [name, value] of Object.entries(skinCssVariables(DEFAULT_SKIN.palettes[theme]))) {
      // The two tints are an rgba() there and a hex with alpha where a theme is applied.
      if (name.endsWith("-soft")) continue;
      expect(own[theme], `${theme} ${name}`).toContain(`\n  ${name}: ${value};`);
    }
  });

  it("paints the window and names each page's colour from the same ground", () => {
    const { dark, light } = DEFAULT_SKIN.palettes;
    const host = raw(import.meta.glob("../electron/main.ts", { query: "?raw", import: "default", eager: true }) as Record<string, string>);
    const page = raw(import.meta.glob("../index.html", { query: "?raw", import: "default", eager: true }) as Record<string, string>);
    const phone = raw(import.meta.glob("../phone/index.html", { query: "?raw", import: "default", eager: true }) as Record<string, string>);
    // The window starts with the colours its page last gave Windows' buttons, the
    // default skin's for the system's theme the first time (a dark
    // default flashed in the corner of a light page); `firstChromeColors` is held
    // to the default skin in electron/host/windowChrome.test.ts.
    expect(host).toContain("const chrome = firstChromeColors(preferences.get().windowChrome, nativeTheme.shouldUseDarkColors);");
    expect(host).toContain("backgroundColor: chrome.color,");
    expect(page).toContain(`<meta name="theme-color" content="${dark.background}" />`);
    expect(phone).toContain(`content="${light.background}" media="(prefers-color-scheme: light)"`);
    expect(phone).toContain(`content="${dark.background}" media="(prefers-color-scheme: dark)"`);
  });
});

describe("the composer lies on the page as a card", () => {
  /**
   * The flat grey field read as plain. A card has to
   * be the lighter ground to read as lying on the page, and which of the
   * theme's grounds that is turns over with the mode: the field's own in
   * light, the raised one in dark. `skinPackages.test.ts` holds every
   * built-in to that.
   */
  it("takes the theme's lighter ground in either mode, under a hairline and a shadow", () => {
    const light = baseCss.slice(baseCss.indexOf(':root[data-theme="light"] {'));
    expect(baseCss.slice(0, baseCss.indexOf(':root[data-theme="light"] {'))).toContain("--composer-ground: var(--bg-panel-raised);");
    expect(light.slice(0, light.indexOf("\n}"))).toContain("--composer-ground: var(--bg-input);");
    const card = workbenchCss.match(/\n\.workbench-shell:not\(\.full-view-panel\) \.composer-box \{([^}]*)\}/)?.[1] ?? "";
    expect(card).toContain("background: var(--composer-ground);");
    expect(card).toContain("box-shadow: 0 0 0 1px var(--border-strong), var(--composer-shadow);");
  });

  it("keeps the send button quiet: a mark at rest, a soft chip with words to send, and no accent", () => {
    const rule = (selector: string) => workbenchCss.match(new RegExp(`\\n${selector.replace(/[.()[\]:]/g, "\\$&")} \\{([^}]*)\\}`))?.[1] ?? "";
    const rest = rule(".workbench-shell .send-button:disabled");
    expect(rest).toContain("background: transparent;");
    expect(rest).toContain("color: var(--text-muted);");
    // Full strength: the dimming every disabled button gets would fade the mark out of reading.
    expect(rest).toContain("opacity: 1;");
    // A disc of the accent was the loudest thing on the page.
    for (const selector of [".workbench-shell .send-button", ".workbench-shell .send-button.stop-button"]) {
      expect(rule(selector), selector).toContain("background: var(--bg-active);");
      expect(rule(selector), selector).toContain("color: var(--text-primary);");
    }
    expect(workbenchCss).not.toMatch(/\.workbench-shell \.send-button[^{]*\{[^}]*var\(--accent/);
  });

  it("is still seen through where a background picture is set", () => {
    // That rule names the body as well, so it outranks the card's ground.
    expect(baseCss).toMatch(/body\[data-has-background="true"\] \.workbench-shell \.composer-box,[^{]*\{\s*background: color-mix\(in srgb, var\(--bg-panel-raised\) 80%, transparent\)/);
  });
});

describe("the pane around a conversation cannot be scrolled", () => {
  const css = [baseCss, workbenchCss, reviewCss].join("\n");
  const declarations = (selector: string) => [...css.matchAll(/(?:^|\n)([^{}\n]+)\{([^}]*)\}/g)]
    .filter((match) => match[1].split(",").some((part) => part.trim() === selector)).map((match) => match[2]).join(" ");

  it("clips the pane instead of hiding what overflows it", () => {
    expect(declarations(".center-workspace")).toMatch(/overflow: clip/);
    expect(css).not.toMatch(/\.center-workspace[^{},]*\{[^}]*overflow(-[xy])?: (hidden|auto|scroll)/);
  });

  it("keeps a screen reader's words inside a positioned parent", () => {
    const parents = new Set<string>();
    for (const [name, source] of Object.entries(sources)) {
      if (name.includes(".test.")) continue;
      for (const match of source.matchAll(/className="visually-hidden"/g)) {
        // The element it is written in: the nearest class named before it.
        const before = [...source.slice(0, match.index).matchAll(/className=(?:"|\{`)([\w-]+)/g)].at(-1);
        parents.add(before ? before[1] : `no parent in ${name}`);
      }
    }
    expect([...parents].sort()).toEqual(["plan-entry-mark", "quiet-thought-line", "theme-card", "theme-maker-tint", "tool-activity-status"]);
    for (const parent of parents) expect(declarations(`.${parent}`), parent).toMatch(/position: relative/);
  });

  it("moves the transcript alone when a turn is chosen", () => {
    const navigate = appSource.slice(appSource.indexOf("const navigateToTurn"), appSource.indexOf("const navigateToTurn") + 1200);
    expect(navigate).toContain("container.scrollTo(");
    expect(navigate).not.toMatch(/\.scrollIntoView\(/);
  });
});
