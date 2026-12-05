// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { BrowserPageState, BrowserSnapshot } from "./desktopHostContract";

const host = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("./desktopHost", () => ({ invokeHost: host.invoke, listenHost: host.listen }));
import { useBrowserPane } from "./useBrowserPane";

const page = (sessionId: string): BrowserPageState => ({ browserId: `browser-${sessionId}`, sessionId, url: "http://localhost:1420", title: sessionId, loading: false, canGoBack: false, generation: 1, owner: "agent" });
let listener: (page: BrowserPageState) => void;

beforeEach(() => {
  host.invoke.mockReset().mockImplementation(async (command: string) => command === "browserList" ? [page("a"), page("b")] : undefined);
  host.listen.mockReset().mockImplementation(async (_event: string, handler: typeof listener) => { listener = handler; return vi.fn(); });
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

it("restores only the current conversation's page and ignores another conversation's events", async () => {
  const view = renderHook(() => useBrowserPane("a", false));
  await waitFor(() => expect(view.result.current.state.page?.sessionId).toBe("a"));
  act(() => listener(page("b")));
  expect(view.result.current.state.page?.sessionId).toBe("a");
  expect(host.invoke).not.toHaveBeenCalledWith("browserOpen", expect.anything());
});

it("hides the native view on dock unmount and restores it when the panel returns", async () => {
  const view = renderHook(() => useBrowserPane("a", false));
  await waitFor(() => expect(view.result.current.state.page?.sessionId).toBe("a"));
  host.invoke.mockClear();
  view.unmount();
  expect(host.invoke).toHaveBeenCalledWith("browserSetBounds", { browserId: "browser-a", bounds: null });
  const returned = renderHook(() => useBrowserPane("a", false));
  await waitFor(() => expect(returned.result.current.state.page?.browserId).toBe("browser-a"));
});

it("discards a late inspection after switching conversations", async () => {
  const view = renderHook(({ id }) => useBrowserPane(id, false), { initialProps: { id: "a" } });
  await waitFor(() => expect(view.result.current.state.page?.sessionId).toBe("a"));
  let finish!: (snapshot: BrowserSnapshot) => void;
  host.invoke.mockImplementation(async (command: string) => {
    if (command === "browserInspect") return await new Promise<BrowserSnapshot>((resolve) => { finish = resolve; });
    return command === "browserList" ? [page("a"), page("b")] : undefined;
  });
  let work!: Promise<unknown>;
  act(() => { work = view.result.current.inspect(); });
  view.rerender({ id: "b" });
  await waitFor(() => expect(view.result.current.state.page?.sessionId).toBe("b"));
  await act(async () => { finish({ state: page("a"), elements: [], omitted: 7, viewport: { width: 500, height: 300 } }); await work; });
  expect(view.result.current.state.page?.sessionId).toBe("b");
  expect(view.result.current.state.omitted).toBe(0);
  expect(host.invoke).toHaveBeenCalledWith("browserSetBounds", { browserId: "browser-a", bounds: null });
});

it("allows stop during an operation and ignores that operation's late reply", async () => {
  const view = renderHook(() => useBrowserPane("a", false));
  await waitFor(() => expect(view.result.current.state.page?.sessionId).toBe("a"));
  let finish!: (snapshot: BrowserSnapshot) => void;
  host.invoke.mockImplementation(async (command: string) => {
    if (command === "browserInspect") return await new Promise<BrowserSnapshot>((resolve) => { finish = resolve; });
    if (command === "browserStop") return { ...page("a"), generation: 2 };
    return undefined;
  });
  let work!: Promise<unknown>;
  act(() => { work = view.result.current.inspect(); });
  expect(view.result.current.state.busy).toBe(true);
  await act(async () => { await view.result.current.stop(); });
  expect(host.invoke).toHaveBeenCalledWith("browserStop", { browserId: "browser-a" });
  await act(async () => { finish({ state: page("a"), elements: [], omitted: 7, viewport: { width: 500, height: 300 } }); await work; });
  expect(view.result.current.state.page?.generation).toBe(2);
  expect(view.result.current.state.omitted).toBe(0);
});
