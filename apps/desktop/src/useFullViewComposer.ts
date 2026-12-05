import { useLayoutEffect } from "react";

/** Between the tab's end and the composer's top. */
const GAP = 12;

/**
 * Keeps `--full-view-composer` on the stage at the room the composer takes
 * over the bottom of a panel tab in the full view, so the tab can end
 * above it. A page the host draws in the panel is above every element of the
 * document, so the composer could not be seen over one; and the composer has
 * no fixed height -- a long prompt, an attachment or an alert grows it.
 */
export function useFullViewComposer(composer: HTMLElement | null, active: boolean): void {
  useLayoutEffect(() => {
    const stage = composer?.closest<HTMLElement>(".workbench-stage");
    if (!composer || !stage || !active) return;
    const measure = () => {
      const room = stage.getBoundingClientRect().bottom - composer.getBoundingClientRect().top;
      stage.style.setProperty("--full-view-composer", `${Math.max(0, Math.ceil(room)) + GAP}px`);
    };
    measure();
    const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(measure);
    observer?.observe(composer);
    observer?.observe(stage);
    return () => {
      observer?.disconnect();
      stage.style.removeProperty("--full-view-composer");
    };
  }, [composer, active]);
}
