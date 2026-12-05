// @vitest-environment jsdom

import { act, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

const rpc = vi.hoisted(() => ({ callAgentd: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: rpc.callAgentd }));

import { WorkspaceBrowser } from "./WorkspaceBrowser";

function browser(sessionId: string) {
  return (
    <WorkspaceBrowser
      onClearRecent={() => undefined}
      onError={() => undefined}
      onOpenFile={() => undefined}
      onRemoveRecent={() => undefined}
      onToggleRecent={() => undefined}
      recentCollapsed
      sessionId={sessionId}
    />
  );
}

describe("WorkspaceBrowser", () => {
  it("ignores a directory response from the previously selected session", async () => {
    let resolveOld: ((value: unknown) => void) | undefined;
    rpc.callAgentd.mockImplementation((method: string, params: { sessionId: string }) => {
      if (method !== "workspace.listDirectory") throw new Error(`unexpected method ${method}`);
      if (params.sessionId === "session-old") {
        return new Promise((resolve) => { resolveOld = resolve; });
      }
      return Promise.resolve({ entries: [{ name: "new.txt", path: "new.txt", kind: "file", byteLen: 3 }] });
    });

    const view = render(browser("session-old"));
    view.rerender(browser("session-new"));
    await waitFor(() => expect(screen.getByText("new.txt")).toBeTruthy());

    await act(async () => resolveOld?.({ entries: [{ name: "old.txt", path: "old.txt", kind: "file", byteLen: 3 }] }));
    expect(screen.queryByText("old.txt")).toBeNull();
    expect(screen.getByText("new.txt")).toBeTruthy();
  });
});
