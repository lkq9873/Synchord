/**
 * Pointing out an element of one of the user's pages to the Agent: the user hovers, sees what they are over, and clicks it. What comes
 * back describes the element -- its kind, what the page calls it, a selector --
 * for the user to send with a note.
 *
 * The script runs in an isolated world of the page, as the Agent browser's own
 * scripts do, so the page cannot hand back a description of its choosing for
 * the element clicked. It draws a highlight of its own, keeps the page from
 * receiving the pointer while it runs (the click that chooses must not also
 * press the page's button), and removes both when it ends.
 */
import type { WebPagePicked } from "../../src/desktopHostContract";

export type PickedElement = WebPagePicked;

/** Its own isolated world: nothing of the Agent browser's is in it. */
export const PICK_WORLD = 1_9_75;

export const PICK_SCRIPT = `new Promise((resolve) => {
  const text = (value, maximum) => {
    const collapsed = String(value ?? "").replace(/\\s+/g, " ").trim();
    if (!collapsed) return undefined;
    return collapsed.length <= maximum ? collapsed : collapsed.slice(0, maximum) + "\\u2026";
  };
  const selectorFor = (element) => {
    if (element.id && document.querySelectorAll("#" + CSS.escape(element.id)).length === 1) return "#" + CSS.escape(element.id);
    const parts = [];
    let node = element;
    while (node && node.nodeType === 1 && node !== document.documentElement && parts.length < 12) {
      let part = node.localName;
      const parent = node.parentNode;
      if (parent && parent.children) {
        const siblings = [...parent.children].filter((child) => child.localName === node.localName);
        if (siblings.length > 1) part += ":nth-of-type(" + (siblings.indexOf(node) + 1) + ")";
      }
      parts.unshift(part);
      node = node.parentNode;
    }
    return parts.join(" > ");
  };
  const named = (element) =>
    text(element.getAttribute("aria-label"), 120)
    ?? text(element.labels && element.labels[0] && element.labels[0].textContent, 120)
    ?? text(element.getAttribute("alt"), 120)
    ?? text(element.getAttribute("title"), 120)
    ?? text(element.getAttribute("placeholder"), 120)
    ?? text(element.innerText || element.textContent, 120);
  const box = document.createElement("div");
  const label = document.createElement("div");
  const style = "position:fixed;z-index:2147483647;pointer-events:none;display:none;";
  box.style.cssText = style + "border:2px solid #3b82f6;background:rgba(59,130,246,.12);border-radius:3px;box-sizing:border-box;";
  label.style.cssText = style + "font:12px/1.4 system-ui,sans-serif;color:#fff;background:#3b82f6;padding:1px 6px;border-radius:3px;max-width:60vw;overflow:hidden;white-space:nowrap;text-overflow:ellipsis;";
  document.documentElement.append(box, label);
  let current = null;
  const show = (element) => {
    current = element;
    const r = element.getBoundingClientRect();
    Object.assign(box.style, { display: "block", left: r.left + "px", top: r.top + "px", width: r.width + "px", height: r.height + "px" });
    const name = named(element);
    label.textContent = element.localName + (name ? " \\u00b7 " + name : "");
    Object.assign(label.style, { display: "block", left: Math.max(0, r.left) + "px", top: Math.max(0, r.top - 20) + "px" });
  };
  const swallow = (event) => { event.preventDefault(); event.stopPropagation(); event.stopImmediatePropagation(); };
  const move = (event) => {
    const element = document.elementFromPoint(event.clientX, event.clientY);
    if (element && element !== box && element !== label) show(element);
  };
  const events = ["pointerdown", "pointerup", "mousedown", "mouseup", "dblclick", "contextmenu", "auxclick"];
  const finish = (value) => {
    removeEventListener("mousemove", move, true);
    removeEventListener("click", choose, true);
    removeEventListener("keydown", key, true);
    for (const name of events) removeEventListener(name, swallow, true);
    box.remove();
    label.remove();
    delete window.__synchordStopPick;
    resolve(value);
  };
  const choose = (event) => {
    swallow(event);
    const element = current ?? document.elementFromPoint(event.clientX, event.clientY);
    if (!element) { finish(null); return; }
    finish({ tag: element.localName, role: element.getAttribute("role") || element.localName, name: named(element),
      text: text(element.innerText || element.textContent, 300), selector: selectorFor(element), url: location.href, title: document.title });
  };
  const key = (event) => { if (event.key === "Escape") { swallow(event); finish(null); } };
  addEventListener("mousemove", move, true);
  addEventListener("click", choose, true);
  addEventListener("keydown", key, true);
  for (const name of events) addEventListener(name, swallow, true);
  window.__synchordStopPick = () => finish(null);
})`;

/** Ends a pick from outside the page: the toolbar's Cancel. */
export const STOP_PICK_SCRIPT = `(() => { if (window.__synchordStopPick) window.__synchordStopPick(); })()`;

const short = (value: unknown, maximum: number): string | undefined =>
  typeof value === "string" && value.trim() ? value.trim().slice(0, maximum) : undefined;

/** What the script answered, as a picked element, or nothing if it was not one. */
export function pickedElement(value: unknown): PickedElement | undefined {
  if (!value || typeof value !== "object") return undefined;
  const raw = value as Record<string, unknown>;
  const tag = short(raw.tag, 40);
  const selector = short(raw.selector, 1000);
  const url = short(raw.url, 4096);
  if (!tag || !selector || !url) return undefined;
  return {
    tag,
    role: short(raw.role, 40) ?? tag,
    name: short(raw.name, 200),
    text: short(raw.text, 400),
    selector,
    url,
    title: short(raw.title, 300) ?? "",
  };
}
