// @vitest-environment jsdom
import { beforeAll, describe, expect, it } from "vitest";

import styles from "./styles.css?raw";

/**
 * The conversation column is measured, not inferred.
 *
 * Until this round the transcript and the composer were sized by which rails
 * happened to be open. That is not a width, it is a guess about a width, and
 * real Chromium showed the guess failing in both directions: with both rails
 * open at a 1600px window the transcript had 876px of column and was capped at
 * 78ch, while with both rails collapsed at an 860px window it had 834px and
 * was allowed 1040px. The narrower column was given the wider line.
 *
 * Source text cannot hold that result -- a rule can be written correctly and
 * still lose, and a container query has no meaning without a container. So
 * this resolves the real stylesheet against a real DOM: jsdom matches the
 * selectors, the at-rule conditions are evaluated against a supplied width,
 * and the assertions are about which rules end up matching. Rule-set equality
 * is the load-bearing check because it does not depend on getting specificity
 * ordering right -- if two states match the same rules, they cannot disagree.
 *
 * `jsdom` has no layout engine and no container-query evaluation of its own,
 * which is exactly why the condition evaluator here is explicit. The computed
 * geometry this arrangement produces was measured separately in Chromium.
 */

interface Context {
  /** Width available to each named query container, in CSS pixels. */
  containers: Record<string, number>;
  viewport: number;
}

interface Match {
  selector: string;
  value: string;
  specificity: [number, number, number];
  order: number;
  condition: string;
}

let sheet: CSSStyleSheet;

beforeAll(() => {
  const style = document.createElement("style");
  style.textContent = styles;
  document.head.append(style);
  const parsed = style.sheet;
  if (!parsed) throw new Error("styles.css did not parse into a stylesheet");
  sheet = parsed;
});

/** `(min-width: 900px)` / `(max-width: 450px)`, which is all this sheet uses. */
function widthConditionHolds(query: string, width: number): boolean {
  const clauses = [...query.matchAll(/\((min|max)-width:\s*([\d.]+)px\)/g)];
  if (clauses.length === 0) return false;
  return clauses.every(([, kind, raw]) =>
    kind === "min" ? width >= Number(raw) : width <= Number(raw));
}

