// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { ConversationTranscript } from "./ConversationTranscript";
import type { RenderedTurn } from "./sessionHydration";

const drawn = vi.hoisted(() => [] as string[]);
vi.mock("./TurnTimeline", () => ({
  TurnTimeline: ({ segments }: { segments: { key: string }[] }) => {
    drawn.push(segments[0]?.key ?? "");
    return null;
  },
}));
afterEach(cleanup);

function turn(turnId: string, text: string): RenderedTurn {
  return {
    turnId, prompt: "task", attachments: [], steeredPrompts: [], assistantText: text, thoughtText: "",
    commandOutput: false, producedNothing: false, terminalStatus: "completed",
    segments: [{ type: "text", key: `text:${turnId}`, text }],
  };
}

it("redraws only the turn that changed, whatever App made anew around it", () => {
  const first = turn("one", "done");
  const view = (turns: RenderedTurn[]) => <ConversationTranscript
    agentName="Codex"
    // App makes these anew on every render.
    avatar={<span className="avatar" data-agent="codex" />}
    onCheckHealth={() => undefined}
    onCopy={() => undefined}
    onOpenReference={openReference}
    turns={turns}
    workspacePath="/w"
  />;
  const openReference = () => undefined;
  const { rerender } = render(view([first, turn("two", "wor")]));
  expect(drawn).toEqual(["text:one", "text:two"]);
  rerender(view([first, turn("two", "working")]));
  expect(drawn).toEqual(["text:one", "text:two", "text:two"]);
});
