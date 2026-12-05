import synchordStill from "./assets/companion/synchord-still.webp";
import synchordIdleEnter from "./assets/companion/synchord-idle-enter.webm";
import synchordIdleHold from "./assets/companion/synchord-idle-hold.webm";
import synchordIdleExit from "./assets/companion/synchord-idle-exit.webm";
import synchordThinkingEnter from "./assets/companion/synchord-thinking-enter.webm";
import synchordThinkingHold from "./assets/companion/synchord-thinking-hold.webm";
import synchordThinkingBack from "./assets/companion/synchord-thinking-back.webm";
import synchordThinkingExit from "./assets/companion/synchord-thinking-exit.webm";
import synchordWorkingEnter from "./assets/companion/synchord-working-enter.webm";
import synchordWorkingHold from "./assets/companion/synchord-working-hold.webm";
import synchordWorkingExit from "./assets/companion/synchord-working-exit.webm";
import synchordApprovalEnter from "./assets/companion/synchord-approval-enter.webm";
import synchordApprovalHold from "./assets/companion/synchord-approval-hold.webm";
import synchordApprovalExit from "./assets/companion/synchord-approval-exit.webm";
import synchordWave from "./assets/companion/synchord-wave.webm";
import synchordCompleted from "./assets/companion/synchord-completed.webm";
import synchordError from "./assets/companion/synchord-error.webm";
import synchordTalk from "./assets/companion/synchord-talk.webm";
import synchordPoke from "./assets/companion/synchord-poke.webm";
import synchordCatch from "./assets/companion/synchord-catch.webm";
import synchordLand from "./assets/companion/synchord-land.webm";
import synchordStretch from "./assets/companion/synchord-stretch.webm";
import synchordWake from "./assets/companion/synchord-wake.webm";
import synchordWalkLeftEnter from "./assets/companion/synchord-walk-left-enter.webm";
import synchordWalkLeftHold from "./assets/companion/synchord-walk-left-hold.webm";
import synchordWalkLeftExit from "./assets/companion/synchord-walk-left-exit.webm";
import synchordWalkRightEnter from "./assets/companion/synchord-walk-right-enter.webm";
import synchordWalkRightHold from "./assets/companion/synchord-walk-right-hold.webm";
import synchordWalkRightExit from "./assets/companion/synchord-walk-right-exit.webm";
import synchordLiftedEnter from "./assets/companion/synchord-lifted-enter.webm";
import synchordLiftedHold from "./assets/companion/synchord-lifted-hold.webm";
import synchordLiftedExit from "./assets/companion/synchord-lifted-exit.webm";
import synchordDozeEnter from "./assets/companion/synchord-doze-enter.webm";
import synchordDozeHold from "./assets/companion/synchord-doze-hold.webm";
import synchordDozeExit from "./assets/companion/synchord-doze-exit.webm";
import synchordTransform from "./assets/companion/synchord-transform.webm";
import synchordAgentEnter from "./assets/companion/synchord-agent-enter.webm";
import synchordAgentHold from "./assets/companion/synchord-agent-hold.webm";
import synchordAgentExit from "./assets/companion/synchord-agent-exit.webm";
import synchordRevert from "./assets/companion/synchord-revert.webm";
import gptStill from "./assets/companion/gpt-still.webp";
import geminiStill from "./assets/companion/gemini-still.webp";
import museStill from "./assets/companion/muse-still.webp";
import grokStill from "./assets/companion/grok-still.webp";
import claudeStill from "./assets/companion/claude-still.webp";
import { packFile } from "./companionPacks";
import type { CompanionPet } from "./desktopSettings";

/** A companion who moves in video: every one, since the custom atlas was removed. */
export type ClipPet = Extract<CompanionPet, "synchord" | "gpt" | "gemini" | "muse" | "grok" | "claude">;

/** What a video companion holds while a state lasts, round after round. */
export type LoopScene = "idle" | "thinking" | "working" | "approval";
/** What she plays once, then her loop again. */
export type OnceScene = "wave" | "completed" | "error" | "talk" | "poke" | "catch" | "land" | "stretch" | "wake";
/**
 * What she enters, holds as long as it lasts, and leaves. `agent` is an AI
 * 娘's Agent form, for a long task: changed into
 * first, changed back from last (HeldClip's `before` and `after`).
 */
export type HoldScene = "walk-left" | "walk-right" | "lifted" | "doze" | "agent";

