import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { DurableSession } from "./generated/DurableSession";
import { SequentialWorkflowDialog } from "./SequentialWorkflowDialog";

function session(id: string, agent: DurableSession["agent"], path: string): DurableSession {
  return {
    sessionId: id,
    workspaceRoot: `root-${id}`,
    workspacePath: path,
    agent,
    agentVersion: "1",
    transport: "acp",
    title: id,
    favorite: false,
    archived: false,
    createdAtUnixMs: 1,
    updatedAtUnixMs: 1,
  };
}

describe("sequential workflow dialog", () => {
  it("distinguishes sequential recipes from fan-out target sets and does not send on render", () => {
    const markup = renderToStaticMarkup(
      <SequentialWorkflowDialog
        activity={{}}
        liveSessionIds={new Set()}
        onAlign={() => undefined}
        onCancelTurn={async () => false}
        onClose={() => undefined}
        onRunChange={() => undefined}
        onSendStep={async () => undefined}
        sessions={[session("a", "codex", "/work/a"), session("b", "claude", "/work/b")]}
        taskPrompt="Implement the login form."
      />,
    );
    expect(markup).toContain("Take turns: implement → review → revise");
    expect(markup).toContain("Each step waits for you to send it.");
    expect(markup).toContain("Save recipe");
    expect(markup).toContain("Prepare first step");
    expect(markup).not.toContain("Confirm and send all");
    expect(markup).not.toContain("Save target set");
  });
});
