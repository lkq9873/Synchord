import { describe, expect, it } from "vitest";

const sources = import.meta.glob("./App.tsx", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const app = sources["./App.tsx"];

/** The body of one `async function name(` in App.tsx, comments stripped. */
function functionBody(source: string, name: string): string {
  const start = source.indexOf(`async function ${name}(`);
  expect(start, `${name} is not in App.tsx`).toBeGreaterThan(-1);
  let depth = 0;
  let end = start;
  for (let at = source.indexOf("{", start); at < source.length; at += 1) {
    if (source[at] === "{") depth += 1;
    else if (source[at] === "}") {
      depth -= 1;
      if (depth === 0) { end = at; break; }
    }
  }
  return source
    .slice(start, end)
    .split("\n")
    .filter((line) => {
      const trimmed = line.trim();
      return !trimmed.startsWith("//") && !trimmed.startsWith("*") && !trimmed.startsWith("/*");
    })
    .join("\n");
}

/**
 * Reported from use, twice: one message arrived as two, each a real turn the
 * Agent answered.
 *
 * The first report was an input method — the Enter that accepts a candidate is
 * a `keydown` whose key is "Enter". Fixing that did not fix this, and
 * the reason is a second defect underneath: `turn` is not set until
 * `turn.start` answers, and the composer kept its text until then, so a second
 * Enter inside the round trip passed every guard and started an identical turn.
 *
 * Mod+Enter had hidden it for as long as it was the binding: a two-hand chord
 * is not double-pressed. Making Enter the send key exposed it.
 */
describe("a message is sent once", () => {
  const startTurn = functionBody(app, "startTurn");

  /**
   * The one that was actually causing the report. Three fixes went into
   * `startTurn` before the durable snapshot was read and showed a single turn
   * behind two rendered ones -- nothing was ever sent twice. Both paths that
   * add a turn to the transcript must go through the same dedupe.
   */
  it("adds the started turn to the transcript through the deduplicating path", () => {
    expect(
      startTurn,
      "the response appends unconditionally, so the turn_started event's entry is drawn again",
    ).toContain("setConversationTurns((current) => adoptTurn(current, {");
    expect(startTurn).not.toMatch(/setConversationTurns\(\(current\) => \[\.\.\.current,/);
  });

  it("refuses a second send while the first is still in flight", () => {
    expect(
      startTurn,
      "nothing stops a second Enter during the turn.start round trip",
    ).toMatch(/if \(startingTurnRef\.current\) return;/);
    expect(startTurn).toContain("startingTurnRef.current = true;");
    // Released whatever happens, or one failed send disables the composer.
    expect(startTurn).toMatch(/finally \{\s*startingTurnRef\.current = false;/);
  });

  it("empties the composer before the round trip, not after it", () => {
    // Anchored on the send path. The first version searched the whole body and
    // found the `setPrompt("")` in the slash-command branch, which also sits
    // before the await -- so deleting the real one left the guard green. The shape: apparatus that measures something adjacent to the question.
    const claimed = startTurn.indexOf("startingTurnRef.current = true;");
    const sent = startTurn.indexOf('await callAgentd<StartTurnResponse>("turn.start"');
    expect(claimed, "the send is never claimed").toBeGreaterThan(-1);
    expect(sent, "the turn is never started").toBeGreaterThan(-1);
    const window = startTurn.slice(claimed, sent);
    expect(
      window,
      "the composer still reads back what was just sent, which is what made a second Enter look reasonable",
    ).toContain('setPrompt("");');
    expect(window).toContain("setPendingAttachments([]);");
  });

  /**
   * The layer the first two fixes could not reach. `setPrompt("")` does not
   * take effect until React commits, and `turn.start` answers as soon as the
   * turn is registered -- tens of milliseconds. A second Enter in that gap runs
   * a closure whose `prompt` is still the old text and whose in-flight flag has
   * already been released in `finally`, so both guards pass.
   */
  it("decides from state that is current, not from the render it was created in", () => {
    expect(
      startTurn,
      "the emptiness check reads the render closure, which is stale for the keystroke that matters",
    ).not.toMatch(/if \(!session \|\| \(!prompt\.trim\(\)/);
    expect(startTurn).toContain("if (!submittedPrompt && submittedAttachments.length === 0 && !submittedSkill) return;");
    expect(
      startTurn,
      "the submitted text comes from the closure too, so a stale send would resend the old words",
    ).toContain("skillDraft((commandRequest?.prompt ?? promptRef.current).trim()");
  });

  it("keeps that ref in step with the state it mirrors", () => {
    // A ref only some callers update is worse than no ref: the guard would read
    // a value nobody wrote. `setPromptState` exists in exactly two places --
    // the declaration and the one wrapper that also writes the ref -- so every
    // other call site goes through `setPrompt` and cannot bypass it.
    const app = sources["./App.tsx"];
    expect(app).toMatch(/const setPrompt = useCallback\(\(value: string\) => \{\s*promptRef\.current = value;\s*setPromptState\(value\);/);
    expect(
      (app.match(/setPromptState/g) ?? []).length,
      "another caller sets the state without the ref, so the guard can read a stale value",
    ).toBe(2);
  });

  it("hands the words back when the turn never started", () => {
    // Clearing early is only safe if a failure restores it. The turn did not
    // start -- its Agent could not start, or the start failed -- so
    // retyping the message is not the user's job.
    const giveBack = startTurn.slice(startTurn.indexOf("const giveBack = () => {"), startTurn.indexOf("try {"));
    expect(giveBack).toContain("setPrompt(submittedPrompt);");
    expect(giveBack).toContain("setPendingAttachments(submittedAttachments);");
    const failure = startTurn.slice(startTurn.indexOf("} catch (cause) {"));
    expect(failure).toContain("giveBack();");
    const notStarted = startTurn.slice(startTurn.indexOf("await ensureLive("), startTurn.indexOf("const params: StartTurnParams"));
    expect(notStarted).toContain("giveBack();");
  });
});
