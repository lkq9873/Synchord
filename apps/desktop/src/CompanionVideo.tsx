import { useEffect, useImperativeHandle, useRef, useState, type Ref } from "react";

import { direct, type Playing, type Wanted } from "./clipDirector";
import { playStackedClip, type ClipPlayback } from "./clipPlayer";
import { clipWidth, strideSteps, type ClipCompanion, type HoldScene } from "./companionClips";

/** What the companion window asks of her: whether she, not the space around her, is under a point. */
export interface CompanionVideoHandle {
  opaqueAt(clientX: number, clientY: number): boolean;
}

/** How near her, in CSS pixels, still counts as on her: a strand of hair is hard to hit exactly. */
const REACH = 4;
/** An alpha this solid or more is her; less is the air around her. */
const SOLID = 0.1;

interface StillMask {
  src: string;
  width: number;
  height: number;
  alpha: Uint8ClampedArray;
}

/** The still's alpha at the size it is shown, or undefined before it has loaded. */
function stillMask(image: HTMLImageElement, width: number, height: number): StillMask | undefined {
  if (!image.complete || !image.naturalWidth || width < 1 || height < 1) return undefined;
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) return undefined;
  context.drawImage(image, 0, 0, width, height);
  const pixels = context.getImageData(0, 0, width, height).data;
  const alpha = new Uint8ClampedArray(width * height);
  for (let index = 0; index < alpha.length; index += 1) alpha[index] = pixels[index * 4 + 3];
  return { src: image.currentSrc || image.src, width, height, alpha };
}

function maskAround(mask: StillMask, x: number, y: number, radius: number): number {
  let most = 0;
  for (let row = Math.max(0, Math.round(y - radius)); row <= Math.min(mask.height - 1, Math.round(y + radius)); row += 1) {
    for (let column = Math.max(0, Math.round(x - radius)); column <= Math.min(mask.width - 1, Math.round(x + radius)); column += 1) {
      most = Math.max(most, mask.alpha[row * mask.width + column]);
    }
  }
  return most / 255;
}

/**
 * A video companion, `height` pixels tall, playing what the moment wants
 * (`wanted`: her state's loop, a reaction, a moment held; clipDirector.ts).
 * Her still shows until a clip's first frame is drawn over the same place,
 * and stays with reduced motion, without WebGL, or when a clip cannot play.
 * `onPart` hears each part begin; `onStep`, while she walks, how far each
 * frame drawn carries her, in pixels at her height (her stride, measured on
 * the clip): the window moves with the frames she is drawn in, so her
 * planted foot stays where it is on the desktop. `from` is the part she
 * begins with instead of her loop's hold, for one moment shown alone
 * (clipDirector.ts's `beginning`).
 */
export function CompanionVideo({ companion, height, reducedMotion, wanted, from, onPart, onStep, ref }: { companion: ClipCompanion; height: number; reducedMotion: boolean; wanted: Wanted; from?: Playing; onPart?: (playing: Playing) => void; onStep?: (scene: HoldScene, pixels: number) => void; ref?: Ref<CompanionVideoHandle> }) {
  const frame = useRef<HTMLSpanElement>(null);
  const still = useRef<HTMLImageElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const playback = useRef<ClipPlayback | undefined>(undefined);
  const mask = useRef<StillMask | undefined>(undefined);
  const [playing, setPlaying] = useState(false);
  // What plays: asked again when the moment changes and when a part has
  // ended (each plays once; a hold's next round is a part). The last frame stays drawn until the
  // next one's first replaces it, so the still is not seen between them.
  const [scene, setScene] = useState<Playing>(() => from ?? direct(companion, undefined, wanted, false, 0, Date.now()).playing);
  const played = useRef(0);
  const sceneRef = useRef(scene);
  sceneRef.current = scene;
  const wantedRef = useRef(wanted);
  wantedRef.current = wanted;
  const listeners = useRef({ onPart, onStep, height });
  listeners.current = { onPart, onStep, height };
  const decide = (ended: boolean) => {
    const next = direct(companion, sceneRef.current, wantedRef.current, ended, played.current, Date.now());
    played.current = next.played;
    if (next.playing === sceneRef.current) return;
    listeners.current.onPart?.(next.playing);
    setScene(next.playing);
  };
  // eslint-disable-next-line react-hooks/exhaustive-deps -- asked when the moment changes, read through refs
  useEffect(() => { decide(false); }, [companion, wanted.base, wanted.held, wanted.reaction?.id]);

  useEffect(() => {
    const surface = canvas.current;
    if (reducedMotion || !surface) { setPlaying(false); return undefined; }
    // A walk's frames as they are drawn: each one she steps into carries her.
    const part = scene.part;
    const stride = part === "enter" || part === "hold" || part === "exit" ? companion.held?.[scene.scene as HoldScene]?.stride : undefined;
    let last = -1;
    const onDrawn = stride && ((mediaTime: number) => {
      const frame = Math.round(mediaTime * stride.fps);
      if (frame <= last) return;
      const steps = strideSteps(stride, part as "enter" | "hold" | "exit", last, frame);
      last = frame;
      if (steps > 0) listeners.current.onStep?.(scene.scene as HoldScene, steps * stride.perFrame * listeners.current.height / scene.clip.height);
    });
    const started = playStackedClip(surface, scene.clip, () => setPlaying(true), () => setPlaying(false), { loop: false, onEnded: () => decide(true), onDrawn });
    playback.current = started;
    return () => {
      started?.stop();
      playback.current = undefined;
    };
  // eslint-disable-next-line react-hooks/exhaustive-deps -- `decide` reads through refs
  }, [scene, reducedMotion]);

  // From the frame on screen while the clip plays, otherwise from the still.
  // Where neither can be read, all of her box counts as her.
  useImperativeHandle(ref, () => ({
    opaqueAt(clientX, clientY) {
      const box = frame.current?.getBoundingClientRect();
      if (!box || box.width === 0) return false;
      const x = clientX - box.left;
      const y = clientY - box.top;
      if (x < -REACH || y < -REACH || x > box.width + REACH || y > box.height + REACH) return false;
      const live = playback.current;
      if (playing && live) return live.alphaAround(x, y, REACH) >= SOLID;
      const image = still.current;
      const width = Math.round(box.width);
      const shown = Math.round(box.height);
      if (image && (mask.current?.src !== (image.currentSrc || image.src) || mask.current.width !== width || mask.current.height !== shown)) mask.current = stillMask(image, width, shown);
      return mask.current ? maskAround(mask.current, x, y, REACH) >= SOLID : true;
    },
  }), [playing]);

  return (
    // What plays is said on the element, for the acceptance runs that watch her.
    <span aria-hidden="true" className="companion-video" data-part={scene.part} data-playing={playing || undefined} data-scene={scene.scene} ref={frame} style={{ width: clipWidth(companion.idle.hold, height), height }}>
      <img alt="" draggable={false} ref={still} src={companion.still} />
      <canvas ref={canvas} />
    </span>
  );
}
