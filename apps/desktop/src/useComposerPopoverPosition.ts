import { useLayoutEffect, useState, type CSSProperties, type RefObject } from "react";

/** Keep composer menus inside their panel, including a narrow split workbench. */
export function useComposerPopoverPosition(anchor: RefObject<HTMLElement | null>, open: boolean, preferredWidth = 360) {
  const [style, setStyle] = useState<CSSProperties>();
  useLayoutEffect(() => {
    if (!open) return;
    const trigger = anchor.current;
    const surface = trigger?.closest(".new-conversation, .conversation-panel");
    if (!trigger || !surface) return;
    const place = () => {
      const box = trigger.getBoundingClientRect();
      const bounds = surface.getBoundingClientRect();
      if (!bounds.width) return;
      const width = Math.min(preferredWidth, bounds.width - 24);
      const below = Math.min(window.innerHeight, bounds.bottom) - box.bottom - 16;
      const above = box.top - Math.max(0, bounds.top) - 16;
      const upward = below < 360 && above > below;
      setStyle({
        width,
        left: Math.max(bounds.left + 12, Math.min(box.left, bounds.right - width - 12)) - box.left,
        right: "auto",
        top: upward ? "auto" : "calc(100% + 8px)",
        bottom: upward ? "calc(100% + 8px)" : "auto",
        maxHeight: Math.max(80, Math.min(440, upward ? above : below)),
      });
    };
    place();
    const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(place);
    observer?.observe(surface);
    // The start page centres its content: as it grows or shrinks (a notice
    // under the box), the composer moves while the page keeps its size.
    const content = surface.querySelector(":scope > .new-conversation-content");
    if (content) observer?.observe(content);
    if (trigger.parentElement) observer?.observe(trigger.parentElement);
    window.addEventListener("resize", place);
    surface.addEventListener("scroll", place);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", place);
      surface.removeEventListener("scroll", place);
    };
  }, [anchor, open, preferredWidth]);
  return style;
}

/**
 * A panel beside a menu placed by `useComposerPopoverPosition`: on the menu's
 * right where the panel has room, else on its left, else as far right as it
 * fits; level with the menu's top, or with its bottom where the menu opens
 * upward, and no taller than the room the menu had. `prefer` "left" tries the
 * left first: a block beside a panel that already went to the menu's left
 * goes on the same way, not back over the menu.
 */
export function useBesidePopoverPosition(anchor: RefObject<HTMLElement | null>, menu: CSSProperties | undefined, open: boolean, preferredWidth = 300, prefer: "right" | "left" = "right") {
  const [style, setStyle] = useState<CSSProperties>();
  useLayoutEffect(() => {
    const root = anchor.current;
    const bounds = root?.closest(".new-conversation, .conversation-panel")?.getBoundingClientRect();
    if (!open || !root || !bounds?.width || typeof menu?.left !== "number" || typeof menu.width !== "number") {
      setStyle(undefined);
      return;
    }
    const box = root.getBoundingClientRect();
    const width = Math.min(preferredWidth, bounds.width - 24);
    const menuLeft = box.left + menu.left;
    const right = menuLeft + menu.width + 6;
    const left = menuLeft - 6 - width;
    const fitsRight = right + width <= bounds.right - 12;
    const fitsLeft = left >= bounds.left + 12;
    const x = prefer === "left"
      ? fitsLeft ? left : fitsRight ? right : Math.max(bounds.left + 12, bounds.right - 12 - width)
      : fitsRight ? right : fitsLeft ? left : Math.max(bounds.left + 12, bounds.right - 12 - width);
    setStyle({ width, left: x - box.left, right: "auto", top: menu.top, bottom: menu.bottom, maxHeight: menu.maxHeight });
  }, [anchor, menu, open, preferredWidth, prefer]);
  return style;
}
