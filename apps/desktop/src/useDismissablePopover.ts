/** Dismiss on outside pointer/focus or owned Escape; selection behavior belongs to the picker. */

import { useEffect, useRef, type RefObject } from "react";

export function useDismissablePopover(
  container: RefObject<HTMLElement | null>,
  open: boolean,
  onDismiss: () => void,
  /** Somewhere else that is part of it for now: the composer's box while a run's task is written there. */
  alsoInside?: () => Element | null | undefined,
  /**
   * A layer inside it that Escape closes first, one at a time (the Agent
   * menu's block of options beside its panel): true where it closed one, and
   * the popover stays open.
   */
  closeInner?: () => boolean,
): void {
  const alsoInsideRef = useRef(alsoInside);
  alsoInsideRef.current = alsoInside;
  const closeInnerRef = useRef(closeInner);
  closeInnerRef.current = closeInner;
  useEffect(() => {
    if (!open) return;

    const insideContainer = (target: EventTarget | null) =>
      target instanceof Node && Boolean(container.current?.contains(target) || alsoInsideRef.current?.()?.contains(target));

    // pointerdown, not click: a click that begins inside a native select and
    // ends over its dropdown never produces a click on the container, and the
    // panel would close underneath the choice being made.
    const onPointerDown = (event: PointerEvent) => {
      if (!insideContainer(event.target)) onDismiss();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // Only the topmost surface should answer Escape; an approval dialog over
      // this popover owns the key while it is open.
      if (!insideContainer(document.activeElement)) return;
      event.stopPropagation();
      if (closeInnerRef.current?.()) return;
      onDismiss();
      container.current?.querySelector<HTMLButtonElement>("button[aria-expanded]")?.focus();
    };
    const onFocusIn = (event: FocusEvent) => {
      if (!insideContainer(event.target)) onDismiss();
    };

    document.addEventListener("pointerdown", onPointerDown, true);
    // On the window, which hears a key before the document does: a popover
    // inside a dialog is the topmost surface, and the dialog listens on the
    // document for the same Escape.
    window.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("focusin", onFocusIn, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("focusin", onFocusIn, true);
    };
  }, [container, onDismiss, open]);
}
