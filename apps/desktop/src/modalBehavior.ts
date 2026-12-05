import { useEffect, useRef } from "react";

const FOCUSABLE = [
  "button:not([disabled])",
  "[href]",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "details > summary:first-of-type",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

/** True when no other open modal is stacked above this one in document order. */
function isTopmostModal(dialog: HTMLElement): boolean {
  const open = document.querySelectorAll<HTMLElement>('[aria-modal="true"]');
  return open.length === 0 || open[open.length - 1] === dialog;
}

/**
 * Index the trap should move focus to for one Tab press, or `undefined` to let the
 * browser advance normally.
 *
 * `activeIndex` is -1 when focus already sits outside the dialog — after a backdrop
 * click, or after the modal content was replaced. Recovering from that case is what
 * stops Tab from walking into the page behind an `aria-modal` surface.
 */
export function nextTabIndex(count: number, activeIndex: number, shiftKey: boolean): number | undefined {
  if (count <= 0) return undefined;
  if (activeIndex < 0) return shiftKey ? count - 1 : 0;
  if (shiftKey && activeIndex === 0) return count - 1;
  if (!shiftKey && activeIndex === count - 1) return 0;
  return undefined;
}

/**
 * Focus and keyboard ownership for one modal surface.
 *
 * `identity` distinguishes successive contents rendered into the same mounted
 * dialog. The approval queue reuses one dialog node for every queued request, so
 * without it the trap would keep focus on the button the user just pressed and the
 * next request could be answered by a repeated Enter before it was ever read.
 */
export function useModalBehavior(active: boolean, onEscape: () => void, identity?: string) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const onEscapeRef = useRef(onEscape);
  onEscapeRef.current = onEscape;

  useEffect(() => {
    if (!active) return;
    const dialog = dialogRef.current;
    if (!dialog) return;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
    const focusable = () => [...dialog.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((element) => element.offsetParent !== null);
    const focusFirst = () => (focusable()[0] ?? dialog).focus();
    const frame = requestAnimationFrame(focusFirst);

    const onKeyDown = (event: KeyboardEvent) => {
      if (!isTopmostModal(dialog)) return;
      if (event.key === "Escape") {
        // An embedded PTY owns Escape: the authentication terminal hosts real
        // interactive programs, so closing the dialog would swallow the keystroke.
        if ((event.target instanceof Element ? event.target : null)?.closest(".terminal-surface, .xterm")) return;
        event.preventDefault();
        event.stopPropagation();
        onEscapeRef.current();
        return;
      }
      if (event.key !== "Tab") return;
      const elements = focusable();
      if (elements.length === 0) {
        event.preventDefault();
        dialog.focus();
        return;
      }
      const active = document.activeElement;
      const activeIndex = elements.findIndex((element) => element === active);
      const target = nextTabIndex(elements.length, activeIndex, event.shiftKey);
      if (target !== undefined) {
        event.preventDefault();
        elements[target].focus();
      }
    };

    // Clicking the dim backdrop otherwise moves focus to <body>, which silently
    // ends the trap: Escape and Tab would then reach the page behind the modal.
    // Preventing the default pointer behaviour keeps focus inside without
    // suppressing the click, so click-outside-to-close still works.
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!isTopmostModal(dialog)) return;
      if (target && !dialog.contains(target)) event.preventDefault();
    };

    const onFocusIn = (event: FocusEvent) => {
      const target = event.target as Node | null;
      if (!isTopmostModal(dialog)) return;
      if (target && !dialog.contains(target)) focusFirst();
    };

    document.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("focusin", onFocusIn);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("focusin", onFocusIn);
      if (previous?.isConnected) requestAnimationFrame(() => previous.focus());
    };
  }, [active, identity]);

  return dialogRef;
}
