import { useRef, useState, type ReactNode } from "react";

import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { useDismissablePopover } from "./useDismissablePopover";

/**
 * The rest of an explanation, behind an (i) after its one short line: for
 * the few whose consequences a line cannot carry (a
 * mark draws the eye, so it is kept for what needs attention, and many of
 * them would look untidy). Opens on a click, closes on Escape or a click
 * elsewhere.
 */
export function InfoTip({ children }: { children: ReactNode }) {
  const text = useUiText().common;
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLSpanElement>(null);
  useDismissablePopover(root, open, () => setOpen(false));
  return <span className="info-tip" ref={root}>
    <button aria-expanded={open} aria-label={text.moreAbout} className="info-tip-button" onClick={() => setOpen((current) => !current)} title={text.moreAbout} type="button">
      <Icon name="info" size={14} />
    </button>
    {open && <span className="info-tip-popover" role="note">{children}</span>}
  </span>;
}