function specificity(selector: string): [number, number, number] {
  // `:not()` and `:is()` contribute their most specific argument; `:where()`
  // contributes nothing. Everything else in this sheet is plain.
  let rest = selector;
  let a = 0, b = 0, c = 0;
  const functional = /:(not|is|where)\(([^()]*)\)/;
  let found = functional.exec(rest);
  while (found) {
    const [whole, name, args] = found;
    if (name !== "where") {
      const inner = args.split(",").map((part) => specificity(part.trim()));
      const worst = inner.reduce((best, one) =>
        one[0] !== best[0] ? (one[0] > best[0] ? one : best)
        : one[1] !== best[1] ? (one[1] > best[1] ? one : best)
        : one[2] > best[2] ? one : best, [0, 0, 0] as [number, number, number]);
      a += worst[0]; b += worst[1]; c += worst[2];
    }
    rest = rest.replace(whole, " ");
    found = functional.exec(rest);
  }
  a += (rest.match(/#[\w-]+/g) ?? []).length;
  b += (rest.match(/\.[\w-]+/g) ?? []).length
    + (rest.match(/\[[^\]]*\]/g) ?? []).length
    + (rest.match(/(?<!:):[\w-]+(?:\([^()]*\))?/g) ?? []).length;
  c += (rest.match(/::[\w-]+/g) ?? []).length
    + (rest.replace(/::?[\w-]+(?:\([^()]*\))?/g, " ").match(/(?<![\w.#[-])[a-zA-Z][\w-]*/g) ?? []).length;
  return [a, b, c];
}

/** Every declaration of `property` whose rule matches `element` in `context`. */
function matches(element: Element, property: string, context: Context): Match[] {
  const found: Match[] = [];
  let order = 0;
  const walk = (rules: CSSRuleList, condition: string, active: boolean) => {
    for (const rule of rules) {
      if (rule instanceof CSSStyleRule) {
        order += 1;
        if (!active) continue;
        const value = rule.style.getPropertyValue(property);
        if (!value) continue;
        for (const selector of rule.selectorText.split(",").map((one) => one.trim())) {
          if (!element.matches(selector)) continue;
          found.push({ selector, value, specificity: specificity(selector), order, condition });
        }
      } else if (rule instanceof CSSMediaRule) {
        walk(rule.cssRules, `@media ${rule.conditionText}`,
          active && widthConditionHolds(rule.conditionText, context.viewport));
      } else if (rule.constructor.name === "CSSContainerRule") {
        // `CSSContainerRule` is not in this TypeScript lib yet, so the shape
        // is named here rather than assumed: jsdom does expose both halves of
        // the condition, and the resolver needs them apart.
        const container = rule as CSSGroupingRule & { containerName: string; containerQuery: string };
        const width = context.containers[container.containerName];
        walk(container.cssRules, `@container ${container.containerName} ${container.containerQuery}`,
          active && width !== undefined && widthConditionHolds(container.containerQuery, width));
      } else {
        // Any other grouping rule -- `@supports`, `@layer` -- is transparent
        // to this resolver rather than silently dropping its contents.
        const grouping = rule as CSSGroupingRule;
        if (grouping.cssRules) walk(grouping.cssRules, condition, active);
      }
    }
  };
  walk(sheet.cssRules, "", true);
  return found;
}

function winner(element: Element, property: string, context: Context): string | undefined {
  const ranked = [...matches(element, property, context)].sort((one, two) =>
    one.specificity[0] - two.specificity[0]
    || one.specificity[1] - two.specificity[1]
    || one.specificity[2] - two.specificity[2]
    || one.order - two.order);
  return ranked.at(-1)?.value;
}

/**
 * The shell, shaped like the one App.tsx renders. Only the nesting matters --
 * these selectors are all class-based, and a wrong parent is exactly the kind
 * of mistake this has to be able to catch.
 */
function shell(state: { left?: boolean; right?: boolean; focus?: boolean } = {}) {
  document.body.innerHTML = `
    <main class="workbench-shell ${state.left ? "left-rail-collapsed" : ""} ${state.right ? "right-rail-collapsed" : ""} ${state.focus ? "full-view full-view-panel" : ""}">
      <aside class="navigation-panel"></aside>
      <div class="rail-separator left"></div>
      <section class="workspace-panel">
        <header class="workbench-header"></header>
        <div class="workbench-stage">
          <div class="center-workspace terminal-collapsed">
            <section class="conversation-panel">
              <div class="conversation-scroll"><div class="turn-group"></div></div>
              <div class="turn-navigator"></div>
              <button class="conversation-jump"></button>
              <div class="composer-wrap"><div class="composer-stack">
                <div class="command-menu"><div class="command-menu-list">
                  <div class="command-menu-row"><span class="command-menu-name"></span></div>
                </div></div>
                <div class="composer">
                  <div class="composer-box"><div class="composer-entry">
                    <textarea></textarea>
                    <div class="composer-actions">
                      <button class="button secondary compact composer-overflow-action"><span>Steer</span></button>
                      <button class="button secondary compact composer-overflow-action"><span>Queue</span></button>
                      <button class="send-button"></button>
                    </div>
                  </div></div>
                  <div class="composer-footer">
                    <div class="composer-leading-actions">
                      <div class="composer-configuration-mode"><div class="composer-mode-picker"><button class="composer-mode-trigger"></button></div></div>
                      <div class="composer-context"></div>
                    </div>
                    <div class="composer-trailing-actions"><div class="composer-config-picker"><button class="composer-config-trigger"></button></div></div>
                  </div>
                </div>
              </div>
              <p class="composer-note composer-alert composer-alert-danger"><span>note</span><button class="button secondary compact composer-alert-ack"></button></p>
              <p class="composer-note composer-alert composer-alert-attn"><span>shared</span><button class="button secondary compact composer-alert-ack"></button></p>
              <p class="composer-note composer-alert composer-alert-attn acknowledged"><span>shared</span></p>
              <p class="composer-note composer-alert composer-alert-info recovery-banner"><span>recovered</span><button class="button secondary compact composer-alert-ack"></button></p>
              </div>
            </section>
          </div>
          <div class="rail-separator right"></div>
          <aside class="inspector-panel"></aside>
        </div>
      </section>
    </main>`;
  const pick = (selector: string) => {
    const element = document.querySelector(selector);
    if (!element) throw new Error(`the fixture has no ${selector}`);
    return element;
  };
  return {
    turnGroup: pick(".turn-group"),
    composerStack: pick(".composer-stack"),
    composerContext: pick(".composer-context"),
    modeTrigger: pick(".composer-mode-trigger"),
    slashRow: pick(".command-menu-row"),
    navigationPanel: pick(".navigation-panel"),
    inspectorPanel: pick(".inspector-panel"),
    conversationScroll: pick(".conversation-scroll"),
    overflowLabel: pick(".composer-overflow-action span"),
    composerFooter: pick(".composer-footer"),
    composerActions: pick(".composer-actions"),
    bypassAck: pick(".composer-alert-ack"),
    bypassAlert: pick(".composer-alert-danger"),
    sharedAlert: pick(".composer-alert-attn:not(.acknowledged)"),
    sharedNote: pick(".composer-alert.acknowledged"),
    sharedAlertAck: pick(".composer-alert-attn .composer-alert-ack"),
    recoveryBanner: pick(".recovery-banner"),
  };
}

const roomy: Context = { containers: { "workbench-conversation": 900, "workbench-transcript": 820 }, viewport: 1600 };
const tight: Context = { containers: { "workbench-conversation": 380, "workbench-transcript": 320 }, viewport: 1600 };

describe("the conversation column is measured, not inferred", () => {
  it("resolves real rules, so an empty match cannot pass this suite", () => {
    const { turnGroup, composerStack, composerContext } = shell();
    expect(matches(turnGroup, "max-width", roomy).length).toBeGreaterThan(0);
    expect(matches(composerStack, "max-width", roomy).length).toBeGreaterThan(0);
    expect(matches(composerContext, "display", tight).length).toBeGreaterThan(0);
  });

  const states = [
    ["both rails open", {}],
    ["left rail collapsed", { left: true }],
    ["right rail collapsed", { right: true }],
    ["both rails collapsed", { left: true, right: true }],
    ["full view", { focus: true }],
  ] as const;

  it("gives one answer per width, whatever combination of panels produced it", () => {
    // The property the round exists for. Every state is handed the same
    // container widths, so any difference in the answer is the layout reading
    // panel state instead of panel width -- which is what it used to do:
    // before this change these five states produced 594.636px, 900px, 900px,
    // 1040px and 594.636px for the same column.
    for (const [property, key] of [["max-width", "turnGroup"], ["max-width", "composerStack"], ["display", "composerContext"]] as const) {
      const answers = states.map(([name, state]) => {
        const element = shell(state)[key];
        return [name, JSON.stringify(matches(element, property, roomy).map((one) => one.selector).sort()), winner(element, property, roomy)] as const;
      });
      const distinct = new Set(answers.map(([, rules, value]) => `${rules}::${value}`));
      expect([...distinct], `${key} ${property} still depends on panel state: ${JSON.stringify(answers)}`).toHaveLength(1);
    }
  });

  it("answers differently when the column itself gets narrower", () => {
    // The mirror of the check above, and the one that fails if the queries are
    // turned back into viewport breakpoints: the viewport is held at 1600 in
    // both contexts, so only the container width can move this.
    const { composerContext, modeTrigger, slashRow } = shell();
    expect(winner(composerContext, "display", roomy)).not.toBe(winner(composerContext, "display", tight));
    expect(winner(composerContext, "display", tight)).toBe("none");
    expect(winner(modeTrigger, "max-width", roomy)).not.toBe(winner(modeTrigger, "max-width", tight));
    expect(winner(slashRow, "grid-template-columns", roomy)).not.toBe(winner(slashRow, "grid-template-columns", tight));
  });

  it("sizes the transcript and the composer from a container, not a constant", () => {
    // A fixed px or ch answer here would satisfy the two checks above and
    // still ignore the column, because neither of them can see a value change
    // that has no rule change behind it.
    const { turnGroup, composerStack } = shell();
    for (const element of [turnGroup, composerStack]) {
      const value = winner(element, "max-width", roomy) ?? "";
      expect(value).toContain("--conversation-measure");
    }
    const measure = /--conversation-measure:([^;}]+)/.exec(styles)?.[1] ?? "";
    expect(measure).toContain("cqi");
  });

  it("keeps every query pointed at a container something actually declares", () => {
    const declared = new Set<string>();
    for (const [, name] of styles.matchAll(/container(?:-name)?:\s*([\w-]+)/g)) declared.add(name);
    const queried = [...styles.matchAll(/@container\s+([\w-]+)/g)].map(([, name]) => name);
    expect(queried.length).toBeGreaterThan(0);
    for (const name of queried) {
      expect(declared, `@container ${name} names a container no rule establishes`).toContain(name);
    }
  });
});

describe("collapsing and the full view still mean what they meant", () => {
  /**
   * The round replaced the rules that used panel state to guess a width. The
   * rules that use panel state to express a decision the user made are a
   * different thing and have to survive intact, so they are asserted through
   * the same resolver rather than trusted.
   */
  it("still removes the rail, the dock and the transcript they hide", () => {
    expect(winner(shell({ left: true }).navigationPanel, "display", roomy)).toBe("none");
    expect(winner(shell({ right: true }).inspectorPanel, "display", roomy)).toBe("none");
    expect(winner(shell({ focus: true }).conversationScroll, "display", roomy)).toBe("none");
  });

  it("leaves them alone when the panel is not collapsed", () => {
    const open = shell();
    expect(winner(open.navigationPanel, "display", roomy)).not.toBe("none");
    expect(winner(open.inspectorPanel, "display", roomy)).not.toBe("none");
    expect(winner(open.conversationScroll, "display", roomy)).not.toBe("none");
  });

  it("no longer lets any panel state decide a width", () => {
    // The direct statement of what this round did. A new
    // `.workbench-shell.<state> … { max-width }` rule is the exact shape of
    // the debt that was removed, and it would slip past the checks above
    // whenever it happened to apply to every state being compared.
    const offenders: string[] = [];
    for (const rule of sheet.cssRules) {
      if (!(rule instanceof CSSStyleRule)) continue;
      if (!rule.style.getPropertyValue("max-width")) continue;
      for (const selector of rule.selectorText.split(",").map((one) => one.trim())) {
        if (/\.workbench-shell\.[\w-]+/.test(selector)) offenders.push(selector);
      }
    }
    expect(offenders).toEqual([]);
  });
});


describe("the daily composer keeps its footer usable", () => {
  const at = (width: number): Context => ({ containers: { "workbench-conversation": width, "workbench-transcript": width - 70 }, viewport: 1600 });

  it("resolves real rules rather than empty selector matches", () => {
    const view = shell();
    expect(matches(view.composerContext, "display", at(400)).length).toBeGreaterThan(0);
    expect(matches(view.composerFooter, "flex-wrap", at(400)).length).toBeGreaterThan(0);
  });

  it("keeps the shortcut hint and running action labels in a roomy column", () => {
    const view = shell();
    expect(winner(view.composerContext, "display", at(900))).not.toBe("none");
    expect(winner(view.overflowLabel, "display", at(900))).not.toBe("none");
    expect(winner(view.composerFooter, "flex-wrap", at(900))).toBe("nowrap");
  });

  it("hides auxiliary labels in a narrow column, retaining the action controls", () => {
    const view = shell();
    expect(winner(view.composerContext, "display", at(460))).toBe("none");
    expect(winner(view.overflowLabel, "display", at(460))).toBe("none");
    expect(winner(view.composerActions, "display", at(460))).not.toBe("none");
    expect(winner(view.composerFooter, "flex-wrap", at(460))).toBe("nowrap");
  });

  it("uses available conversation width even in a wide host window", () => {
    const view = shell();
    expect(winner(view.composerContext, "display", at(700))).not.toBe("none");
    expect(winner(view.composerContext, "display", at(500))).toBe("none");
  });
});


describe("a control inside a warning belongs to the warning", () => {
  /**
   * The sixth defect in six rounds from a rule aimed at one member of a shared
   * class, and it was caught by looking at a render rather than by reading the
   * rule. The Bypass notice can be dismissed; written beside the notice, the
   * rule is (0,1,0) and `.button.secondary` is (0,2,0), so the dismissal inside
   * a red warning took the neutral button's colour and border and rendered as
   * an ordinary raised box. The fix is a `:root` anchor and a late position.
   *
   * An earlier change merged the two composer alerts onto one class, so one rule now serves
   * both acknowledgements and this guard covers both. It asserts the outcome
   * rather than the arrangement, so a future move that loses the weight fails
   * here whatever the selector looks like -- which is what happened when the
   * classes were renamed, and is why the rename had to keep the assertion
   * rather than the class name.
   */
  const roomyContext: Context = { containers: { "workbench-conversation": 900, "workbench-transcript": 820 }, viewport: 1600 };

  it("resolves both the shared rule and the specific one", () => {
    const { bypassAck } = shell();
    const selectors = matches(bypassAck, "color", roomyContext).map((one) => one.selector);
    expect(selectors.some((one) => one.includes("secondary"))).toBe(true);
    expect(selectors.some((one) => one.includes("composer-alert-ack"))).toBe(true);
  });

  it("lets the dismissal take the notice's colour, not the button's", () => {
    const { bypassAck } = shell();
    expect(winner(bypassAck, "color", roomyContext)).toBe("inherit");
    // The CSSOM lower-cases keywords, so compare that way rather than pinning
    // the casing the stylesheet happens to use.
    expect(winner(bypassAck, "border-color", roomyContext)?.toLowerCase()).toBe("currentcolor");
  });

  it("keeps the acknowledged shared-workspace note out of the way", () => {
    // It was the full two-sentence statement in a bordered panel; acknowledged
    // it is a muted centred line. Reported as still being in the way.
    const { sharedNote } = shell();
    expect(winner(sharedNote, "text-align", roomyContext)).toBe("center");
    // The small step of the type scale, the least any read text takes.
    expect(winner(sharedNote, "font-size", roomyContext)).toBe("var(--fs-small)");
    expect(winner(sharedNote, "color", roomyContext)).toBe("var(--text-muted)");
  });

  it("keeps the recovery banner's surface against the shared alert rule", () => {
    // The eighth instance of this file's most reliable defect: `.recovery-banner`
    // and `.composer-alert` are both (0,1,0), so declared in its old place the
    // banner lost its border and background to the shared rule further down --
    // and the comment claiming it kept a surface was wrong until a render
    // showed it. It sits at the top of a scrolling transcript, where floating
    // text reads as part of the first turn, so the surface is the point.
    const { recoveryBanner } = shell();
    expect(winner(recoveryBanner, "background", roomyContext)).toBe("var(--accent-soft)");
    expect(winner(recoveryBanner, "border", roomyContext)).toContain("var(--border-subtle)");
  });

  it("gives both alerts the same shape and only a different hue", () => {
    // The report was that they read as different components: one a centred
    // line, the other a bordered left-ranged panel that "suddenly appears".
    const { bypassAlert, sharedAlert } = shell();
    for (const property of ["display", "justify-content", "text-align", "border", "background"]) {
      expect(
        winner(bypassAlert, property, roomyContext),
        `${property} differs between the two alerts`,
      ).toBe(winner(sharedAlert, property, roomyContext));
    }
    expect(winner(bypassAlert, "color", roomyContext)).toBe("var(--danger)");
    expect(winner(sharedAlert, "color", roomyContext)).toBe("var(--rs-attn)");
  });
});
