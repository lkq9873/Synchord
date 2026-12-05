import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { SessionRow, type SessionRowProps, type SessionRowState } from "./SessionRow";

function row(overrides: Partial<SessionRowProps> = {}) {
  const props: SessionRowProps = {
    title: "Bound the RPC budget",
    identity: "Claude Code",
    state: "idle",
    favorite: false,
    active: false,
    opening: false,
    openingLabel: "Opening conversation…",
    detail: "Claude Code · ACP · active · approval · seq 42",
    disabled: false,
    menuLabel: "Session actions",
    menuOpen: false,
    onOpen: () => undefined,
    onMenu: () => undefined,
    ...overrides,
  };
  return renderToStaticMarkup(<SessionRow {...props} />);
}

describe("SessionRow", () => {
  it("draws a different silhouette for every state it can observe", () => {
    const states: SessionRowState[] = ["approval", "running", "exited", "live", "idle", "archived"];
    const shapes = states.map((state) => {
      const html = row({ state });
      return html.slice(html.indexOf("<svg"), html.indexOf("</svg>"));
    });
    // Colour is not the carrier: §2 recorded five status systems with no shape
    // fallback, and this row is the first one to get out of that.
    expect(new Set(shapes).size).toBe(states.length);
  });

  it("marks favourites distinctly, but never at the cost of a live state", () => {
    expect(row({ favorite: true })).not.toBe(row({ favorite: false }));
    expect(row({ state: "approval", favorite: true })).toBe(row({ state: "approval", favorite: false }));
  });

  /**
   * Reported: starring a session stopped showing a star.
   *
   * The condition was `favorite && state === "idle"`, and `rowState` in App.tsx
   * only reaches "idle" for a session that is *not* running in the background
   * — anything live resolves to "live" first. So the star was invisible for
   * exactly the sessions a user keeps around long enough to want starred.
   *
   * The test that existed covered "idle" and "approval" and never "live",
   * which is how it passed throughout.
   */
  it.each(["idle", "live"] as const)("shows the star on a quiet %s session", (state) => {
    expect(row({ state, favorite: true })).toContain("favorite");
    expect(row({ state, favorite: true })).not.toBe(row({ state, favorite: false }));
  });

  it.each(["approval", "running", "exited"] as const)("never hides %s behind a star", (state) => {
    // These are the states the reader may have to act on. A star must not sit
    // where one of them belongs.
    expect(row({ state, favorite: true })).toBe(row({ state, favorite: false }));
  });

  it("keeps archived visible, because archiving is its own decision", () => {
    // Archiving and starring are two separate things the user did to one
    // session, and the rarer of them is the one worth drawing.
    expect(row({ state: "archived", favorite: true })).toBe(row({ state: "archived", favorite: false }));
  });

  it("keeps the full summary reachable instead of printing it", () => {
    const html = row({ state: "approval", stateLabel: "needs approval" });
    expect(html).toContain('title="Claude Code · ACP · active · approval · seq 42"');
    expect(html).toContain("Claude Code");
    expect(html).toContain("needs approval");
    // The sequence number is detail, not identity, so it does not take a line.
    expect(html.replace(/title="[^"]*"/, "")).not.toContain("seq 42");
  });

  it("shows the opening label instead of identity while a session opens", () => {
    const html = row({ opening: true, stateLabel: "running" });
    expect(html).toContain("Opening conversation…");
    expect(html).not.toContain("running");
  });

  it("reports menu state to assistive technology", () => {
    expect(row({ menuOpen: true })).toContain('aria-expanded="true"');
    expect(row({ menuOpen: false })).toContain('aria-expanded="false"');
  });

  it("disables opening without hiding the row", () => {
    const html = row({ disabled: true });
    expect(html).toContain("disabled");
    expect(html).toContain("Bound the RPC budget");
  });
});