/**
 * One clip, stacked: the colour on the left half, premultiplied over black,
 * and its alpha as grey on the right. Chromium's encoders write no VP9 alpha
 * that plays back whole, so the two travel side by side as one opaque video
 * and the player puts them back together (clipPlayer.ts). `width` and
 * `height` are one half's.
 */
export interface CompanionClip {
  src: string;
  width: number;
  height: number;
}

/** A moment she enters, holds and leaves: the hold part repeats. */
export interface HeldClip {
  enter: CompanionClip;
  hold: CompanionClip;
  /** The hold played backwards, for one whose motion never comes back to itself: there and back, without a seam. */
  back?: CompanionClip;
  exit: CompanionClip;
  /**
   * Played before it is entered and after it is left, each once: the change
   * into her Agent form (18) and back (20), which end on the poses the hold's
   * entry begins from and her loops begin from.
   */
  before?: CompanionClip;
  after?: CompanionClip;
  /** A walk's steps, which carry the window (CompanionVideo.tsx). */
  stride?: Stride;
}

/**
 * A walk's stride, measured on its clip (make_clips.py's `walk_stride`). She
 * steps in place, as on a treadmill, so her planted foot slides back
 * `perFrame` of the clip's pixels from one frame to the next; the window
 * carried that far forward on each such frame keeps the foot still on the
 * desktop (a window moved by the clock let it slide back under
 * her at two to four times its speed). She steps from frame `enterFrom` of
 * the enter part on, on every frame of the hold, and on the exit's first
 * `exitSteps` frames; the turns before and after carry nothing.
 */
export interface Stride {
  perFrame: number;
  fps: number;
  enterFrom: number;
  enterFrames: number;
  holdFrames: number;
  exitSteps: number;
}

/** How many of a walk part's frames, from just after `after` to `frame`, carry her a step: each is the step into it. */
export function strideSteps(stride: Stride, part: "enter" | "hold" | "exit", after: number, frame: number): number {
  const [first, end] = part === "enter" ? [stride.enterFrom + 1, stride.enterFrames] : part === "hold" ? [0, stride.holdFrames] : [0, stride.exitSteps];
  return Math.max(0, Math.min(frame + 1, end) - Math.max(after + 1, first));
}

/** How far a walk of `rounds` holds carries her, in the clip's pixels. */
export function strideDistance(stride: Stride, rounds: number): number {
  return stride.perFrame * (Math.max(0, stride.enterFrames - 1 - stride.enterFrom) + rounds * stride.holdFrames + stride.exitSteps);
}

/**
 * A video companion's clips (who she is is companionProfiles.ts). Every clip
 * is cut to one box, begins just past the person's own art (a clip's first
 * two frames, drawn otherwise than the model draws her) and ends on the
 * model's drawing of her standing pose, so any of them follows any other
 * (clipDirector.ts); a moment she has no clip for plays her idle loop.
 */
export interface ClipCompanion {
  /** Her idle hold's first frame, keyed: shown until the video plays, and in its place without WebGL or with reduced motion. */
  still: string;
  /** Plays whenever nothing else does: entered, held round after round, and left, as her other states' loops are. */
  idle: HeldClip;
  loops?: Partial<Record<Exclude<LoopScene, "idle">, HeldClip>>;
  once?: Partial<Record<OnceScene, CompanionClip>>;
  held?: Partial<Record<HoldScene, HeldClip>>;
  /**
   * Other versions of a held moment, one taken at random each time she
   * enters it and kept until she has left it (for Synchord's
   * long task, conducting or an invisible piano; none since her focus form
   * replaced them).
   */
  alsoHeld?: Partial<Record<HoldScene, readonly HeldClip[]>>;
}

/**
 * The video companions. Made from the user's own character art with an
 * image-to-video model on a plain ground, keyed and stacked by the tools in
 * the lead's dispatch folder (`pet/`).
 */
