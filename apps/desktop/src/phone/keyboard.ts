/**
 * iOS leaves the page its full height when the keyboard comes up and lays the
 * keyboard over it, so a composer fixed to the bottom of the page sits under
 * the keyboard. The visual viewport is what stays in sight: the part of the
 * page below it is how far the composer rises (`--phone-keyboard`), and how
 * much more room the conversation keeps at its end.
 */
export function watchKeyboard(root: HTMLElement = document.documentElement, view: Window = window): () => void {
  const viewport = view.visualViewport;
  if (!viewport) return () => undefined;
  let last = 0;
  const update = () => {
    const covered = Math.max(0, Math.round(view.innerHeight - viewport.height - viewport.offsetTop));
    if (covered === last) return;
    const wasAtEnd = atEnd(view, last);
    last = covered;
    root.style.setProperty("--phone-keyboard", `${covered}px`);
    // Taller than any toolbar: the keyboard is up, over the home indicator.
    root.classList.toggle("phone-keyboard-open", covered > 120);
    // Reading the end of a conversation, the end stays in sight above it.
    if (wasAtEnd) view.requestAnimationFrame(() => view.scrollTo({ top: view.document.documentElement.scrollHeight }));
  };
  viewport.addEventListener("resize", update);
  viewport.addEventListener("scroll", update);
  update();
  return () => {
    viewport.removeEventListener("resize", update);
    viewport.removeEventListener("scroll", update);
    root.style.removeProperty("--phone-keyboard");
    root.classList.remove("phone-keyboard-open");
  };
}

/** Whether the page was scrolled to its end, the keyboard then covering `covered` of it. */
function atEnd(view: Window, covered: number): boolean {
  const page = view.document.documentElement;
  return page.scrollHeight - (view.scrollY + view.innerHeight - covered) < 64;
}

/** Keeps `--phone-composer-height` at the composer's height as its words grow it. */
export function measureComposer(composer: HTMLElement, root: HTMLElement = document.documentElement): () => void {
  if (typeof ResizeObserver !== "function") return () => undefined;
  const observer = new ResizeObserver(() => root.style.setProperty("--phone-composer-height", `${Math.ceil(composer.getBoundingClientRect().height)}px`));
  observer.observe(composer);
  return () => {
    observer.disconnect();
    root.style.removeProperty("--phone-composer-height");
  };
}
