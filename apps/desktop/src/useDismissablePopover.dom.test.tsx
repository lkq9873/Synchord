// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, describe, expect, it } from "vitest";

import { useModalBehavior } from "./modalBehavior";
import { useDismissablePopover } from "./useDismissablePopover";

function Harness() {
  const [open, setOpen] = useState(false);
  const container = useRef<HTMLDivElement>(null);
  useDismissablePopover(container, open, () => setOpen(false));
  return (
    <div>
      <div ref={container}>
        <button onClick={() => setOpen((current) => !current)} type="button">Model</button>
        {open && (
          <div>
            <select aria-label="model"><option>a</option><option>b</option></select>
          </div>
        )}
      </div>
      <textarea aria-label="composer" />
    </div>
  );
}

/** The popover inside a dialog that closes on Escape itself. */
function InDialog({ onClose }: { onClose: () => void }) {
  const dialog = useModalBehavior(true, onClose);
  return <div aria-modal="true" ref={dialog} role="dialog" tabIndex={-1}><Harness /></div>;
}

function openPanel() {
  render(<Harness />);
  fireEvent.click(screen.getByText("Model"));
  expect(screen.getByLabelText("model")).toBeTruthy();
}

afterEach(cleanup);

describe("dismissable popover", () => {
  it("stays open while the pointer is inside, so a select can be used", () => {
    openPanel();
    // A native select dropdown paints outside the container but the gesture
    // starts inside; closing here would remove the panel mid-choice.
    fireEvent.pointerDown(screen.getByLabelText("model"));
    expect(screen.queryByLabelText("model")).toBeTruthy();
  });

  it("closes when the pointer goes down elsewhere", () => {
    openPanel();
    fireEvent.pointerDown(screen.getByLabelText("composer"));
    expect(screen.queryByLabelText("model")).toBeNull();
  });

  it("closes on Escape while focus is inside", () => {
    openPanel();
    screen.getByLabelText("model").focus();
    fireEvent.keyDown(screen.getByLabelText("model"), { key: "Escape" });
    expect(screen.queryByLabelText("model")).toBeNull();
  });

  it("answers Escape before the dialog it is in, which stays open", () => {
    let closed = 0;
    render(<InDialog onClose={() => { closed += 1; }} />);
    fireEvent.click(screen.getByText("Model"));
    screen.getByLabelText("model").focus();
    fireEvent.keyDown(screen.getByLabelText("model"), { key: "Escape" });
    expect(screen.queryByLabelText("model")).toBeNull();
    expect(closed).toBe(0);
    // With the popover gone, the next Escape is the dialog's.
    fireEvent.keyDown(screen.getByText("Model"), { key: "Escape" });
    expect(closed).toBe(1);
  });

  it("ignores Escape aimed at a surface above it", () => {
    openPanel();
    // An approval dialog over the composer owns Escape while it is open.
    screen.getByLabelText("composer").focus();
    fireEvent.keyDown(screen.getByLabelText("composer"), { key: "Escape" });
    expect(screen.queryByLabelText("model")).toBeTruthy();
  });

  it("closes when focus moves out, so the keyboard path matches the pointer", () => {
    openPanel();
    fireEvent.focusIn(screen.getByLabelText("composer"));
    expect(screen.queryByLabelText("model")).toBeNull();
  });

  it("listens for nothing while closed", () => {
    render(<Harness />);
    fireEvent.pointerDown(document.body);
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(screen.queryByLabelText("model")).toBeNull();
  });
});
