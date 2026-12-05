// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { NewConversation } from "./NewConversation";

afterEach(cleanup);

/** The page as an Agent and a folder are chosen, nothing else. */
function page() {
  return render(<NewConversation agentPicker={null} busy={false} canCreate configuration={null} connected connecting={false}
    onConnect={vi.fn()} onCreate={vi.fn()} onPromptChange={vi.fn()} prompt="" userName="Ada" workspacePicker={null} />);
}

it("draws Synchord's mark above the greeting as a picture only", () => {
  const { container } = page();
  const mark = container.querySelector<HTMLImageElement>("img.new-conversation-mark");
  expect(mark).not.toBeNull();
  // Nothing to read aloud or to drag: the greeting is what the page says.
  expect(mark!.getAttribute("alt")).toBe("");
  expect(mark!.getAttribute("aria-hidden")).toBe("true");
  expect(mark!.draggable).toBe(false);
  expect(mark!.getAttribute("src")).toMatch(/synchord-mark/);
  const heading = screen.getByRole("heading", { level: 1 });
  expect(mark!.compareDocumentPosition(heading) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
});
