import { useEffect, useId, useRef, useState } from "react";

import type { Playing } from "./clipDirector";
import { CLIP_COMPANIONS, isClipPet, type ClipCompanion } from "./companionClips";
import { COMPANION_MOVES, movePlan, partBegun, type CompanionMove } from "./companionMoves";
import { megabytes, useCompanionPack, wholeMegabytes } from "./companionPack";
import { isPackPet } from "./companionPacks";
import { CompanionPackControls } from "./CompanionPackControls";
import { COMPANION_PROFILES, profileOfPet, type CompanionProfile } from "./companionProfiles";
import { CompanionVideo } from "./CompanionVideo";
import type { CompanionPackStatus } from "./desktopHostContract";
import type { CompanionPet, CompanionPickerId } from "./desktopSettings";
import { useLocale, useUiText } from "./locale";

/** Her picture's box less its padding (styles.css, `.pet-stage-art`): how tall an action plays in it. */
const FIGURE_HEIGHT = 284;
/** A part that has not ended by then is not playing (no WebGL, a clip that cannot load): her picture comes back. */
const STALLED_MS = 12_000;
/** The rows whose line is a sentence in every language, each across the table; the other six go two by two. */
const WIDE: ReadonlySet<CompanionMove> = new Set(["agent", "doze"]);

/**
 * Settings → Companion's picker: everyone's
 * bust in a row, in the order dragged into, her name and what she is to this
 * computer under each; below, the one looked at large, everyday or focused by
 * a switch, beside her name, whose she is, the way to choose or fetch her,
 * and what she does, each row played on her picture once her clips are here.
 */
export function CompanionPicker({ order, chosen, onChoose, onReorder }: {
  order: readonly CompanionPickerId[];
  /** Who is worn. */
  chosen: CompanionPet;
  onChoose: (pet: CompanionPet) => void;
  onReorder: (order: CompanionPickerId[]) => void;
}) {
  const copy = useUiText().customization;
  // Whom the stage shows: the one worn until another is pressed.
  const [viewing, setViewing] = useState<CompanionPickerId>();
  const [dragging, setDragging] = useState<CompanionPickerId>();
  const shownId = viewing ?? profileOfPet(chosen)?.id ?? "synchord";
  const shown = COMPANION_PROFILES.find((profile) => profile.id === shownId);
  const profiles = order.flatMap((id) => COMPANION_PROFILES.filter((profile) => profile.id === id));
  /** The one dragged, moved to where she is over. */
  const moveTo = (id: CompanionPickerId, to: number) => {
    const next = order.filter((entry) => entry !== id);
    next.splice(to, 0, id);
    onReorder(next);
  };
  return <div className="pet-picker">
    <ol className="pet-thumbs">
      {profiles.map((profile, index) => <PetThumb
        chosen={profile.pet !== undefined && profile.pet === chosen}
        dragging={dragging === profile.id}
        key={profile.id}
        onDragEnd={() => setDragging(undefined)}
        onDragOver={() => { if (dragging && dragging !== profile.id) moveTo(dragging, index); }}
        onDragStart={() => setDragging(profile.id)}
        onView={() => setViewing(profile.id)}
        profile={profile}
        shown={profile.id === shownId}
      />)}
    </ol>
    {/* Each one opens on her everyday look, nothing playing. */}
    {shown && <PetStage chosen={shown.pet !== undefined && shown.pet === chosen} key={shown.id} onChoose={onChoose} profile={shown} />}
    <p className="settings-explainer">{copy.petDragHint}</p>
  </div>;
}

/** What she is to this computer, under her bust. */
export type ThumbStatus =
  | { kind: "later" }
  | { kind: "downloading"; got: number; total: number; share: number }
  | { kind: "in-use" }
  | { kind: "built-in" }
  | { kind: "ready" }
  | { kind: "absent"; size: string }
  | { kind: "unknown" };

/**
 * One downloading says how far, worn or not (choosing her starts it); the one
 * worn says so; then built in, downloaded, or what the download weighs. Nothing is said of a set until the host has said.
 */
