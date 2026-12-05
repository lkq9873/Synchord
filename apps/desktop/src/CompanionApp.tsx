import { useEffect, useLayoutEffect, useMemo, useRef, useState, type DragEvent, type MouseEvent, type PointerEvent } from "react";
import { desktopHostKind } from "./desktopHost";
import { COMPANION_DROP_LIMITS, COMPANION_REPLY_LIMIT, type CompanionAnchor, type CompanionDroppedFile, type CompanionPlace } from "./desktopHostContract";

import { companionAnswerApproval, companionDrag, companionDropFiles, companionLayout, companionMenu, companionNudge, companionOpenSession, companionPlace, companionPointerThrough, companionReply, companionShowWorkbench, getMachineStatus, listenCompanionMoved, listenCompanionStatus, systemIdleSeconds } from "./rpc";
import { readDesktopSettings } from "./desktopSettings";
import { uiTextFor } from "./i18n";
import { EMPTY_MACHINE_STATUS, type CompanionSessionState, type MachineApproval, type MachineStatus } from "./machineStatus";
import { applySkinPalette, skinById } from "./skinPackages";
import { REACTION_FRESH_MS, type Playing, type Reaction, type Wanted } from "./clipDirector";
import { CLIP_COMPANIONS, clipHeight, strideDistance, type HoldScene, type LoopScene, type OnceScene } from "./companionClips";
import { useCompanionPack } from "./companionPack";
import { isPackPet } from "./companionPacks";
import { CompanionVideo, type CompanionVideoHandle } from "./CompanionVideo";
import { CHANGE_AFTER_MS, isWorking, mayDoze, trackAllowances, trackSessions, WAVE_EVERY_MS, workingSince, type BubbleKind, type CompanionBubble, type TrackedSession } from "./companionReactions";
import { collide, flightStep, isThrow, LONGEST_FLIGHT_MS, releaseVelocity, walkPlan, type DragSample, type Flight } from "./companionMotion";
import { isQuietHour, readCompanionBehavior, type CompanionBehavior } from "./companionBehavior";
import { approvalOptionLabel } from "./agentdText";
import { compactTokens, fullTokens } from "./usageStats";
import { asideAnchor, asideFrame, asideSide, type AsideSide } from "./companionAside";

/** When several things happen at once, the one said first. */
const BUBBLE_ORDER: Record<BubbleKind, number> = { approval: 0, error: 1, allowance: 2, completed: 3, note: 4 };

const STATE_GLYPH: Record<CompanionSessionState, string> = {
  idle: "○",
  thinking: "…",
  tool: "⚙",
  approval: "!",
  completed: "✓",
  error: "×",
  exited: "–",
};

/** A dropped file's bytes, read as the composer reads its attachments. */
function readBytes(file: File): Promise<Uint8Array> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error ?? new Error(`Could not read ${file.name}.`));
    reader.onload = () => resolve(new Uint8Array(reader.result as ArrayBuffer));
    reader.readAsArrayBuffer(file);
  });
}

