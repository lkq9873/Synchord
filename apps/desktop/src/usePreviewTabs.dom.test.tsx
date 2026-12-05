// @vitest-environment jsdom

import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { previewGroup, readPreviewGroups, recordPreviewGroup } from "./previewGroups";

const rpc = vi.hoisted(() => ({ callAgentd: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: rpc.callAgentd }));

import { usePreviewTabs } from "./usePreviewTabs";

function options(overrides: Partial<Parameters<typeof usePreviewTabs>[0]> = {}) {
  return {
    connected: true,
    sessionId: "session-one",
    visible: false,
    onError: vi.fn(),
    onOpen: vi.fn(),
    onEmpty: vi.fn(),
    onRecordRecent: vi.fn(),
    ...overrides,
  };
}

describe("usePreviewTabs", () => {
  beforeEach(() => {
    localStorage.clear();
    rpc.callAgentd.mockReset();
    rpc.callAgentd.mockImplementation(async (method: string) => {
      if (method === "workspace.readFile") return { path: "README.md", content: "# Synchord", byteLen: 10, offsetBytes: 0, startLine: 1, truncated: false };
      if (method === "workspace.inspectPaths") return { paths: [{ path: "README.md", status: "file", revision: "11:1:1" }] };
      throw new Error(`unexpected method ${method}`);
    });
  });

  it("restores one session-owned group and reloads its visible active tab", async () => {
    recordPreviewGroup(readPreviewGroups(), "session-one", [{ kind: "file", path: "README.md" }], "file:README.md", true, 1);
    const settings = options();
    const { result } = renderHook(() => usePreviewTabs(settings));

    act(() => result.current.restore("session-one"));

    expect(settings.onOpen).toHaveBeenCalledOnce();
    expect(result.current.activeId).toBe("file:README.md");
    await waitFor(() => expect(result.current.activeTab?.file?.content).toBe("# Synchord"));
  });

  // A-017: tab ids are a kind and a path, which another conversation's tab
  // can share; a slower read of the first must not fill the second's tab.
  it("shows a read only in the conversation it was made for, and only the latest", async () => {
    const reads: { sessionId: string; resolve: (value: unknown) => void }[] = [];
    rpc.callAgentd.mockImplementation((method: string, params: { sessionId: string }) => {
      if (method === "workspace.inspectPaths") return Promise.resolve({ paths: [{ path: "note.txt", status: "file", revision: `rev-${params.sessionId}` }] });
      return new Promise((resolve) => reads.push({ sessionId: params.sessionId, resolve }));
    });
    const file = (content: string) => ({ path: "note.txt", content, byteLen: content.length, offsetBytes: 0, startLine: 1, truncated: false });
    // Another conversation, with a tab for its own note.txt.
    recordPreviewGroup(readPreviewGroups(), "session-two", [{ kind: "file", path: "note.txt" }], "file:note.txt", true, 1);
    const settings = options();
    const { result, rerender } = renderHook((props) => usePreviewTabs(props), { initialProps: settings });
    act(() => result.current.start("session-one"));
    let opening!: Promise<void>;
    act(() => { opening = result.current.openFile("note.txt"); });
    await waitFor(() => expect(reads).toHaveLength(1));
    rerender({ ...settings, sessionId: "session-two", visible: true });
    act(() => { result.current.restore("session-two"); });
    await waitFor(() => expect(reads).toHaveLength(2));
    await act(async () => { reads[1].resolve(file("two's note")); });
    await waitFor(() => expect(result.current.activeTab?.file?.content).toBe("two's note"));
    // The first conversation's read answers last, and is not shown here.
    await act(async () => { reads[0].resolve(file("one's note")); await opening; });
    expect(result.current.activeTab?.file?.content).toBe("two's note");
    expect(result.current.activeTab?.revision).toBe("rev-session-two");
    expect(settings.onRecordRecent).not.toHaveBeenCalled();
  });

  it("resets tabs atomically and reports an empty group only when its last tab closes", async () => {
    const settings = options();
    const { result } = renderHook(() => usePreviewTabs(settings));

    await act(async () => result.current.openFile("README.md"));
    expect(result.current.tabs).toHaveLength(1);
    act(() => result.current.close("file:README.md"));
    expect(result.current.tabs).toHaveLength(0);
    expect(settings.onEmpty).toHaveBeenCalledOnce();

    act(() => result.current.reset());
    expect(settings.onEmpty).toHaveBeenCalledOnce();
    expect(result.current.activeId).toBeUndefined();
  });

  it("reads a PDF or Office file through the document preview, a workbook a sheet at a time", async () => {
    const workbook = (sheet: string) => ({
      path: "data/book.xlsx", byteLen: 900, revision: `900:1:${sheet}`, truncated: false,
      preview: { kind: "workbook", sheets: ["One", "Two"], sheet: { name: sheet, rows: [["1"]], rowCount: 1, columnCount: 1 } },
    });
    rpc.callAgentd.mockImplementation(async (method: string, params: { sheet?: string }) => {
      if (method === "workspace.previewFile") return workbook(params.sheet ?? "One");
      if (method === "workspace.inspectPaths") return { paths: [{ path: "data/book.xlsx", status: "file", revision: "900:1:One" }] };
      throw new Error(`unexpected method ${method}`);
    });
    const settings = options();
    const { result } = renderHook(() => usePreviewTabs(settings));
    act(() => result.current.start("session-one"));
    await act(async () => { await result.current.openFile("data/book.xlsx"); });
    expect(rpc.callAgentd).toHaveBeenCalledWith("workspace.previewFile", { sessionId: "session-one", path: "data/book.xlsx" });
    // Kept as a file tab, so an older build reading the kept tabs still knows it.
    expect(result.current.activeTab).toMatchObject({ id: "file:data/book.xlsx", kind: "file", revision: "900:1:One" });
    act(() => result.current.selectSheet("Two"));
    await waitFor(() => expect(result.current.activeTab?.document?.preview).toMatchObject({ sheet: { name: "Two" } }));
    expect(rpc.callAgentd).toHaveBeenCalledWith("workspace.previewFile", { sessionId: "session-one", path: "data/book.xlsx", sheet: "Two" });
    expect(settings.onRecordRecent).toHaveBeenCalledWith("session-one", "data/book.xlsx");
    expect(previewGroup(readPreviewGroups(), "session-one").tabs).toEqual([{ kind: "file", path: "data/book.xlsx" }]);
  });
});
