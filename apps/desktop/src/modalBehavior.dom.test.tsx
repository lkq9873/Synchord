/** @vitest-environment jsdom */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { useModalBehavior } from "./modalBehavior";

const originalOffsetParent = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetParent");

beforeEach(() => {
  Object.defineProperty(HTMLElement.prototype, "offsetParent", {
    configurable: true,
    get() { return this.parentElement; },
  });
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    callback(performance.now());
    return 1;
  });
  vi.stubGlobal("cancelAnimationFrame", () => undefined);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  if (originalOffsetParent) Object.defineProperty(HTMLElement.prototype, "offsetParent", originalOffsetParent);
});

function Modal({ identity, first = "Allow", onEscape = () => undefined, second = "Deny" }: { identity: string; first?: string; onEscape?: () => void; second?: string }) {
  const dialogRef = useModalBehavior(true, onEscape, identity);
  return <>
    <button type="button">Outside</button>
    <div data-testid="backdrop">
      <div aria-modal="true" ref={dialogRef} role="dialog" tabIndex={-1}>
        <button type="button">{first}</button>
        <button type="button">{second}</button>
      </div>
    </div>
  </>;
}

function ApprovalQueue() {
  const [index, setIndex] = useState(0);
  const approvals = ["approval-one", "approval-two"];
  const identity = approvals[index];
  const dialogRef = useModalBehavior(true, () => undefined, identity);
  return <div aria-modal="true" key={identity} ref={dialogRef} role="alertdialog" tabIndex={-1}>
    <strong>{identity}</strong>
    <button onClick={() => setIndex(1)} type="button">Approve {identity}</button>
    <button type="button">Reject {identity}</button>
  </div>;
}

describe("useModalBehavior DOM ownership", () => {
  it("resets focus when mounted modal content changes identity", async () => {
    const view = render(<Modal identity="one" />);
    await waitFor(() => expect(screen.getByRole("button", { name: "Allow" })).toBe(document.activeElement));
    screen.getByRole("button", { name: "Deny" }).focus();

    view.rerender(<Modal first="Allow next" identity="two" second="Deny next" />);

    await waitFor(() => expect(screen.getByRole("button", { name: "Allow next" })).toBe(document.activeElement));
  });

  it("keeps and restores focus after a backdrop pointer action", async () => {
    render(<Modal identity="backdrop" />);
    const first = screen.getByRole("button", { name: "Allow" });
    const outside = screen.getByRole("button", { name: "Outside" });
    await waitFor(() => expect(first).toBe(document.activeElement));

    expect(fireEvent.pointerDown(screen.getByTestId("backdrop"))).toBe(false);
    expect(first).toBe(document.activeElement);
    outside.focus();
    expect(first).toBe(document.activeElement);
  });

  it("focuses the first action when an approval queue advances", async () => {
    const user = userEvent.setup();
    render(<ApprovalQueue />);
    const firstApproval = await screen.findByRole("button", { name: "Approve approval-one" });
    await waitFor(() => expect(firstApproval).toBe(document.activeElement));

    await user.click(firstApproval);

    const nextApproval = await screen.findByRole("button", { name: "Approve approval-two" });
    await waitFor(() => expect(nextApproval).toBe(document.activeElement));
  });

  it("routes Escape from an ordinary approval action to rejection", async () => {
    const reject = vi.fn();
    render(<Modal identity="escape" onEscape={reject} />);
    const allow = screen.getByRole("button", { name: "Allow" });
    await waitFor(() => expect(allow).toBe(document.activeElement));

    fireEvent.keyDown(allow, { key: "Escape" });

    expect(reject).toHaveBeenCalledOnce();
  });
});

function DisclosureModal() {
  const ref = useModalBehavior(true, () => undefined);
  return <div aria-modal="true" ref={ref} role="dialog" tabIndex={-1}>
    <button type="button">Close</button>
    <details><summary>Connection details</summary><p>Transport configuration</p></details>
    <button type="button">Start session</button>
  </div>;
}

it("continues past a native disclosure instead of treating its summary as outside focus", async () => {
  const user = userEvent.setup();
  render(<DisclosureModal />);
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Close" })));
  await user.tab();
  expect(document.activeElement).toBe(screen.getByText("Connection details"));
  await user.tab();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Start session" }));
});