export function CompanionApp() {
  const electronHost = desktopHostKind() === "electron";
  const [settings, setSettings] = useState(() => readDesktopSettings());
  const [systemDark, setSystemDark] = useState(() => window.matchMedia("(prefers-color-scheme: dark)").matches);
  const [reducedMotion, setReducedMotion] = useState(() => window.matchMedia("(prefers-reduced-motion: reduce)").matches);
  const uiText = uiTextFor(settings.locale);
  const [status, setStatus] = useState<MachineStatus>(EMPTY_MACHINE_STATUS);
  const [petHovered, setPetHovered] = useState(false);
  // What it says over its head and its card of live conversations, opened by
  // a click (companionReactions.ts): the pointer resting on it shows its
  // state and its conversation's name, and opens nothing (the card came up at every pass).
  const tracked = useRef<Map<string, TrackedSession>>(new Map());
  const [bubble, setBubble] = useState<CompanionBubble>();
  const [cardOpen, setCardOpen] = useState(false);
  // A video companion's card goes beside her, on the side of her screen with
  // more room, and so does a line where her head is too near the screen's
  // top for it (companionAside.ts); her window grows away from it, from the
  // corner `anchor`, so she stays where she stands. `place` is where her
  // window stood when last read.
  const place = useRef<CompanionPlace | null>(null);
  const [side, setSide] = useState<AsideSide>("left");
  const anchor = useRef<CompanionAnchor>("bottom");
  const [lineBeside, setLineBeside] = useState<string>();
  // Read again after she has moved, which places what is beside her anew.
  const [placeTick, setPlaceTick] = useState(0);
  const [behavior, setBehavior] = useState<CompanionBehavior>(() => readCompanionBehavior());
  const behaviorRef = useRef(behavior);
  behaviorRef.current = behavior;
  const allowancesSaid = useRef<Map<string, number>>(undefined);
  // A line typed to a conversation from its row, and the row just answered.
  const [replying, setReplying] = useState<string>();
  const [replyText, setReplyText] = useState("");
  const [replyNote, setReplyNote] = useState<string>();
  const [sent, setSent] = useState<string>();
  const [dropping, setDropping] = useState(false);
  const [idleSeconds, setIdleSeconds] = useState<number>();
  const [now, setNow] = useState(() => Date.now());
  const state = status.sessions[0]?.state ?? (status.connection === "connected" ? "idle" : "exited");
  const dozing = mayDoze(status.sessions, idleSeconds, now) && !petHovered && !cardOpen && !bubble && !dropping;
  // A review or a contest at work, with no conversation of its own to show, reads along.
  const shownState = state === "idle" && status.reviewing ? "tool" : state;
  const working = status.sessions.filter((session) => isWorking(session.state) || session.state === "approval");
  // Every companion moves in video (companionClips.ts): the last one played
  // from frames, an atlas the person imported, was removed.
  const pet = settings.companionPet;
  const clip = CLIP_COMPANIONS[pet];
  // A companion whose set is downloaded stands still until it is all here
  // (companionPacks.ts): her still is in the installer, her clips are not.
  const pack = useCompanionPack(pet);
  const moving = !isPackPet(pet) || pack?.state === "ready";
  const standing = clipHeight(settings.companionSize);
  // A video companion's reactions (clipDirector.ts): each asked for once.
  const reactions = useRef(0);
  const [reaction, setReaction] = useState<Reaction>();
  // Woken from a doze, she wakes first: until her
  // waking begins, what she is asked to play next follows it.
  const waking = useRef<Reaction>(undefined);
  const react = (scene: OnceScene) => {
    if (!clip.once?.[scene]) return;
    reactions.current += 1;
    const wake = waking.current;
    waking.current = undefined;
    if (wake && scene !== "wake" && Date.now() - wake.at <= REACTION_FRESH_MS) {
      setReaction({ scene: "wake", id: reactions.current, at: Date.now(), then: scene });
      return;
    }
    setReaction({ scene, id: reactions.current, at: Date.now() });
  };
  const [flying, setFlying] = useState(false);
  // Her own walk: she turns first, and the window goes with her steps.
  const [stroll, setStroll] = useState<"walk-left" | "walk-right">();
  // The rounds still to take before she turns back, and whether her turn has begun.
  const strollPlan = useRef<{ rounds: number; began: boolean }>(undefined);
  // What is left of a whole pixel after the steps so far (the host moves whole pixels).
  const stepCarry = useRef(0);
  // The window is the size of what it shows: what she, her labels and what is
  // beside her take, measured -- they are laid out at their own size
  // (styles.css), so the measure never follows the window back.
  const stage = useRef<HTMLDivElement>(null);
  const shell = useRef<HTMLDivElement>(null);
  const aside = useRef<HTMLDivElement>(null);
  const overlayShown = cardOpen || Boolean(bubble);
  // The line she says now went beside her for want of room over her head.
  const besideNow = Boolean(bubble && lineBeside === bubble.id);
  const asideKind = cardOpen ? "card" : besideNow ? "line" : undefined;
  const herMiddle = () => {
    const box = shell.current?.getBoundingClientRect();
    return box && box.width > 0 ? box.left + box.width / 2 : window.innerWidth / 2;
  };
  // Beside her, as high as she is -- on her middle for the card, her face for
  // a line -- and never past her screen's top nor below her caption, which
  // is her window's bottom (asideFrame).
  const placeAside = () => {
    const outer = stage.current;
    const labels = shell.current;
    const box = aside.current;
    const her = labels?.querySelector<HTMLElement>(".companion-video");
    if (!outer || !labels) return;
    if (!box || !her) {
      outer.style.removeProperty("--aside-top");
      outer.style.removeProperty("--labels-top");
      return;
    }
    box.style.removeProperty("max-height");
    const labelsBox = labels.getBoundingClientRect();
    const herBox = her.getBoundingClientRect();
    const card = box.dataset.kind === "card";
    const down = (share: number) => herBox.top - labelsBox.top + herBox.height * share;
    const where = place.current;
    const roomAbove = where ? where.y + where.height - labelsBox.height - where.area.y : undefined;
    const fit = asideFrame(box.getBoundingClientRect().height, down(card ? 0.5 : 0.16), labelsBox.height, roomAbove, down(card ? 0.42 : 0.16));
    outer.style.setProperty("--aside-top", `${Math.max(0, fit.top)}px`);
    outer.style.setProperty("--labels-top", `${Math.max(0, -fit.top)}px`);
    box.style.setProperty("--tail", `${fit.tail}px`);
    if (fit.maxHeight !== undefined) box.style.maxHeight = `${fit.maxHeight}px`;
  };
  useLayoutEffect(() => {
    const element = shell.current;
    if (!element) return undefined;
    let frame: number | undefined;
    const measure = () => {
      frame = undefined;
      // A line over her head that would go past her screen's top goes beside her.
      const where = place.current;
      if (bubble && !cardOpen && !besideNow && where && where.y + where.height - element.getBoundingClientRect().height < where.area.y) {
        setSide(asideSide(where, herMiddle()));
        setLineBeside(bubble.id);
        return;
      }
      // Her window grows away from what is beside her; with nothing there it
      // is her own width, and keeps the corner it last kept.
      if (asideKind) anchor.current = asideAnchor(side);
      if (stage.current) stage.current.dataset.anchor = anchor.current;
      placeAside();
      const box = (stage.current ?? element).getBoundingClientRect();
      void companionLayout(box.width, box.height, anchor.current);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return undefined;
    // What is over its head or beside her grows too: a reply line, an approval's choices.
    const observer = new ResizeObserver(() => { frame ??= requestAnimationFrame(measure); });
    observer.observe(stage.current ?? element);
    if (aside.current) observer.observe(aside.current);
    return () => {
      observer.disconnect();
      if (frame !== undefined) cancelAnimationFrame(frame);
    };
  // A new line, even over one still said, is placed afresh.
  }, [clip, standing, overlayShown, asideKind, side, besideNow, placeTick, bubble?.id]);
  const readPlace = () => companionPlace().then((read) => { place.current = read; return read; }, () => place.current);
  useEffect(() => { void readPlace(); }, []);
  const openLeadingSession = () => status.sessions[0] && void companionOpenSession(status.sessions[0].sessionId);
  // Right-click anywhere on it: the host's own menu, to the workbench or to
  // close the companion.
  const openMenu = (event: MouseEvent) => {
    event.preventDefault();
    void companionMenu(uiText.companion.menuOpen, uiText.companion.menuClose);
  };
  // The pet moves its window itself: a native drag region would swallow the
  // pointer events its hover needs, and it was the only thing people grabbed
  // (reported from use: "it cannot be dragged"). The pointer's distance from
  // where the drag began goes to the host at most once a frame, so no step's
  // rounding adds to the next.
  const drag = useRef<{ id: number; pointer: number; x: number; y: number; moved: boolean; dx: number; dy: number; sent: boolean; frame?: number }>(undefined);
  const drags = useRef(0);
  const [dragging, setDragging] = useState(false);
  const sendMove = () => {
    const current = drag.current;
    if (!current) return;
    current.frame = undefined;
    if (current.sent) return;
    current.sent = true;
    void companionDrag(current.id, current.dx, current.dy);
  };
  const beginDrag = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || (event.target as HTMLElement).closest("[data-companion-action]")) return;
    motion.current?.stop();
    samples.current = [];
    event.currentTarget.setPointerCapture?.(event.pointerId);
    drag.current = { id: ++drags.current, pointer: event.pointerId, x: event.screenX, y: event.screenY, moved: false, dx: 0, dy: 0, sent: true };
  };
  const followDrag = (event: PointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (!current || current.pointer !== event.pointerId) return;
    const dx = event.screenX - current.x;
    const dy = event.screenY - current.y;
    // A press that barely moves is a click, not a drag.
    if (!current.moved && Math.hypot(dx, dy) < 3) return;
    // Picked up, she puts her card away; what she says goes back over her
    // head, to be placed again where she is put down.
    if (!current.moved) { setDragging(true); setCardOpen(false); setLineBeside(undefined); }
    current.moved = true;
    current.dx = dx;
    current.dy = dy;
    current.sent = false;
    samples.current.push({ t: performance.now(), x: event.screenX, y: event.screenY });
    if (samples.current.length > 8) samples.current.shift();
    current.frame ??= requestAnimationFrame(sendMove);
  };
  // Thrown, she flies on and lands (companionMotion.ts). One flight at a
  // time; a drag stops it.
  const samples = useRef<DragSample[]>([]);
  const motion = useRef<{ alive: boolean; stop: () => void }>(undefined);
  const [landed, setLanded] = useState(false);
  const [wanderTick, setWanderTick] = useState(0);
  const animate = (step: (dt: number, place: CompanionPlace) => { dx: number; dy: number } | undefined, done?: () => void) => {
    motion.current?.stop();
    const run = { alive: true, stop: () => { run.alive = false; } };
    motion.current = run;
    void (async () => {
      let place = await companionNudge(0, 0);
      let last = performance.now();
      // The host moves whole pixels; what is left over is kept for the next step.
      const carry = { x: 0, y: 0 };
      while (run.alive && place) {
        await new Promise((resolve) => requestAnimationFrame(resolve));
        if (!run.alive) break;
        const at = performance.now();
        const next = step(Math.min(34, at - last), place);
        last = at;
        if (!next) {
          const dx = Math.round(carry.x);
          const dy = Math.round(carry.y);
          if (dx !== 0 || dy !== 0) await companionNudge(dx, dy);
          done?.();
          break;
        }
        carry.x += next.dx;
        carry.y += next.dy;
        const dx = Math.trunc(carry.x);
        const dy = Math.trunc(carry.y);
        carry.x -= dx;
        carry.y -= dy;
        if (dx !== 0 || dy !== 0) place = await companionNudge(dx, dy);
      }
      if (motion.current === run) motion.current = undefined;
    })();
  };
  const fly = (start: Flight) => {
    let flight = start;
    const began = performance.now();
    setFlying(true);
    animate((dt, place) => {
      const hit = collide(flight, place);
      if (hit.landed || performance.now() - began > LONGEST_FLIGHT_MS) return undefined;
      const next = flightStep(hit.flight, dt);
      flight = next.flight;
      return next;
    }, () => { setFlying(false); react("land"); setLanded(true); window.setTimeout(() => setLanded(false), 450); });
  };
  // Her walk: towards the side with more room, one round or two as far as it
  // lets her -- a round is her walk's hold, two strides, so one plays her
  // steps as the video has them and only a second repeats them (a one-stride round swung the same arm every second); none where not one
  // round fits. The window goes with her steps (`stepped`), and after the
  // last round she turns back.
  const strollAway = () => {
    void companionNudge(0, 0).then((place) => {
      if (!place) return;
      const room = walkPlan(place, Number.POSITIVE_INFINITY);
      const scene = room < 0 ? "walk-left" : "walk-right";
      const stride = clip.held?.[scene]?.stride;
      const scale = standing / clip.idle.hold.height;
      let rounds = 1 + Math.floor(Math.random() * 2);
      while (stride && rounds >= 1 && strideDistance(stride, rounds) * scale > Math.abs(room)) rounds -= 1;
      if (room === 0 || !stride || rounds < 1) { setWanderTick((tick) => tick + 1); return; }
      const plan = { rounds, began: false };
      strollPlan.current = plan;
      stepCarry.current = 0;
      setStroll(scene);
      // Her loop's round and its way out come first, then her turn; a turn
      // that never begins (no WebGL, a clip that failed) leaves her standing
      // rather than halfway to a walk.
      window.setTimeout(() => {
        if (strollPlan.current !== plan || plan.began) return;
        strollPlan.current = undefined;
        setStroll(undefined);
        setWanderTick((tick) => tick + 1);
      }, 8000);
    });
  };
  // Her walk's parts as they begin: a round is a hold; she is let turn back
  // during the last (the director finishes it first). Before her turn her
  // loop's round and its way out play on; anything else beginning after it
  // means the walk is over (what stops one before, a drag or the pointer,
  // stops her wandering, which lets the walk go).
  const partBegan = (playing: Playing) => {
    if (playing.scene === "wake") waking.current = undefined;
    const plan = strollPlan.current;
    if (!plan) return;
    if (playing.scene === "walk-left" || playing.scene === "walk-right") {
      plan.began = true;
      if (playing.part === "hold") plan.rounds -= 1;
      if (plan.rounds <= 0 && (playing.part === "enter" || playing.part === "hold")) setStroll(undefined);
      return;
    }
    if (!plan.began) return;
    strollPlan.current = undefined;
    setStroll(undefined);
    setWanderTick((tick) => tick + 1);
  };
  // Each frame she steps into carries the window her stride's length, the
  // way she faces: her planted foot stays put. She finishes her steps even
  // when the walk is let go; being picked up ends them at once.
  const stepped = (scene: HoldScene, pixels: number) => {
    stepCarry.current += scene === "walk-left" ? -pixels : pixels;
    const dx = Math.trunc(stepCarry.current);
    stepCarry.current -= dx;
    if (dx !== 0) void companionNudge(dx, 0);
  };
  useEffect(() => () => motion.current?.stop(), []);
  const clickTimer = useRef<number>(undefined);
  // A click opens and closes her card; a double click pokes her, the card
  // as it was (every card opened had poked her).
  // Synchord itself opens from the card, her menu and the tray.
  const petClicked = () => {
    if (clickTimer.current !== undefined) {
      window.clearTimeout(clickTimer.current);
      clickTimer.current = undefined;
      react("poke");
      return;
    }
    clickTimer.current = window.setTimeout(() => {
      clickTimer.current = undefined;
      setNow(Date.now());
      if (cardOpen) { setCardOpen(false); return; }
      // Its side is chosen where she stands as it opens.
      void readPlace().then((read) => {
        setSide(asideSide(read, herMiddle()));
        setCardOpen(true);
      });
    }, 260);
  };
  const lastWave = useRef(-Infinity);
  const enterPet = () => {
    setPetHovered(true);
    // A touch is the person at the computer, whatever the idle time read
    // half a minute ago says: she does not doze off again as the pointer leaves.
    setIdleSeconds(0);
    if (state !== "idle" || drag.current || cardOpen || Date.now() - lastWave.current < WAVE_EVERY_MS) return;
    lastWave.current = Date.now();
    react("wave");
  };
  const leavePet = () => setPetHovered(false);
  const endDrag = (event: PointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (!current || current.pointer !== event.pointerId) return;
    setFlying(false);
    if (current.frame !== undefined) cancelAnimationFrame(current.frame);
    sendMove();
    drag.current = undefined;
    setDragging(false);
    event.currentTarget.releasePointerCapture?.(event.pointerId);
  };

  // Clicks pass through what is not the companion: the air around a tall
  // video companion, and the window's empty corners, no longer cover what is
  // behind them. The host lets them through and still forwards the pointer's
  // moves, which is how the page sees it come back over her or her labels.
  const video = useRef<CompanionVideoHandle>(null);
  useEffect(() => {
    if (!electronHost) return undefined;
    let through: boolean | undefined;
    let frame: number | undefined;
    let pointer: { x: number; y: number } | undefined;
    const over = ({ x, y }: { x: number; y: number }) => {
      const target = document.elementFromPoint(x, y);
      if (target?.closest(".companion-status-pill, .companion-alert, .companion-caption, .companion-bubble, .companion-card, .companion-badges")) return true;
      if (!target?.closest(".companion-pet")) return false;
      return video.current?.opaqueAt(x, y) ?? true;
    };
    const decide = () => {
      frame = undefined;
      // A drag keeps the window's clicks until it ends, wherever it goes.
      if (!pointer || drag.current) return;
      const next = !over(pointer);
      if (next === through) return;
      through = next;
      // Said on the page too, so an acceptance run can read what was decided.
      document.documentElement.dataset.pointerThrough = String(next);
      void companionPointerThrough(next);
    };
    const move = (event: globalThis.PointerEvent) => {
      pointer = { x: event.clientX, y: event.clientY };
      frame ??= requestAnimationFrame(decide);
    };
    document.addEventListener("pointermove", move);
    return () => {
      document.removeEventListener("pointermove", move);
      if (frame !== undefined) cancelAnimationFrame(frame);
    };
  }, [electronHost]);

  useEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const update = (event: MediaQueryListEvent) => setSystemDark(event.matches);
    setSystemDark(media.matches);
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);

  useEffect(() => {
    const media = window.matchMedia("(prefers-reduced-motion: reduce)");
    const update = (event: MediaQueryListEvent) => setReducedMotion(event.matches);
    setReducedMotion(media.matches);
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);

  useEffect(() => {
    let stop: (() => void) | undefined;
    let disposed = false;
    let placeTimer: number | undefined;
    void listenCompanionMoved(() => {
      // Where she stands is read again once she has stopped moving.
      if (placeTimer !== undefined) window.clearTimeout(placeTimer);
      placeTimer = window.setTimeout(() => void readPlace().then(() => setPlaceTick((tick) => tick + 1)), 300);
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    });
    return () => {
      disposed = true;
      stop?.();
      if (placeTimer !== undefined) window.clearTimeout(placeTimer);
    };
  // eslint-disable-next-line react-hooks/exhaustive-deps -- `readPlace` only writes a ref
  }, []);

  useEffect(() => {
    const resolvedTheme = settings.theme === "system" ? (systemDark ? "dark" : "light") : settings.theme;
    document.documentElement.lang = settings.locale;
    document.documentElement.dataset.theme = resolvedTheme;
    applySkinPalette(skinById(settings.activeSkinId).palettes[resolvedTheme]);
  }, [settings, systemDark]);

  useEffect(() => {
    const refresh = () => {
      setSettings(readDesktopSettings());
      const next = readCompanionBehavior();
      setBehavior((current) => JSON.stringify(current) === JSON.stringify(next) ? current : next);
    };
    window.addEventListener("storage", refresh);
    const timer = window.setInterval(refresh, 1000);
    return () => { window.removeEventListener("storage", refresh); window.clearInterval(timer); };
  }, []);

  useEffect(() => {
    let stop: (() => void) | undefined;
    let disposed = false;
    void getMachineStatus().then((nextStatus) => {
      if (!disposed) setStatus(nextStatus);
    });
    void listenCompanionStatus((nextStatus) => {
      if (!disposed) setStatus(nextStatus);
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  // What changed since the status before says a line; the most pressing
  // when several change at once.
  useEffect(() => {
    // Nothing is said of the stand-in before the host's first status.
    if (status === EMPTY_MACHINE_STATUS) return;
    const at = Date.now();
    const { tracked: next, bubbles } = trackSessions(tracked.current, status.sessions, at);
    tracked.current = next;
    const allowances = trackAllowances(allowancesSaid.current, status.allowances ?? [], at);
    allowancesSaid.current = allowances.said;
    // Kept quiet, or quiet at night, it still says what waits for the person.
    const { bubbles: speaks, quietNight } = behaviorRef.current;
    const first = [...bubbles, ...allowances.bubbles]
      .filter((item) => item.kind === "approval" || (speaks && !(quietNight && isQuietHour(at))))
      .sort((a, b) => BUBBLE_ORDER[a.kind] - BUBBLE_ORDER[b.kind])[0];
    if (first) setBubble(first);
    // A task done or failed is shown by her too, after changing back where
    // she had changed (the person's prompts: 变回, then 完成 or 出错).
    const ended = bubbles.find((item) => item.kind === "error") ?? bubbles.find((item) => item.kind === "completed");
    if (ended) react(ended.kind === "error" ? "error" : "completed");
    // A line with no clip of its own she says.
    else if (first?.kind === "allowance") react("talk");
  }, [status]);
  // Changed into her Agent form once a task has run CHANGE_AFTER_MS, to its
  // end, through its approvals; after the tracking
  // above, which this reads.
  const [changed, setChanged] = useState(false);
  useEffect(() => {
    const since = workingSince(tracked.current);
    if (since === undefined) { setChanged(false); return undefined; }
    const wait = since + CHANGE_AFTER_MS - Date.now();
    if (wait <= 0) { setChanged(true); return undefined; }
    setChanged(false);
    const timer = window.setTimeout(() => setChanged(true), wait);
    return () => window.clearTimeout(timer);
  }, [status]);
  // A wait is said for as long as it lasts; the rest for a few seconds,
  // counted from when it was said: a status comes several times a second
  // while an Agent works, and restarting the count on each kept a used-up
  // allowance over her head for good (reported from use).
  useEffect(() => {
    if (!bubble || bubble.kind === "approval") return undefined;
    const timer = window.setTimeout(() => setBubble((current) => current?.id === bubble.id ? undefined : current), 8000);
    return () => window.clearTimeout(timer);
  }, [bubble]);
  useEffect(() => {
    if (bubble?.kind === "approval" && status.sessions.find((session) => session.sessionId === bubble.sessionId)?.state !== "approval") setBubble(undefined);
  }, [bubble, status]);
  // Out of a doze: back at the computer, she
  // stretches; roused by a touch, a line or an Agent set to work, she wakes,
  // and what roused her follows. Both after the doze's own way out.
  const dozedSince = useRef<number>(undefined);
  useEffect(() => {
    if (dozing) { dozedSince.current ??= Date.now(); waking.current = undefined; return; }
    const since = dozedSince.current;
    if (since === undefined) return;
    dozedSince.current = undefined;
    if (!(petHovered || cardOpen || dropping || bubble || working.length > 0)) { react("stretch"); return; }
    if (!clip.once?.wake) return;
    // What was asked as she was roused has not played: it follows her waking.
    const asked = reaction && reaction.scene !== "wake" && reaction.at >= since && Date.now() - reaction.at <= REACTION_FRESH_MS ? reaction.scene : undefined;
    reactions.current += 1;
    const wake: Reaction = { scene: "wake", id: reactions.current, at: Date.now(), ...(asked ? { then: asked } : {}) };
    waking.current = asked ? undefined : wake;
    setReaction(wake);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- what roused her is read as the doze ends
  }, [dozing]);
  // How long the computer has been left, for dozing, and the card's clock.
  useEffect(() => {
    if (!electronHost) return undefined;
    let live = true;
    const read = () => void systemIdleSeconds().then((seconds) => { if (live) { setIdleSeconds(seconds); setNow(Date.now()); } });
    read();
    const timer = window.setInterval(read, 30_000);
    return () => { live = false; window.clearInterval(timer); };
  }, [electronHost]);
  // A file let go beside the pet is not opened in its window.
  useEffect(() => {
    const refuse = (event: globalThis.DragEvent) => {
      if ((event.target as Element | null)?.closest?.(".companion-shell")) return;
      event.preventDefault();
      if (event.dataTransfer) event.dataTransfer.dropEffect = "none";
    };
    document.addEventListener("dragover", refuse);
    document.addEventListener("drop", refuse);
    return () => {
      document.removeEventListener("dragover", refuse);
      document.removeEventListener("drop", refuse);
    };
  }, []);
  useEffect(() => {
    if (!cardOpen) return undefined;
    const close = (event: KeyboardEvent) => { if (event.key === "Escape") setCardOpen(false); };
    document.addEventListener("keydown", close);
    return () => document.removeEventListener("keydown", close);
  }, [cardOpen]);
  // Left alone she walks a little now and then (strollAway); anything that
  // wants her, or an Agent at work, keeps her where she is.
  const canWander = electronHost && behavior.wander && moving && Boolean(clip.held?.["walk-left"]?.stride && clip.held["walk-right"]?.stride) && !dozing && !petHovered && !cardOpen && !bubble && working.length === 0 && !dragging && !reducedMotion;
  useEffect(() => {
    if (!canWander) {
      strollPlan.current = undefined;
      setStroll(undefined);
      return undefined;
    }
    const timer = window.setTimeout(strollAway, 40_000 + Math.random() * 50_000);
    return () => window.clearTimeout(timer);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- `strollAway` is this render's; the timer only needs to be renewed
  }, [canWander, wanderTick]);
  const openFromCompanion = (sessionId: string) => {
    setCardOpen(false);
    setBubble(undefined);
    void companionOpenSession(sessionId);
  };
  const minutesIn = (sessionId: string) => Math.max(0, Math.floor((now - (tracked.current.get(sessionId)?.since ?? now)) / 60_000));
  // Answered and replied to from here when the person allows it; the
  // workbench decides either (companionRequests.ts, App).
  const approvalFor = (sessionId: string | undefined) => status.approvals?.find((approval) => approval.sessionId === sessionId);
  const answer = (approval: MachineApproval, optionId: string) => void companionAnswerApproval(approval.sessionId, approval.approvalId, optionId);
  const sendReply = (sessionId: string) => {
    const text = replyText.trim();
    if (!text) return;
    // A command needs the composer's menus; the line stays, and says why.
    if (/^[/$]/.test(text)) {
      setReplyNote(uiText.companion.replyCommand);
      return;
    }
    setReplyText("");
    setReplying(undefined);
    setSent(sessionId);
    void companionReply(sessionId, text.slice(0, COMPANION_REPLY_LIMIT));
    react("talk");
  };
  useEffect(() => {
    if (!sent) return undefined;
    const timer = window.setTimeout(() => setSent(undefined), 2500);
    return () => window.clearTimeout(timer);
  }, [sent]);
  const choices = (approval: MachineApproval) => <div className="companion-approval">
    {approval.detail && <code title={approval.detail}>{approval.detail}</code>}
    {behavior.actions && approval.simple
      ? <div className="companion-approval-options">{approval.options.map((option, index) => <button data-first={index === 0 || undefined} key={option.optionId} onClick={() => answer(approval, option.optionId)} type="button">{approvalOptionLabel(settings.locale, option.label)}</button>)}</div>
      : <button className="companion-approval-open" onClick={() => openFromCompanion(approval.sessionId)} type="button">{uiText.companion.seeInSynchord}</button>}
  </div>;
  // Files dropped on it go to a conversation's composer, unsent (the
  // composer's own limits; what is over them is said, not dropped silently).
  const dragHasFiles = (event: DragEvent) => Array.from(event.dataTransfer?.types ?? []).includes("Files");
  const dropFiles = async (list: FileList) => {
    const all = Array.from(list);
    const taken = all.slice(0, COMPANION_DROP_LIMITS.files).filter((file) => file.size <= COMPANION_DROP_LIMITS.bytes);
    // What she cannot take she says, with no clip of its own.
    react(taken.length > 0 ? "catch" : "talk");
    if (taken.length < all.length) setBubble({ id: `drop:${Date.now()}`, kind: "note", displayName: uiText.companion.dropSkipped(all.length - taken.length), title: "" });
    if (taken.length === 0) return;
    try {
      const files: CompanionDroppedFile[] = await Promise.all(taken.map(async (file) => ({ name: file.name, type: file.type, lastModified: file.lastModified, bytes: await readBytes(file) })));
      void companionDropFiles(status.sessions[0]?.sessionId, files);
    } catch {
      setBubble({ id: `drop:${Date.now()}`, kind: "note", displayName: uiText.companion.dropSkipped(taken.length), title: "" });
    }
  };
  const saying = (item: CompanionBubble) => item.kind === "approval" ? uiText.companion.saysApproval(item.displayName)
    : item.kind === "error" ? uiText.companion.saysError(item.displayName)
    : item.kind === "allowance" ? uiText.companion.saysAllowance(item.displayName, item.usedPercent ?? 0)
    : item.kind === "note" ? item.displayName
    : uiText.companion.saysCompleted(item.displayName, item.workedMinutes);
  const bubbleApproval = bubble?.kind === "approval" ? approvalFor(bubble.sessionId) : undefined;
  const loopScene: LoopScene = shownState === "thinking" ? "thinking" : shownState === "tool" ? "working" : shownState === "approval" ? "approval" : "idle";
  // In her Agent form she stays so while carried: the change is not undone by a drag.
  const heldScene: HoldScene | undefined = changed && clip.held?.agent ? "agent" : dragging || flying ? "lifted" : stroll ?? (dozing ? "doze" : undefined);
  const clipWanted = useMemo<Wanted>(() => ({ base: loopScene, held: heldScene, reaction }), [loopScene, heldScene, reaction]);
  const today = status.today ?? [];

  const card = cardOpen && <div aria-label={uiText.companion.cardTitle} className="companion-card" role="group">
    <strong className="companion-card-title">{uiText.companion.cardTitle}</strong>
    {status.sessions.length > 0 ? <ul>{status.sessions.map((session) => {
      const approval = session.state === "approval" ? approvalFor(session.sessionId) : undefined;
      return <li key={session.sessionId}>
        <button className="companion-card-row" onClick={() => openFromCompanion(session.sessionId)} type="button">
          <i aria-hidden="true" className="companion-dot" data-agent={session.agent} data-state={session.state} />
          <span><strong>{session.title}</strong><small>{session.displayName} · {uiText.companion[session.state]} · {uiText.companion.elapsed(minutesIn(session.sessionId))}</small></span>
        </button>
        {approval && choices(approval)}
        {behavior.actions && (replying === session.sessionId
          ? <form className="companion-reply" onSubmit={(event) => { event.preventDefault(); sendReply(session.sessionId); }}>
            <input aria-label={uiText.companion.replyTo(session.displayName)} autoFocus maxLength={COMPANION_REPLY_LIMIT} onChange={(event) => { setReplyText(event.target.value); setReplyNote(undefined); }}
              onKeyDown={(event) => { if (event.key === "Escape") { event.stopPropagation(); setReplying(undefined); } }} placeholder={uiText.companion.replyTo(session.displayName)} value={replyText} />
            {replyNote && <small role="status">{replyNote}</small>}
          </form>
          : <button className="companion-reply-open" disabled={sent === session.sessionId} onClick={() => { setReplying(session.sessionId); setReplyText(""); }} type="button">{sent === session.sessionId ? uiText.companion.replySent : uiText.companion.reply}</button>)}
      </li>;
    })}</ul> : <p>{uiText.companion.cardNone}</p>}
    {(status.allowances ?? []).filter((allowance) => allowance.usedPercent >= 80).map((allowance) => <p className="companion-allowance" key={allowance.agent}>{uiText.companion.allowanceLine(allowance.displayName, allowance.label, allowance.usedPercent)}</p>)}
    {/* Today's tokens by each Agent's own records, a row each, the sum by
        the title where there are several (plain
        words read as an afterthought); "+" where some could not be read. */}
    {today.length > 0 && <section aria-label={uiText.companion.todayTitle} className="companion-today">
      <header><strong className="companion-card-title">{uiText.companion.todayTitle}</strong>
        {today.length > 1 && <small>{uiText.companion.todayTotal(`${compactTokens(settings.locale, today.reduce((sum, usage) => sum + usage.tokens, 0))}${today.some((usage) => usage.partial) ? "+" : ""}`)}</small>}</header>
      {today.map((usage) => <div className="companion-today-row" key={usage.agent} title={uiText.companion.todayFull(usage.displayName, fullTokens(settings.locale, usage.tokens), usage.partial)}>
        <i aria-hidden="true" className="companion-dot" data-agent={usage.agent} />
        <span>{usage.displayName}</span>
        <b>{compactTokens(settings.locale, usage.tokens)}{usage.partial ? "+" : ""}</b>
      </div>)}
    </section>}
    <button className="companion-card-open" onClick={() => { setCardOpen(false); void companionShowWorkbench(); }} type="button">{uiText.companion.cardOpen}</button>
  </div>;
  const line = bubble && <div className="companion-bubble" data-kind={bubble.kind}>
    <button className="companion-bubble-main" onClick={() => { if (bubble.sessionId) openFromCompanion(bubble.sessionId); else { setBubble(undefined); void companionShowWorkbench(); } }} type="button">
      <strong>{saying(bubble)}</strong>
      {bubble.title && <small>{bubble.title}</small>}
    </button>
    {bubbleApproval && choices(bubbleApproval)}
  </div>;

  // `data-kind` names her for the styles: every companion is a video one now.
  const labels = (
    <div className="companion-shell" data-dozing={dozing || undefined} data-dropping={dropping || undefined} data-electron={electronHost || undefined} data-landed={landed || undefined}
      onDragLeave={(event) => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDropping(false); }}
      onDragOver={(event) => { if (!dragHasFiles(event)) return; event.preventDefault(); event.dataTransfer.dropEffect = "copy"; setDropping(true); setIdleSeconds(0); }}
      onDrop={(event) => { event.preventDefault(); setDropping(false); if (event.dataTransfer.files.length > 0) void dropFiles(event.dataTransfer.files); }} data-kind="clip" data-pet={settings.companionPet} data-state={state} onContextMenu={openMenu} ref={shell}>
      <div className="companion-overlay">
        {!besideNow && line}
      </div>
      <div className="companion-drag" title={uiText.companion.dragWindow}>
        <span className="companion-status-pill">{STATE_GLYPH[state]} {uiText.companion[state]}</span>
        {status.pendingApprovals > 0 && <span className="companion-alert">{status.pendingApprovals}</span>}
        {/* A dot for each Agent at work, in its colour; a waiting one pulses. */}
        {working.length > 0 && <span aria-hidden="true" className="companion-badges">{working.map((session) => <i className="companion-dot" data-agent={session.agent} data-state={session.state} key={session.sessionId} title={`${session.displayName} · ${uiText.companion[session.state]}`} />)}</span>}
      </div>
      <div className="companion-pet" data-dragging={dragging || undefined} onLostPointerCapture={endDrag} onPointerCancel={endDrag} onPointerDown={beginDrag} onPointerEnter={enterPet} onPointerLeave={leavePet} onPointerMove={followDrag} onPointerUp={(event) => {
          const current = drag.current?.pointer === event.pointerId ? drag.current : undefined;
          // Held still before letting go, it is put down rather than thrown.
          const at = performance.now();
          const thrown = current?.moved ? releaseVelocity([...samples.current, { t: at, x: event.screenX, y: event.screenY }], at) : undefined;
          endDrag(event);
          if (current && !current.moved) petClicked();
          else if (thrown && isThrow(thrown) && !reducedMotion) fly(thrown);
        }} title={dozing ? uiText.companion.dozing : uiText.companion.dragWindow}>
        <CompanionVideo companion={clip} height={standing} key={pet} onPart={partBegan} onStep={stepped} reducedMotion={reducedMotion || !moving || (dozing && !clip.held?.doze)} ref={video} wanted={clipWanted} />
        {dozing && <span aria-hidden="true" className="companion-zzz">Zzz</span>}
        {dropping && <span className="companion-drop-hint">{uiText.companion.dropHint}</span>}
      </div>
      <button className="companion-caption" data-companion-action="true" disabled={!status.sessions[0]} onClick={openLeadingSession} title={status.sessions[0] ? uiText.companion.openSession : uiText.companion.noLive} type="button">
        <strong>{status.sessions[0]?.title ?? uiText.companion.title}</strong>
        <small>{status.sessions[0] ? `${status.sessions[0].displayName} · ${uiText.companion[state]}` : `${uiText.companion[status.connection]} · ${uiText.companion.liveCount(status.liveCount)}`}</small>
      </button>
    </div>
  );
  // She stands in a row with what is beside her (styles.css).
  return (
    <div className="companion-stage" data-side={asideKind ? side : undefined} ref={stage}>
      {asideKind && <div className="companion-aside" data-kind={asideKind} data-tone={asideKind === "line" ? bubble?.kind : undefined} ref={aside}>
        <i aria-hidden="true" className="companion-tail" />
        {asideKind === "card" ? card : line}
      </div>}
      {labels}
    </div>
  );
}