export function thumbStatus(profile: CompanionProfile, chosen: boolean, pack: CompanionPackStatus | undefined): ThumbStatus {
  const pet = profile.pet;
  if (!pet) return { kind: "later" };
  if (pack?.state === "downloading") {
    return { kind: "downloading", got: Math.round(pack.received / 1e6), total: wholeMegabytes(pack.bytes), share: pack.bytes > 0 ? Math.min(1, pack.received / pack.bytes) : 0 };
  }
  if (chosen) return { kind: "in-use" };
  if (!isPackPet(pet)) return { kind: "built-in" };
  if (!pack) return { kind: "unknown" };
  return pack.state === "ready" ? { kind: "ready" } : { kind: "absent", size: megabytes(pack.bytes) };
}

function PetThumb({ profile, chosen, shown, dragging, onView, onDragStart, onDragOver, onDragEnd }: {
  profile: CompanionProfile;
  chosen: boolean;
  shown: boolean;
  dragging: boolean;
  onView: () => void;
  onDragStart: () => void;
  onDragOver: () => void;
  onDragEnd: () => void;
}) {
  const locale = useLocale();
  const copy = useUiText().customization;
  const pack = useCompanionPack(profile.pet ?? "");
  const status = thumbStatus(profile, chosen, pack);
  const line = status.kind === "downloading"
    ? <span className="pet-thumb-status is-progress">
      <span>{copy.petCell.downloading(status.got, status.total)}</span>
      {/* Grey, not the browser's blue; the figures are said beside it. */}
      <span aria-hidden="true" className="pet-thumb-bar"><i style={{ width: `${Math.round(status.share * 100)}%` }} /></span>
    </span>
    : <span className={`pet-thumb-status${status.kind === "in-use" ? " is-strong" : ""}`}>
      {status.kind === "in-use" ? copy.petInUse
        : status.kind === "built-in" ? copy.petCell.builtIn
        : status.kind === "ready" ? copy.petCell.ready
        : status.kind === "absent" ? copy.petCell.absent(status.size)
        : status.kind === "later" ? copy.petLater
        : " "}
    </span>;
  return <li
    className={`pet-thumb${dragging ? " is-dragging" : ""}`}
    data-status={status.kind}
    draggable
    onDragEnd={onDragEnd}
    onDragOver={(event) => { event.preventDefault(); onDragOver(); }}
    onDragStart={onDragStart}
  >
    <button aria-pressed={shown} onClick={onView} type="button">
      {/* A rounded square, the app's radius. */}
      <span className="pet-avatar"><img alt="" draggable={false} src={profile.avatar} /></span>
      <span className="pet-thumb-name">{profile.name[locale]}</span>
      {line}
    </button>
  </li>;
}

