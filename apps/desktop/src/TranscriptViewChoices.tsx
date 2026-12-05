import { TRANSCRIPT_VIEWS, type TranscriptView } from "./desktopSettings";
import { Icon } from "./Icon";
import { useUiText } from "./locale";

/**
 * A conversation's own transcript view, from its menu (after Claude
 * desktop's "Transcript view"): the one chosen is this
 * conversation's alone; the default is Settings › Appearance's.
 */
export function TranscriptViewChoices({ current, onChoose, onBack }: {
  current: TranscriptView;
  onChoose: (view: TranscriptView) => void;
  onBack: () => void;
}) {
  const text = useUiText().transcriptView;
  const hint: Record<TranscriptView, string> = { normal: text.normalHint, thinking: text.thinkingHint, verbose: text.verboseHint };
  return <div className="filing-choices" role="group" aria-label={text.menu}>
    <button aria-label={text.back} className="filing-back" onClick={onBack} title={text.back} type="button"><Icon name="chevron" size={12} /><span>{text.menu}</span></button>
    {TRANSCRIPT_VIEWS.map((view) => <button aria-current={view === current || undefined} key={view} onClick={() => onChoose(view)} title={hint[view]} type="button">
      <span>{text[view]}</span>{view === current && <Icon name="check" size={13} />}
    </button>)}
  </div>;
}
