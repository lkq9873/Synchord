import { useCallback, useEffect, useRef, useState } from "react";

import { invokeHost, listenHost } from "./desktopHost";
import type { BrowserElement, BrowserPageState, BrowserShot, PaneRect } from "./desktopHostContract";

export interface BrowserPaneState {
  page?: BrowserPageState;
  elements: BrowserElement[];
  omitted: number;
  busy: boolean;
  error?: string;
  shot?: BrowserShot;
}

interface PaneScope {
  sessionId?: string;
  live: boolean;
  busy: boolean;
  operation: number;
  browserId?: string;
  closed: Set<string>;
}

const emptyState = (): BrowserPaneState => ({ elements: [], omitted: 0, busy: false });

/**
 * What must never be drawn over: any open modal, in the full view any menu
 * the composer opens up over the tab, and a page toolbar's menu, which
 * opens down over its page.
 */
const COVERING_LAYERS = [
  '[aria-modal="true"]',
  '.full-view-panel .composer-wrap [aria-expanded="true"]',
  ".full-view-panel .composer-wrap .command-menu",
  '.web-app-toolbar [aria-expanded="true"]',
].join(", ");

/**
 * Watch for a layer over the page, so the page can get out of its way.
 *
 * The embedded page is a native view drawn *above* the window's own document,
 * which means an approval dialog cannot appear over it -- CSS stacking does not
 * reach a different surface. The page has to be hidden instead, and the only
 * reliable trigger is the markup every dialog in this workbench already shares.
 * Coupling this to a list of dialog state flags in `App` would be a list that
 * silently falls out of date, and the failure would be a safety dialog behind
 * the page it is asking about.
 *
 * The composer's menus are the one other layer that reaches a page: in the
 * full view the composer sits over the bottom of the tab and its menus open
 * upward, where the page is. Each of them says so on its trigger with
 * `aria-expanded`, and the slash menu by being there.
 */
export function usePageCovered(): boolean {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const check = () => setOpen(Boolean(document.querySelector(COVERING_LAYERS)));
    check();
    const observer = new MutationObserver(check);
    observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ["aria-modal", "aria-expanded"] });
    return () => observer.disconnect();
  }, []);
  return open;
}

/**
 * The renderer's half of the embedded browser.
 *
 * It owns nothing about the page itself: the host does. What lives here is
 * which page this conversation opened, where on screen it belongs, and the last
 * thing an operation said -- including the refusals, because "you have taken
 * control" and "the page changed" are answers the user needs to read rather
 * than a spinner that stops.
 */