/** The one looked at: her picture and its switch, who she is, how she is had, what she does. */
function PetStage({ profile, chosen, onChoose }: { profile: CompanionProfile; chosen: boolean; onChoose: (pet: CompanionPet) => void }) {
  const locale = useLocale();
  const copy = useUiText().customization;
  const pet = profile.pet;
  const pack = useCompanionPack(pet ?? "");
  const [focused, setFocused] = useState(false);
  // The action playing on her picture; each press plays it anew.
  const [playing, setPlaying] = useState<{ move: CompanionMove; press: number }>();
  const companion = pet && isClipPet(pet) ? CLIP_COMPANIONS[pet] : undefined;
  // Her clips are on this computer: the installer's, or her set downloaded.
  const here = companion !== undefined && pet !== undefined && (!isPackPet(pet) || pack?.state === "ready");
  // A set deleted while a row plays takes the row with it.
  useEffect(() => { if (!here) setPlaying(undefined); }, [here]);
  const heading = useId();
  const name = profile.name[locale];
  const look = (next: boolean) => {
    setPlaying(undefined);
    setFocused(next);
  };
  const play = (move: CompanionMove) => setPlaying((now) => now?.move === move ? undefined : { move, press: (now?.press ?? 0) + 1 });
  return <div className="pet-stage">
    <div className="pet-stage-figure">
      <div className="pet-stage-art">
        {playing && companion
          ? <MovePreview companion={companion} key={playing.press} move={playing.move} onEnd={() => setPlaying((now) => now?.press === playing.press ? undefined : now)} />
          : <img alt="" draggable={false} src={focused && profile.agentArt ? profile.agentArt : profile.art} />}
      </div>
      {profile.agentArt && <div aria-label={copy.petForms} className="pet-form-switch" role="group">
        <button aria-pressed={!focused} onClick={() => look(false)} type="button">{copy.petFormPlain}</button>
        <button aria-pressed={focused} onClick={() => look(true)} type="button">{copy.petFormAgent}</button>
      </div>}
    </div>
    <div className="pet-stage-side">
      <div className="pet-stage-about">
        <div className="pet-stage-head">
          <p className="pet-stage-name"><strong>{name}</strong></p>
          {/* Also while her set downloads: choosing her started it. */}
          {chosen && <span className="pet-tag">{copy.petInUse}</span>}
        </div>
        <p className="pet-stage-text">{profile.line[locale]}</p>
        {pet && isPackPet(pet) ? <CompanionPackControls chosen={chosen} key={pet} name={name} onChoose={() => onChoose(pet)} pet={pet} />
          : pet ? <div className="pet-pack">
            <button className="button secondary compact" disabled={chosen} onClick={() => onChoose(pet)} type="button">{chosen ? copy.selected : copy.select}</button>
            <small className="pet-pack-line">{copy.petBuiltIn}</small>
          </div>
          : <span className="pet-later">{copy.petLater}</span>}
      </div>
      <section aria-labelledby={heading} className="pet-moves">
        <h5 id={heading}>{copy.petMoves}</h5>
        <ul>
          {COMPANION_MOVES.map((move) => {
            const playable = here && companion !== undefined && movePlan(companion, move) !== undefined;
            return <li className={WIDE.has(move) ? "is-wide" : undefined} key={move}>
              <button aria-pressed={playable ? playing?.move === move : undefined} disabled={!playable} onClick={() => play(move)} type="button">
                <span className="pet-move-name">{copy.petMoveNames[move]}</span>
                <span className="pet-move-when">{move === "agent" ? profile.longTask[locale] : copy.petMoveWhen[move]}</span>
              </button>
            </li>;
          })}
        </ul>
        {/* Read only until her clips are here. */}
        {pet && !here && <p className="pet-moves-note">{copy.petMovesNote}</p>}
      </section>
    </div>
  </div>;
}

/**
 * One action on her picture, by her director as on the desktop: begun at its
 * own first part, let go after its first round, and her picture back when she
 * turns to anything else. Only ever forward, and cut, never faded; a clip that cannot play gives the picture back.
 */
function MovePreview({ companion, move, onEnd }: { companion: ClipCompanion; move: CompanionMove; onEnd: () => void }) {
  const [plan] = useState(() => movePlan(companion, move));
  const [wanted, setWanted] = useState(plan?.wanted);
  const rounds = useRef(0);
  const [parts, setParts] = useState(0);
  const end = useRef(onEnd);
  end.current = onEnd;
  useEffect(() => {
    const timer = window.setTimeout(() => end.current(), STALLED_MS);
    return () => window.clearTimeout(timer);
  }, [parts]);
  if (!plan || !wanted) return null;
  const begun = (part: Playing) => {
    setParts((count) => count + 1);
    const next = partBegun(plan, rounds.current, part);
    if (part.scene === plan.move && (part.part === "hold" || part.part === "back")) rounds.current += 1;
    if (next === "release") setWanted(plan.after);
    else if (next === "end") end.current();
  };
  return <CompanionVideo companion={companion} from={plan.from} height={FIGURE_HEIGHT} onPart={begun} reducedMotion={false} wanted={wanted} />;
}