export const CLIP_COMPANIONS: Readonly<Record<ClipPet, ClipCompanion>> = {
  synchord: {
    still: synchordStill,
    idle: { enter: { src: synchordIdleEnter, width: 584, height: 1000 }, hold: { src: synchordIdleHold, width: 584, height: 1000 }, exit: { src: synchordIdleExit, width: 584, height: 1000 } },
    loops: {
      thinking: { enter: { src: synchordThinkingEnter, width: 584, height: 1000 }, hold: { src: synchordThinkingHold, width: 584, height: 1000 }, back: { src: synchordThinkingBack, width: 584, height: 1000 }, exit: { src: synchordThinkingExit, width: 584, height: 1000 } },
      working: { enter: { src: synchordWorkingEnter, width: 584, height: 1000 }, hold: { src: synchordWorkingHold, width: 584, height: 1000 }, exit: { src: synchordWorkingExit, width: 584, height: 1000 } },
      approval: { enter: { src: synchordApprovalEnter, width: 584, height: 1000 }, hold: { src: synchordApprovalHold, width: 584, height: 1000 }, exit: { src: synchordApprovalExit, width: 584, height: 1000 } },
    },
    once: {
      wave: { src: synchordWave, width: 584, height: 1000 },
      completed: { src: synchordCompleted, width: 584, height: 1000 },
      error: { src: synchordError, width: 584, height: 1000 },
      talk: { src: synchordTalk, width: 584, height: 1000 },
      poke: { src: synchordPoke, width: 584, height: 1000 },
      catch: { src: synchordCatch, width: 584, height: 1000 },
      land: { src: synchordLand, width: 584, height: 1000 },
      stretch: { src: synchordStretch, width: 584, height: 1000 },
      wake: { src: synchordWake, width: 584, height: 1000 },
    },
    held: {
      "walk-left": { enter: { src: synchordWalkLeftEnter, width: 584, height: 1000 }, hold: { src: synchordWalkLeftHold, width: 584, height: 1000 }, exit: { src: synchordWalkLeftExit, width: 584, height: 1000 }, stride: { perFrame: 27.02, fps: 24, enterFrom: 12, enterFrames: 25, holdFrames: 39, exitSteps: 22 } },
      "walk-right": { enter: { src: synchordWalkRightEnter, width: 584, height: 1000 }, hold: { src: synchordWalkRightHold, width: 584, height: 1000 }, exit: { src: synchordWalkRightExit, width: 584, height: 1000 }, stride: { perFrame: 26.21, fps: 24, enterFrom: 8, enterFrames: 35, holdFrames: 38, exitSteps: 11 } },
      lifted: { enter: { src: synchordLiftedEnter, width: 584, height: 1000 }, hold: { src: synchordLiftedHold, width: 584, height: 1000 }, exit: { src: synchordLiftedExit, width: 584, height: 1000 } },
      doze: { enter: { src: synchordDozeEnter, width: 584, height: 1000 }, hold: { src: synchordDozeHold, width: 584, height: 1000 }, exit: { src: synchordDozeExit, width: 584, height: 1000 } },
      agent: { before: { src: synchordTransform, width: 584, height: 1000 }, enter: { src: synchordAgentEnter, width: 584, height: 1000 }, hold: { src: synchordAgentHold, width: 584, height: 1000 }, exit: { src: synchordAgentExit, width: 584, height: 1000 }, after: { src: synchordRevert, width: 584, height: 1000 } },
    },
  },
  gpt: {
    still: gptStill,
    idle: { enter: { src: packFile("gpt", "gpt-idle-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gpt", "gpt-idle-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gpt", "gpt-idle-exit.webm"), width: 592, height: 1000 } },
    loops: {
      thinking: { enter: { src: packFile("gpt", "gpt-thinking-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gpt", "gpt-thinking-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gpt", "gpt-thinking-exit.webm"), width: 592, height: 1000 } },
      working: { enter: { src: packFile("gpt", "gpt-working-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gpt", "gpt-working-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gpt", "gpt-working-exit.webm"), width: 592, height: 1000 } },
      approval: { enter: { src: packFile("gpt", "gpt-approval-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gpt", "gpt-approval-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gpt", "gpt-approval-exit.webm"), width: 592, height: 1000 } },
    },
    once: {
      wave: { src: packFile("gpt", "gpt-wave.webm"), width: 592, height: 1000 },
      completed: { src: packFile("gpt", "gpt-completed.webm"), width: 592, height: 1000 },
      error: { src: packFile("gpt", "gpt-error.webm"), width: 592, height: 1000 },
      talk: { src: packFile("gpt", "gpt-talk.webm"), width: 592, height: 1000 },
      poke: { src: packFile("gpt", "gpt-poke.webm"), width: 592, height: 1000 },
      catch: { src: packFile("gpt", "gpt-catch.webm"), width: 592, height: 1000 },
      land: { src: packFile("gpt", "gpt-land.webm"), width: 592, height: 1000 },
      stretch: { src: packFile("gpt", "gpt-stretch.webm"), width: 592, height: 1000 },
      wake: { src: packFile("gpt", "gpt-wake.webm"), width: 592, height: 1000 },
    },
    held: {
      "walk-left": { enter: { src: packFile("gpt", "gpt-walk-left-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gpt", "gpt-walk-left-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gpt", "gpt-walk-left-exit.webm"), width: 592, height: 1000 }, stride: { perFrame: 18.91, fps: 24, enterFrom: 22, enterFrames: 35, holdFrames: 45, exitSteps: 11 } },
      "walk-right": { enter: { src: packFile("gpt", "gpt-walk-right-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gpt", "gpt-walk-right-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gpt", "gpt-walk-right-exit.webm"), width: 592, height: 1000 }, stride: { perFrame: 22.2, fps: 24, enterFrom: 16, enterFrames: 37, holdFrames: 39, exitSteps: 12 } },
      lifted: { enter: { src: packFile("gpt", "gpt-lifted-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gpt", "gpt-lifted-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gpt", "gpt-lifted-exit.webm"), width: 592, height: 1000 } },
      doze: { enter: { src: packFile("gpt", "gpt-doze-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gpt", "gpt-doze-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gpt", "gpt-doze-exit.webm"), width: 592, height: 1000 } },
      agent: { before: { src: packFile("gpt", "gpt-transform.webm"), width: 592, height: 1000 }, enter: { src: packFile("gpt", "gpt-agent-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gpt", "gpt-agent-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gpt", "gpt-agent-exit.webm"), width: 592, height: 1000 }, after: { src: packFile("gpt", "gpt-revert.webm"), width: 592, height: 1000 } },
    },
  },
  gemini: {
    still: geminiStill,
    idle: { enter: { src: packFile("gemini", "gemini-idle-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gemini", "gemini-idle-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gemini", "gemini-idle-exit.webm"), width: 592, height: 1000 } },
    loops: {
      thinking: { enter: { src: packFile("gemini", "gemini-thinking-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gemini", "gemini-thinking-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gemini", "gemini-thinking-exit.webm"), width: 592, height: 1000 } },
      working: { enter: { src: packFile("gemini", "gemini-working-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gemini", "gemini-working-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gemini", "gemini-working-exit.webm"), width: 592, height: 1000 } },
      approval: { enter: { src: packFile("gemini", "gemini-approval-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gemini", "gemini-approval-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gemini", "gemini-approval-exit.webm"), width: 592, height: 1000 } },
    },
    once: {
      wave: { src: packFile("gemini", "gemini-wave.webm"), width: 592, height: 1000 },
      completed: { src: packFile("gemini", "gemini-completed.webm"), width: 592, height: 1000 },
      error: { src: packFile("gemini", "gemini-error.webm"), width: 592, height: 1000 },
      talk: { src: packFile("gemini", "gemini-talk.webm"), width: 592, height: 1000 },
      poke: { src: packFile("gemini", "gemini-poke.webm"), width: 592, height: 1000 },
      catch: { src: packFile("gemini", "gemini-catch.webm"), width: 592, height: 1000 },
      land: { src: packFile("gemini", "gemini-land.webm"), width: 592, height: 1000 },
      stretch: { src: packFile("gemini", "gemini-stretch.webm"), width: 592, height: 1000 },
      wake: { src: packFile("gemini", "gemini-wake.webm"), width: 592, height: 1000 },
    },
    held: {
      "walk-left": { enter: { src: packFile("gemini", "gemini-walk-left-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gemini", "gemini-walk-left-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gemini", "gemini-walk-left-exit.webm"), width: 592, height: 1000 }, stride: { perFrame: 32.68, fps: 24, enterFrom: 22, enterFrames: 30, holdFrames: 50, exitSteps: 19 } },
      "walk-right": { enter: { src: packFile("gemini", "gemini-walk-right-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gemini", "gemini-walk-right-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gemini", "gemini-walk-right-exit.webm"), width: 592, height: 1000 }, stride: { perFrame: 42.48, fps: 24, enterFrom: 7, enterFrames: 34, holdFrames: 50, exitSteps: 15 } },
      lifted: { enter: { src: packFile("gemini", "gemini-lifted-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gemini", "gemini-lifted-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gemini", "gemini-lifted-exit.webm"), width: 592, height: 1000 } },
      doze: { enter: { src: packFile("gemini", "gemini-doze-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gemini", "gemini-doze-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gemini", "gemini-doze-exit.webm"), width: 592, height: 1000 } },
      agent: { before: { src: packFile("gemini", "gemini-transform.webm"), width: 592, height: 1000 }, enter: { src: packFile("gemini", "gemini-agent-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("gemini", "gemini-agent-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("gemini", "gemini-agent-exit.webm"), width: 592, height: 1000 }, after: { src: packFile("gemini", "gemini-revert.webm"), width: 592, height: 1000 } },
    },
  },
  muse: {
    still: museStill,
    idle: { enter: { src: packFile("muse", "muse-idle-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("muse", "muse-idle-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("muse", "muse-idle-exit.webm"), width: 592, height: 1000 } },
    loops: {
      thinking: { enter: { src: packFile("muse", "muse-thinking-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("muse", "muse-thinking-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("muse", "muse-thinking-exit.webm"), width: 592, height: 1000 } },
      working: { enter: { src: packFile("muse", "muse-working-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("muse", "muse-working-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("muse", "muse-working-exit.webm"), width: 592, height: 1000 } },
      approval: { enter: { src: packFile("muse", "muse-approval-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("muse", "muse-approval-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("muse", "muse-approval-exit.webm"), width: 592, height: 1000 } },
    },
    once: {
      wave: { src: packFile("muse", "muse-wave.webm"), width: 592, height: 1000 },
      completed: { src: packFile("muse", "muse-completed.webm"), width: 592, height: 1000 },
      error: { src: packFile("muse", "muse-error.webm"), width: 592, height: 1000 },
      talk: { src: packFile("muse", "muse-talk.webm"), width: 592, height: 1000 },
      poke: { src: packFile("muse", "muse-poke.webm"), width: 592, height: 1000 },
      catch: { src: packFile("muse", "muse-catch.webm"), width: 592, height: 1000 },
      land: { src: packFile("muse", "muse-land.webm"), width: 592, height: 1000 },
      stretch: { src: packFile("muse", "muse-stretch.webm"), width: 592, height: 1000 },
      wake: { src: packFile("muse", "muse-wake.webm"), width: 592, height: 1000 },
    },
    held: {
      "walk-left": { enter: { src: packFile("muse", "muse-walk-left-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("muse", "muse-walk-left-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("muse", "muse-walk-left-exit.webm"), width: 592, height: 1000 }, stride: { perFrame: 25.33, fps: 24, enterFrom: 23, enterFrames: 37, holdFrames: 51, exitSteps: 5 } },
      "walk-right": { enter: { src: packFile("muse", "muse-walk-right-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("muse", "muse-walk-right-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("muse", "muse-walk-right-exit.webm"), width: 592, height: 1000 }, stride: { perFrame: 24.51, fps: 24, enterFrom: 34, enterFrames: 47, holdFrames: 37, exitSteps: 5 } },
      lifted: { enter: { src: packFile("muse", "muse-lifted-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("muse", "muse-lifted-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("muse", "muse-lifted-exit.webm"), width: 592, height: 1000 } },
      doze: { enter: { src: packFile("muse", "muse-doze-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("muse", "muse-doze-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("muse", "muse-doze-exit.webm"), width: 592, height: 1000 } },
      agent: { before: { src: packFile("muse", "muse-transform.webm"), width: 592, height: 1000 }, enter: { src: packFile("muse", "muse-agent-enter.webm"), width: 592, height: 1000 }, hold: { src: packFile("muse", "muse-agent-hold.webm"), width: 592, height: 1000 }, exit: { src: packFile("muse", "muse-agent-exit.webm"), width: 592, height: 1000 }, after: { src: packFile("muse", "muse-revert.webm"), width: 592, height: 1000 } },
    },
  },
  grok: {
    still: grokStill,
    idle: { enter: { src: packFile("grok", "grok-idle-enter.webm"), width: 600, height: 1000 }, hold: { src: packFile("grok", "grok-idle-hold.webm"), width: 600, height: 1000 }, exit: { src: packFile("grok", "grok-idle-exit.webm"), width: 600, height: 1000 } },
    loops: {
      thinking: { enter: { src: packFile("grok", "grok-thinking-enter.webm"), width: 600, height: 1000 }, hold: { src: packFile("grok", "grok-thinking-hold.webm"), width: 600, height: 1000 }, exit: { src: packFile("grok", "grok-thinking-exit.webm"), width: 600, height: 1000 } },
      working: { enter: { src: packFile("grok", "grok-working-enter.webm"), width: 600, height: 1000 }, hold: { src: packFile("grok", "grok-working-hold.webm"), width: 600, height: 1000 }, exit: { src: packFile("grok", "grok-working-exit.webm"), width: 600, height: 1000 } },
      approval: { enter: { src: packFile("grok", "grok-approval-enter.webm"), width: 600, height: 1000 }, hold: { src: packFile("grok", "grok-approval-hold.webm"), width: 600, height: 1000 }, exit: { src: packFile("grok", "grok-approval-exit.webm"), width: 600, height: 1000 } },
    },
    once: {
      wave: { src: packFile("grok", "grok-wave.webm"), width: 600, height: 1000 },
      completed: { src: packFile("grok", "grok-completed.webm"), width: 600, height: 1000 },
      error: { src: packFile("grok", "grok-error.webm"), width: 600, height: 1000 },
      talk: { src: packFile("grok", "grok-talk.webm"), width: 600, height: 1000 },
      poke: { src: packFile("grok", "grok-poke.webm"), width: 600, height: 1000 },
      catch: { src: packFile("grok", "grok-catch.webm"), width: 600, height: 1000 },
      land: { src: packFile("grok", "grok-land.webm"), width: 600, height: 1000 },
      stretch: { src: packFile("grok", "grok-stretch.webm"), width: 600, height: 1000 },
      wake: { src: packFile("grok", "grok-wake.webm"), width: 600, height: 1000 },
    },
    held: {
      "walk-left": { enter: { src: packFile("grok", "grok-walk-left-enter.webm"), width: 600, height: 1000 }, hold: { src: packFile("grok", "grok-walk-left-hold.webm"), width: 600, height: 1000 }, exit: { src: packFile("grok", "grok-walk-left-exit.webm"), width: 600, height: 1000 }, stride: { perFrame: 32.5, fps: 24, enterFrom: 26, enterFrames: 40, holdFrames: 36, exitSteps: 15 } },
      "walk-right": { enter: { src: packFile("grok", "grok-walk-right-enter.webm"), width: 600, height: 1000 }, hold: { src: packFile("grok", "grok-walk-right-hold.webm"), width: 600, height: 1000 }, exit: { src: packFile("grok", "grok-walk-right-exit.webm"), width: 600, height: 1000 }, stride: { perFrame: 30.0, fps: 24, enterFrom: 32, enterFrames: 38, holdFrames: 38, exitSteps: 17 } },
      lifted: { enter: { src: packFile("grok", "grok-lifted-enter.webm"), width: 600, height: 1000 }, hold: { src: packFile("grok", "grok-lifted-hold.webm"), width: 600, height: 1000 }, exit: { src: packFile("grok", "grok-lifted-exit.webm"), width: 600, height: 1000 } },
      doze: { enter: { src: packFile("grok", "grok-doze-enter.webm"), width: 600, height: 1000 }, hold: { src: packFile("grok", "grok-doze-hold.webm"), width: 600, height: 1000 }, exit: { src: packFile("grok", "grok-doze-exit.webm"), width: 600, height: 1000 } },
      agent: { before: { src: packFile("grok", "grok-transform.webm"), width: 600, height: 1000 }, enter: { src: packFile("grok", "grok-agent-enter.webm"), width: 600, height: 1000 }, hold: { src: packFile("grok", "grok-agent-hold.webm"), width: 600, height: 1000 }, exit: { src: packFile("grok", "grok-agent-exit.webm"), width: 600, height: 1000 }, after: { src: packFile("grok", "grok-revert.webm"), width: 600, height: 1000 } },
    },
  },
  claude: {
    still: claudeStill,
    idle: { enter: { src: packFile("claude", "claude-idle-enter.webm"), width: 608, height: 1000 }, hold: { src: packFile("claude", "claude-idle-hold.webm"), width: 608, height: 1000 }, exit: { src: packFile("claude", "claude-idle-exit.webm"), width: 608, height: 1000 } },
    loops: {
      thinking: { enter: { src: packFile("claude", "claude-thinking-enter.webm"), width: 608, height: 1000 }, hold: { src: packFile("claude", "claude-thinking-hold.webm"), width: 608, height: 1000 }, exit: { src: packFile("claude", "claude-thinking-exit.webm"), width: 608, height: 1000 } },
      working: { enter: { src: packFile("claude", "claude-working-enter.webm"), width: 608, height: 1000 }, hold: { src: packFile("claude", "claude-working-hold.webm"), width: 608, height: 1000 }, exit: { src: packFile("claude", "claude-working-exit.webm"), width: 608, height: 1000 } },
      approval: { enter: { src: packFile("claude", "claude-approval-enter.webm"), width: 608, height: 1000 }, hold: { src: packFile("claude", "claude-approval-hold.webm"), width: 608, height: 1000 }, exit: { src: packFile("claude", "claude-approval-exit.webm"), width: 608, height: 1000 } },
    },
    once: {
      wave: { src: packFile("claude", "claude-wave.webm"), width: 608, height: 1000 },
      completed: { src: packFile("claude", "claude-completed.webm"), width: 608, height: 1000 },
      error: { src: packFile("claude", "claude-error.webm"), width: 608, height: 1000 },
      talk: { src: packFile("claude", "claude-talk.webm"), width: 608, height: 1000 },
      poke: { src: packFile("claude", "claude-poke.webm"), width: 608, height: 1000 },
      catch: { src: packFile("claude", "claude-catch.webm"), width: 608, height: 1000 },
      land: { src: packFile("claude", "claude-land.webm"), width: 608, height: 1000 },
      stretch: { src: packFile("claude", "claude-stretch.webm"), width: 608, height: 1000 },
      wake: { src: packFile("claude", "claude-wake.webm"), width: 608, height: 1000 },
    },
    held: {
      "walk-left": { enter: { src: packFile("claude", "claude-walk-left-enter.webm"), width: 608, height: 1000 }, hold: { src: packFile("claude", "claude-walk-left-hold.webm"), width: 608, height: 1000 }, exit: { src: packFile("claude", "claude-walk-left-exit.webm"), width: 608, height: 1000 }, stride: { perFrame: 29.78, fps: 24, enterFrom: 24, enterFrames: 28, holdFrames: 45, exitSteps: 14 } },
      "walk-right": { enter: { src: packFile("claude", "claude-walk-right-enter.webm"), width: 608, height: 1000 }, hold: { src: packFile("claude", "claude-walk-right-hold.webm"), width: 608, height: 1000 }, exit: { src: packFile("claude", "claude-walk-right-exit.webm"), width: 608, height: 1000 }, stride: { perFrame: 24.33, fps: 24, enterFrom: 19, enterFrames: 33, holdFrames: 51, exitSteps: 6 } },
      lifted: { enter: { src: packFile("claude", "claude-lifted-enter.webm"), width: 608, height: 1000 }, hold: { src: packFile("claude", "claude-lifted-hold.webm"), width: 608, height: 1000 }, exit: { src: packFile("claude", "claude-lifted-exit.webm"), width: 608, height: 1000 } },
      doze: { enter: { src: packFile("claude", "claude-doze-enter.webm"), width: 608, height: 1000 }, hold: { src: packFile("claude", "claude-doze-hold.webm"), width: 608, height: 1000 }, exit: { src: packFile("claude", "claude-doze-exit.webm"), width: 608, height: 1000 } },
      agent: { before: { src: packFile("claude", "claude-transform.webm"), width: 608, height: 1000 }, enter: { src: packFile("claude", "claude-agent-enter.webm"), width: 608, height: 1000 }, hold: { src: packFile("claude", "claude-agent-hold.webm"), width: 608, height: 1000 }, exit: { src: packFile("claude", "claude-agent-exit.webm"), width: 608, height: 1000 }, after: { src: packFile("claude", "claude-revert.webm"), width: 608, height: 1000 } },
    },
  },
};

export function isClipPet(pet: CompanionPet): pet is ClipPet {
  return Object.hasOwn(CLIP_COMPANIONS, pet);
}

/**
 * How tall a video companion stands for the size setting, which was a frame
 * cell's width: its range, 72 to 160, gives 180 to 400 pixels, and the
 * default 120 gives 300, the smallest of the heights the user was shown.
 */
export function clipHeight(companionSize: number): number {
  return Math.round(companionSize * 2.5);
}

export function clipWidth(clip: CompanionClip, height: number): number {
  return Math.round(height * clip.width / clip.height);
}
