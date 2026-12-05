/**
 * The script Synchord runs inside an embedded page, and the shapes it returns.
 *
 * Kept as a string in its own module for two reasons. It runs in an **isolated
 * world**, so a page cannot shadow `document.querySelectorAll` or hand back a
 * fabricated element list -- that is the difference between describing a page
 * and believing what the page says about itself. And keeping it here, away from
 * the Electron plumbing, means the contract between the script and the host is
 * one file a reader can hold in their head.
 */
import { BROWSER_LIMITS } from "./browserPolicy";

export interface PageElement {
  index: number;
  tag: string;
  role: string;
  name?: string;
  value?: string;
  selector: string;
  bounds: { x: number; y: number; width: number; height: number };
  editable: boolean;
}

export interface PageSnapshot {
  url: string;
  title: string;
  /** What the page currently says, collapsed and bounded. */
  text?: string;
  elements: PageElement[];
  omitted: number;
  viewport: { width: number; height: number };
}

/**
 * Only what a person could act on, and what they would call it.
 *
 * `document.body.innerText` would be a bigger answer and a worse one: an Agent
 * asked to click something needs the things that *are* clickable, named the way
 * the page labels them, with somewhere to click.
 */
const INTERACTIVE = [
  "a[href]",
  "button",
  "input:not([type=hidden])",
  "textarea",
  "select",
  "summary",
  "[role=button]",
  "[role=link]",
  "[role=checkbox]",
  "[role=tab]",
  "[role=menuitem]",
  "[contenteditable=true]",
].join(",");

export const SNAPSHOT_SCRIPT = `(() => {
  const LIMIT = ${BROWSER_LIMITS.elements};
  const TEXT = ${BROWSER_LIMITS.elementText};
  const text = (value, maximum = TEXT) => {
    const collapsed = String(value ?? "").replace(/\\s+/g, " ").trim();
    if (!collapsed) return undefined;
    return collapsed.length <= maximum ? collapsed : collapsed.slice(0, maximum) + "\\u2026";
  };
  const selectorFor = (element) => {
    const parts = [];
    let node = element;
    while (node && node.nodeType === 1 && node !== document.documentElement) {
      let part = node.localName;
      const parent = node.parentNode;
      if (parent) {
        const siblings = [...parent.children].filter((child) => child.localName === node.localName);
        if (siblings.length > 1) part += ":nth-of-type(" + (siblings.indexOf(node) + 1) + ")";
      }
      parts.unshift(part);
      node = node.parentNode;
    }
    return parts.length ? "html > " + parts.join(" > ") : "html";
  };
  const named = (element) =>
    text(element.getAttribute("aria-label"))
    ?? text(element.labels && element.labels[0] && element.labels[0].textContent)
    ?? text(element.innerText || element.textContent)
    ?? text(element.getAttribute("placeholder"))
    ?? text(element.getAttribute("title"))
    ?? text(element.getAttribute("name"))
    ?? text(element.type === "password" ? undefined : element.value);
  const all = [...document.querySelectorAll(${JSON.stringify(INTERACTIVE)})];
  const visible = all.filter((element) => {
    const box = element.getBoundingClientRect();
    if (box.width <= 0 || box.height <= 0) return false;
    const style = getComputedStyle(element);
    return style.visibility !== "hidden" && style.display !== "none" && style.opacity !== "0";
  });
  const elements = visible.slice(0, LIMIT).map((element, index) => {
    const box = element.getBoundingClientRect();
    const editable = element.isContentEditable
      || element.localName === "textarea"
      || (element.localName === "input" && !["button", "checkbox", "radio", "submit", "reset", "file", "image"].includes((element.type || "text").toLowerCase()));
    return {
      index,
      tag: element.localName,
      role: element.getAttribute("role") || element.localName,
      name: named(element),
      value: editable && element.type !== "password" ? text(element.isContentEditable ? element.innerText : element.value) : undefined,
      selector: selectorFor(element),
      bounds: { x: Math.round(box.x), y: Math.round(box.y), width: Math.round(box.width), height: Math.round(box.height) },
      editable,
    };
  });
  // An Agent that clicks has to be able to see what happened, and what changed
  // is usually not an element anybody can click. Bounded, because a page is
  // allowed to be arbitrarily long and this crosses a process boundary.
  const body = text(document.body && document.body.innerText, ${BROWSER_LIMITS.pageText});
  return { url: location.href, title: document.title, text: body, elements, omitted: Math.max(0, visible.length - elements.length),
    viewport: { width: Math.round(innerWidth), height: Math.round(innerHeight) } };
})()`;

/**
 * Find an approved element again, and refuse to act on a different one.
 *
 * The selector alone is not enough: a list that reordered between the
 * inspection and the click resolves the same path to a different row, and the
 * approval the user gave named the row, not the path. So the accessible name
 * has to match too, and a click is aimed only after checking that the point is
 * actually the element -- a page that floats a dialog over the button would
 * otherwise receive a click the user approved for something else.
 */
