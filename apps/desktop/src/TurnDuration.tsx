import { useEffect, useState } from "react";

import { Icon } from "./Icon";
import { useUiText } from "./locale";
import type { RenderedTurn } from "./sessionHydration";

/**
 * Only this small clock rerenders each second; transcript Markdown stays still.
 * With `fold`, it is the button that opens and closes a finished turn's work
 * before its answer (ConversationTranscript.tsx), said as the steps where no
 * time was kept.
 */
export function TurnDuration({ timing, active, fold }: { timing?: RenderedTurn["timing"]; active: boolean; fold?: { open: boolean; onToggle: () => void } }) {
  const text = useUiText().turnDuration;
  const [now, setNow] = useState(Date.now);
  const live = active && timing !== undefined && timing.elapsedMs === undefined;
  useEffect(() => {
    if (!live) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [live, timing?.startedAtUnixMs]);
  const elapsed = timing?.elapsedMs ?? (live ? now - timing.startedAtUnixMs : undefined);
  const known = elapsed !== undefined && Number.isFinite(elapsed) && elapsed >= 0;
  if (!known && !fold) return null;
  const seconds = known ? Math.floor(elapsed / 1000) : 0;
  const said = !known ? text.steps : text.elapsed(seconds === 0 ? text.lessThanSecond : text.duration(Math.floor(seconds / 3600), Math.floor(seconds % 3600 / 60), seconds % 60));
  if (fold) return <button aria-expanded={fold.open} className="turn-duration turn-fold" onClick={fold.onToggle} title={known ? text.description : undefined} type="button"><span>{said}</span><Icon name="chevron" size={13} /></button>;
  return <div className="turn-duration" title={text.description}><span>{said}</span></div>;
}
