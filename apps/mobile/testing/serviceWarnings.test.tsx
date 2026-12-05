import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { SessionEvent } from "../../desktop/src/generated/SessionEvent";
import { serviceMessage } from "../../desktop/src/serviceText";
import { ServiceWarnings } from "../src/ui/ServiceWarnings";
import { Language } from "../src/ui/strings";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); });

const RESTORED = "This conversation's saved settings were changed outside Synchord. It opened with the settings Synchord kept for it: check its permission mode before you continue.";

async function show(events: SessionEvent[], locale: "en" | "zh-Hans" = "zh-Hans") {
  if (!root) { host = document.createElement("div"); document.body.append(host); root = createRoot(host); }
  await act(async () => root!.render(<Language.Provider value={locale}><ServiceWarnings events={events} /></Language.Provider>));
}

// The phone says it too. A warning the service gives
// outside any turn stands above the composer, as on the desktop.
it("says the service's warning outside any turn in the reader's language, until put away or the next turn", async () => {
  const events: SessionEvent[] = [
    { sessionId: "a", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "earlier", attachments: [] } },
    { sessionId: "a", seq: 2, turnId: "t1", event: { type: "notice", level: "warning", text: "Skill budget exceeded." } },
    { sessionId: "a", seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
    { sessionId: "a", seq: 4, event: { type: "notice", level: "warning", text: RESTORED } },
    { sessionId: "a", seq: 5, event: { type: "notice", level: "info", text: "Retrying the request" } },
  ];
  await show(events);
  // In the reader's language, as the desktop's table words it.
  expect(serviceMessage("zh-Hans", RESTORED)).not.toBe(RESTORED);
  expect(host.textContent).toBe(serviceMessage("zh-Hans", RESTORED));
  const dismiss = host.querySelector<HTMLElement>("[aria-label='关闭提示']")!;
  await act(async () => dismiss.click());
  expect(host.textContent).toBe("");

  // Reopened again: said again, in English for an English reader, and gone once a turn starts.
  const again = [...events, { sessionId: "a", seq: 6, event: { type: "notice", level: "warning", text: RESTORED } } as SessionEvent];
  await show(again, "en");
  expect(host.textContent).toBe(RESTORED);
  await show([...again, { sessionId: "a", seq: 7, turnId: "t2", event: { type: "turn_started", prompt: "go on", attachments: [] } }], "en");
  expect(host.textContent).toBe("");
});
