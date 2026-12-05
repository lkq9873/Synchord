/**
 * Links that would take the page where it cannot come back from. A Home
 * Screen app has no Back button, so an address on the computer other than
 * this page -- a file an Agent named, an API path -- left it on a blank page. Pages elsewhere on the web open in Safari as before;
 * this page's own hash links (`#session=`) still move within it.
 */
export function guardLinks(page: Document = document): () => void {
  const click = (event: MouseEvent) => {
    const link = (event.target as Element | null)?.closest?.("a[href]");
    if (!link) return;
    let url: URL;
    try {
      url = new URL(link.getAttribute("href") ?? "", page.location.href);
    } catch {
      event.preventDefault();
      return;
    }
    const here = url.origin === page.location.origin;
    if (here ? url.pathname === page.location.pathname : /^(?:https?|mailto):$/.test(url.protocol)) return;
    event.preventDefault();
  };
  page.addEventListener("click", click, true);
  return () => page.removeEventListener("click", click, true);
}