export function locateScript(selector: string, expectedName: string | undefined, action?: string): string {
  return `(() => {
  const element = document.querySelector(${JSON.stringify(selector)});
  if (!element) return { found: false };
  const text = (value) => String(value ?? "").replace(/\\s+/g, " ").trim();
  const expected = ${JSON.stringify(expectedName ?? null)};
  element.scrollIntoView({ block: "center", inline: "center" });
  const named = text(element.getAttribute("aria-label"))
    || text(element.labels && element.labels[0] && element.labels[0].textContent)
    || text(element.innerText || element.textContent)
    || text(element.getAttribute("placeholder")) || text(element.getAttribute("title"))
    || text(element.getAttribute("name")) || text(element.type === "password" ? undefined : element.value);
  const displayed = named.length <= ${BROWSER_LIMITS.elementText} ? named : named.slice(0, ${BROWSER_LIMITS.elementText}) + "\\u2026";
  const matches = displayed === (expected ?? "");
  const box = element.getBoundingClientRect();
  const x = box.x + box.width / 2;
  const y = box.y + box.height / 2;
  const atPoint = document.elementFromPoint(x, y);
  const covered = !(atPoint === element || element.contains(atPoint));
  const style = getComputedStyle(element);
  const visible = element.isConnected && box.width > 0 && box.height > 0 && style.visibility !== "hidden" && style.display !== "none" && style.opacity !== "0";
  ${action ? `if (!matches) return { found: true, failure: "staleReference" };
  if (!visible || element.disabled) return { found: true, failure: "notInteractive" };
  if (covered) return { found: true, failure: "obstructed" };
  ${action}` : ""}
  return {
    found: true, matches, name: named, covered,
    // What is actually at the point, so a refusal can say what is in the way
    // rather than only that something is.
    blocker: covered ? (atPoint ? (atPoint.id ? "#" + atPoint.id : atPoint.localName) : "nothing at that point") : undefined,
    point: { x: Math.round(x), y: Math.round(y) },
    viewport: { width: Math.round(innerWidth), height: Math.round(innerHeight) },
    visible,
  };
})()`;
}

/**
 * Deliver a click to the element that was approved.
 *
 * This dispatches the event sequence from Synchord's isolated world rather than
 * as operating-system input. `webContents.sendInputEvent` was tried first,
 * because an event the page cannot distinguish from the user's is the better
 * property: it goes through real hit testing, so anything covering the button
 * intercepts it. Measured against a packaged build, it delivered nothing at all
 * to a `WebContentsView` -- window visible, window focused, view visible,
 * contents focused, and a capture-phase `mousedown` listener on the document
 * never fired. An action that reports success while the page never saw it is
 * the worst failure available here, so this uses the mechanism that demonstrably
 * arrives.
 *
 * What that costs, and how it is paid for: these events carry
 * `isTrusted: false`, so a page that gates on it will ignore them. And hit
 * testing no longer protects the click -- which is why `locateScript` runs
 * first and refuses when `elementFromPoint` is not the element. The safety
 * property is the check, not the delivery.
 */
export function clickScript(selector: string, expectedName?: string): string {
  return locateScript(selector, expectedName, `
  const base = { bubbles: true, cancelable: true, composed: true, view: window, clientX: x, clientY: y, button: 0, buttons: 1 };
  if (typeof element.focus === "function") element.focus({ preventScroll: true });
  element.dispatchEvent(new PointerEvent("pointerdown", { ...base, pointerId: 1, pointerType: "mouse", isPrimary: true }));
  element.dispatchEvent(new MouseEvent("mousedown", base));
  element.dispatchEvent(new PointerEvent("pointerup", { ...base, buttons: 0, pointerId: 1, pointerType: "mouse", isPrimary: true }));
  element.dispatchEvent(new MouseEvent("mouseup", { ...base, buttons: 0 }));
  element.dispatchEvent(new MouseEvent("click", { ...base, buttons: 0, detail: 1 }));
  return { found: true, dispatched: true };
`);
}

/**
 * Put text into a field the way a person would leave it.
 *
 * The value is set through the prototype's own setter before `input` is
 * dispatched. Frameworks that track a field's value -- React among them --
 * compare against their own record and ignore a change they did not see set, so
 * assigning `element.value` directly produces a field that looks right and a
 * form that never noticed.
 */
export function typeScript(selector: string, text: string, expectedName?: string): string {
  return locateScript(selector, expectedName, `
  const editable = element.isContentEditable || element.localName === "textarea"
    || (element.localName === "input" && !["button", "checkbox", "radio", "submit", "reset", "file", "image"].includes(element.type));
  if (!editable || element.readOnly) return { found: true, failure: "notInteractive" };
  const value = ${JSON.stringify(text)};
  if (typeof element.focus === "function") element.focus({ preventScroll: true });
  if (element.isContentEditable) {
    element.textContent = value;
    element.dispatchEvent(new InputEvent("input", { bubbles: true, composed: true, data: value, inputType: "insertText" }));
    return { found: true, value: element.textContent };
  }
  const prototype = Object.getPrototypeOf(element);
  const setter = Object.getOwnPropertyDescriptor(prototype, "value");
  if (setter && setter.set) setter.set.call(element, value); else element.value = value;
  element.dispatchEvent(new InputEvent("input", { bubbles: true, composed: true, data: value, inputType: "insertText" }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
  return { found: true, value: element.type === "password" ? undefined : element.value };
`);
}