export function useBrowserPane(sessionId: string | undefined, suspended: boolean) {
  const [state, setState] = useState<BrowserPaneState>(emptyState);
  const browserId = state.page?.sessionId === sessionId ? state.page?.browserId : undefined;
  const frame = useRef<HTMLDivElement | null>(null);
  const placed = useRef<string>("");
  const active = useRef<PaneScope | undefined>(undefined);

  useEffect(() => {
    const scope: PaneScope = { sessionId, live: true, busy: false, operation: 0, closed: new Set() };
    active.current = scope;
    placed.current = "";
    setState(emptyState());
    let unlisten: (() => void) | undefined;
    const adopt = (page: BrowserPageState) => {
      if (!scope.live || !sessionId || page.sessionId !== sessionId || scope.closed.has(page.browserId)) return;
      if (scope.browserId && scope.browserId !== page.browserId) return;
      scope.browserId = page.browserId;
      setState((current) => ({ ...current, page,
        ...(current.page?.generation !== page.generation ? { elements: [], omitted: 0 } : {}),
      }));
    };
    void listenHost("browser-state", adopt).then((stop) => {
      if (!scope.live) stop(); else unlisten = stop;
    }).catch(() => undefined);
    if (sessionId) {
      void invokeHost("browserList", undefined).then((pages) => {
        if (!scope.live || scope.browserId) return;
        const page = pages.find((candidate) => candidate.sessionId === sessionId && !scope.closed.has(candidate.browserId));
        if (page) adopt(page);
      }).catch(() => undefined);
    }
    return () => {
      scope.live = false;
      unlisten?.();
      // A native child view survives a React unmount. Hide it explicitly while
      // retaining its conversation-owned page for a later panel mount.
      if (scope.browserId) void invokeHost("browserSetBounds", { browserId: scope.browserId, bounds: null }).catch(() => undefined);
    };
  }, [sessionId]);

  const run = useCallback(async <T,>(work: () => Promise<T>, apply: (value: T, scope: PaneScope) => void, interrupt = false): Promise<void> => {
    const scope = active.current;
    if (!scope?.live || scope.sessionId !== sessionId || (scope.busy && !interrupt)) return;
    const operation = ++scope.operation;
    scope.busy = true;
    const current = () => scope.live && active.current === scope && scope.operation === operation;
    setState((current) => ({ ...current, busy: true, error: undefined }));
    try {
      const result = await work();
      if (current()) apply(result, scope);
    } catch (error) {
      if (current()) setState((state) => ({ ...state, error: (error as Error).message }));
    } finally {
      if (current()) {
        scope.busy = false;
        setState((state) => ({ ...state, busy: false }));
      }
    }
  }, [sessionId]);

  /**
   * Tell the host where the page goes, or that it should not be shown.
   *
   * Measured from the placeholder the workbench lays out, so the page follows
   * the panel through resizes, collapses and dock switches. The last rectangle
   * is remembered to avoid a stream of identical calls across the boundary.
   */
  const place = useCallback(() => {
    if (!browserId) return;
    const node = frame.current;
    const visible = node && !suspended && node.offsetParent !== null;
    let bounds: PaneRect | null = null;
    if (visible) {
      const rect = node.getBoundingClientRect();
      bounds = { x: Math.round(rect.x), y: Math.round(rect.y), width: Math.round(rect.width), height: Math.round(rect.height) };
      if (bounds.width < 1 || bounds.height < 1) bounds = null;
    }
    const key = `${browserId}:${bounds ? `${bounds.x}:${bounds.y}:${bounds.width}:${bounds.height}` : "hidden"}`;
    if (key === placed.current) return;
    placed.current = key;
    void invokeHost("browserSetBounds", { browserId, bounds }).catch(() => { placed.current = ""; });
  }, [browserId, suspended]);

  useEffect(() => {
    place();
    if (!browserId) return;
    const node = frame.current;
    // Without one (a test's document), the poll below still places the page.
    const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(place);
    if (node) observer?.observe(node);
    window.addEventListener("resize", place);
    const timer = window.setInterval(place, 500);
    return () => { observer?.disconnect(); window.removeEventListener("resize", place); window.clearInterval(timer); };
  }, [browserId, place]);

  const open = useCallback(async (url: string) => {
    if (!sessionId) return;
    await run(() => invokeHost("browserOpen", { sessionId, url }), (page, scope) => {
      scope.browserId = page.browserId;
      placed.current = "";
      setState({ ...emptyState(), page });
    });
  }, [run, sessionId]);

  const close = useCallback(async () => {
    if (!browserId) return;
    await run(() => invokeHost("browserClose", { browserId }), (_result, scope) => {
      scope.closed.add(browserId);
      scope.browserId = undefined;
      placed.current = "";
      setState(emptyState());
    }, true);
  }, [browserId, run]);

  const navigate = useCallback(async (url: string) => {
    if (!browserId) return;
    await run(() => invokeHost("browserNavigate", { browserId, url }), (page) => setState((current) => ({ ...current, page, elements: [], omitted: 0 })));
  }, [browserId, run]);

  const inspect = useCallback(async () => {
    if (!browserId) return;
    await run(() => invokeHost("browserInspect", { browserId }), (snapshot) => setState((current) => ({ ...current, page: snapshot.state, elements: snapshot.elements, omitted: snapshot.omitted })));
  }, [browserId, run]);

  const click = useCallback(async (ref: string) => {
    if (!browserId) return;
    await run(() => invokeHost("browserClick", { browserId, ref }), (result) => setState((current) => ({ ...current, page: result.state })));
  }, [browserId, run]);

  const type = useCallback(async (ref: string, text: string) => {
    if (!browserId) return;
    await run(() => invokeHost("browserType", { browserId, ref, text }), (result) => setState((current) => ({ ...current, page: result.state })));
  }, [browserId, run]);

  const screenshot = useCallback(async () => {
    if (!browserId) return;
    await run(() => invokeHost("browserScreenshot", { browserId }), (shot) => setState((current) => ({ ...current, page: shot.state, shot })));
  }, [browserId, run]);

  const setOwner = useCallback(async (owner: "user" | "agent") => {
    if (!browserId) return;
    await run(() => invokeHost("browserSetOwner", { browserId, owner }), (page) => setState((current) => ({ ...current, page, elements: [], omitted: 0 })), true);
  }, [browserId, run]);

  const stop = useCallback(async () => {
    if (!browserId) return;
    await run(() => invokeHost("browserStop", { browserId }), (page) => setState((current) => ({ ...current, page, elements: [], omitted: 0 })), true);
  }, [browserId, run]);

  return { state: state.page && state.page.sessionId !== sessionId ? emptyState() : state, frame, open, close, navigate, inspect, click, type, screenshot, setOwner, stop };
}
