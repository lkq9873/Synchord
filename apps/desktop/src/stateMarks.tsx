/**
 * The silhouettes Synchord uses to say what state something is in.
 *
 * FRONTEND_DESIGN_NOTES §2 measured five status systems encoding state as
 * colour alone, and §4.4 gives a second reason not to lean on hue: five vendor
 * identities share this screen, so a colour also reads as a vendor marker. Every
 * state therefore gets an outline that survives being seen without colour.
 *
 * Shared rather than per-component so a state means the same thing wherever it
 * appears. A turn that is running in the transcript and the session that owns it
 * in the rail draw the same mark; if they diverged, the reader would have to
 * learn the vocabulary twice.
 *
 * `SessionRow` was written first and proved the shape of this; `TurnState` is
 * the second consumer, which is what turned it into a module.
 */

import type { ReactNode } from "react";

/**
 * States two different surfaces can actually observe. Anything not in this list
 * would be a claim rather than an observation, which is the line the rest of the
 * product already holds.
 */
export type MarkState =
  | "idle"
  | "live"
  | "running"
  | "approval"
  | "completed"
  | "failed"
  | "cancelled"
  | "exited"
  | "archived"
  | "favorite"
  | "waiting";

/** Every state this module can draw, for tests that assert they differ. */
export const MARK_STATES: readonly MarkState[] = [
  "idle", "live", "running", "approval", "completed", "failed",
  "cancelled", "exited", "archived", "favorite", "waiting",
];

const SVG = { viewBox: "0 0 16 16", "aria-hidden": true, focusable: false } as const;

/**
 * The counter-shape inside a filled mark has to be the surface behind it rather
 * than a fixed colour, or it vanishes under a skin that changes the background.
 */
const CUT = "state-mark-cut";

export function StateMark({ state }: { state: MarkState }): ReactNode {
  switch (state) {
    case "approval":
      return (
        <svg {...SVG} className="state-mark approval">
          <path d="M8 2.4 L14.4 13.2 H1.6 Z" fill="currentColor" />
          <rect x="7.25" y="6" width="1.5" height="3.6" rx=".75" className={CUT} />
          <rect x="7.25" y="10.4" width="1.5" height="1.5" rx=".75" className={CUT} />
        </svg>
      );
    case "running":
      return (
        <svg {...SVG} className="state-mark running">
          <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth="1.6"
                  strokeLinecap="round" strokeDasharray="9 5" />
          <circle cx="8" cy="8" r="2.4" fill="currentColor" />
        </svg>
      );
    case "completed":
      return (
        <svg {...SVG} className="state-mark completed">
          <path d="M3 8.4 L6.4 11.8 L13.2 4.6" fill="none" stroke="currentColor"
                strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
    case "failed":
      return (
        <svg {...SVG} className="state-mark failed">
          <path d="M8 1.6 L14.4 8 L8 14.4 L1.6 8 Z" fill="currentColor" />
          <rect x="7.25" y="4.4" width="1.5" height="4.2" rx=".75" className={CUT} />
          <rect x="7.25" y="9.8" width="1.5" height="1.5" rx=".75" className={CUT} />
        </svg>
      );
    case "cancelled":
      return (
        <svg {...SVG} className="state-mark cancelled">
          <circle cx="8" cy="8" r="5.6" fill="none" stroke="currentColor" strokeWidth="1.6" />
          <path d="M4.6 8 H11.4" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
        </svg>
      );
    case "exited":
      return (
        <svg {...SVG} className="state-mark exited">
          <rect x="2.6" y="2.6" width="10.8" height="10.8" rx="2.6" fill="none"
                stroke="currentColor" strokeWidth="1.5" strokeDasharray="3 2.6" />
        </svg>
      );
    case "archived":
      return (
        <svg {...SVG} className="state-mark archived">
          <rect x="2" y="4" width="12" height="3" rx="1.2" fill="currentColor" />
          <path d="M3.6 8 H12.4 V12.6 A1 1 0 0 1 11.4 13.6 H4.6 A1 1 0 0 1 3.6 12.6 Z"
                fill="none" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      );
    case "favorite":
      return (
        <svg {...SVG} className="state-mark favorite">
          <path d="M8 1.8 L9.9 6 L14.3 6.5 L11 9.5 L11.9 13.9 L8 11.7 L4.1 13.9 L5 9.5 L1.7 6.5 L6.1 6 Z"
                fill="currentColor" />
        </svg>
      );
    case "waiting":
      // Three steps, not a spinner: a turn that has not started yet is not busy,
      // and animating it would say otherwise.
      return (
        <svg {...SVG} className="state-mark waiting">
          <circle cx="3.4" cy="8" r="1.3" fill="currentColor" />
          <circle cx="8" cy="8" r="1.3" fill="currentColor" />
          <circle cx="12.6" cy="8" r="1.3" fill="currentColor" />
        </svg>
      );
    case "live":
      return (
        <svg {...SVG} className="state-mark live">
          <circle cx="8" cy="8" r="4.6" fill="currentColor" stroke="currentColor" strokeWidth="1.6" />
        </svg>
      );
    default:
      return (
        <svg {...SVG} className="state-mark idle">
          <circle cx="8" cy="8" r="4.6" fill="none" stroke="currentColor" strokeWidth="1.6" />
        </svg>
      );
  }
}
