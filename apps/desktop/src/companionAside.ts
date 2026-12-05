import type { CompanionAnchor, CompanionPlace } from "./desktopHostContract";

/**
 * What goes beside the video companion rather than over her head: her card,
 * always, and a line she says where there is no room over her head (over her head the card made her
 * window taller than the room above her near the screen's top, and the
 * screen pushed the window, and her, down for good). It goes on the side of
 * her screen with more room, as high as she is, never past the screen's top
 * nor below her own labels; her window grows away from it, so she stays
 * where she stands.
 */
export type AsideSide = "left" | "right";

/** The side of her screen with more room; the left where that is not known. */
export function asideSide(place: CompanionPlace | null | undefined, centerX: number): AsideSide {
  if (!place) return "left";
  const center = place.x + centerX;
  return center - place.area.x >= place.area.x + place.area.width - center ? "left" : "right";
}

/** The window's bottom corner away from the aside, which stays where it is as the window grows. */
export function asideAnchor(side: AsideSide): CompanionAnchor {
  return side === "left" ? "bottom-right" : "bottom-left";
}

export interface AsideFrame {
  /** The aside's top below the top of her labels (negative: above it). */
  top: number;
  /** The most it may be, where the room is less than it is: it scrolls. */
  maxHeight?: number;
  /** Its pointer at her, down from its top. */
  tail: number;
}

const SCREEN_MARGIN = 8;
const TAIL_INSET = 14;

/**
 * Where an aside `height` tall goes, measured down from the top of her
 * labels: centred on `focus` (her middle for the card, her face for a line),
 * its bottom no lower than theirs (`labelsHeight`, her caption's bottom),
 * its top no higher than the screen's less a margin, `roomAbove` over her
 * labels (unknown: anywhere). Where both cannot hold it keeps below the
 * screen's top and is cut to the room left, to scroll. Its pointer is at
 * `pointAt` (her chest for the card), else at `focus`.
 */
export function asideFrame(height: number, focus: number, labelsHeight: number, roomAbove: number | undefined, pointAt = focus): AsideFrame {
  const highest = roomAbove === undefined ? Number.NEGATIVE_INFINITY : SCREEN_MARGIN - roomAbove;
  let top = Math.min(focus - height / 2, labelsHeight - height);
  let maxHeight: number | undefined;
  if (top < highest) {
    top = highest;
    if (top + height > labelsHeight) maxHeight = Math.max(0, labelsHeight - top);
  }
  const shown = maxHeight ?? height;
  return { top, maxHeight, tail: Math.max(TAIL_INSET, Math.min(shown - TAIL_INSET, pointAt - top)) };
}
