// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { useComposerPopoverPosition } from "./useComposerPopoverPosition";

/** Where each element is, by its class: jsdom lays nothing out. */
let boxes: Record<string, { left: number; top: number; right: number; bottom: number }>;
/** The resize observers not disconnected, each with what it watches. */
let observers: { callback: () => void; watched: Set<Element> }[];

beforeEach(() => {
  boxes = {
    "new-conversation": { left: 300, top: 80, right: 1300, bottom: 768 },
    anchor: { left: 420, top: 500, right: 560, bottom: 530 },
  };
  observers = [];
  vi.stubGlobal("ResizeObserver", class {
    entry: { callback: () => void; watched: Set<Element> };
    constructor(callback: () => void) {
      this.entry = { callback, watched: new Set() };
      observers.push(this.entry);
    }
    observe(element: Element) { this.entry.watched.add(element); }
    disconnect() { observers = observers.filter((entry) => entry !== this.entry); }
  });
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const box = boxes[this.className] ?? { left: 0, top: 0, right: 0, bottom: 0 };
    return { ...box, x: box.left, y: box.top, width: box.right - box.left, height: box.bottom - box.top, toJSON: () => box };
  });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

/** What the browser does when an element's size changed: tells the observers that watch it. */
function resized(selector: string) {
  const element = document.querySelector(selector)!;
  act(() => { for (const entry of [...observers]) if (entry.watched.has(element)) entry.callback(); });
}

function StartPage({ open }: { open: boolean }) {
  const anchor = useRef<HTMLDivElement>(null);
  const style = useComposerPopoverPosition(anchor, open);
  return <section className="new-conversation">
    <div className="new-conversation-content">
      {/* The box's footer between them, as on the page: the menu's own row is not the content. */}
      <div className="composer-footer">
        <div className="anchor" ref={anchor}>{open && <div role="menu" style={style} />}</div>
      </div>
    </div>
  </section>;
}

it("keeps an open menu under the start page's top when a line under the box moves the composer up", () => {
  const { rerender } = render(<StartPage open />);
  const menu = () => screen.getByRole("menu");
  // Opened upward, with the room there is above it: 500 - 80, less its gap and margin.
  expect(menu().style.bottom).toBe("calc(100% + 8px)");
  expect(menu().style.maxHeight).toBe("404px");

  // A notice of 18 px under the box: the centred content moves up by half of it.
  boxes.anchor = { ...boxes.anchor, top: 491, bottom: 521 };
  resized(".new-conversation-content");
  expect(menu().style.maxHeight).toBe("395px");

  // Gone again, and the menu has its room back.
  boxes.anchor = { ...boxes.anchor, top: 500, bottom: 530 };
  resized(".new-conversation-content");
  expect(menu().style.maxHeight).toBe("404px");

  rerender(<StartPage open={false} />);
  expect(observers).toEqual([]);
});
