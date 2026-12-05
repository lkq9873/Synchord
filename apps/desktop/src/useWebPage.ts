import { useCallback, useEffect, useRef, useState } from "react";

import { invokeHost, listenHost } from "./desktopHost";
import type { PaneRect, WebPageKey, WebPageState } from "./desktopHostContract";

/**
 * The renderer's half of a web page tab, as `useWebApp` is for a
 * vendor's app: where on screen the page goes, and what it last said. `null`
 * hides the page and keeps it, so leaving the tab does not stop it.
 */
export function useWebPage(page: string, suspended: boolean) {
  const [state, setState] = useState<WebPageState>();
  const [failure, setFailure] = useState<string>();
  /** What the current search found, while there is one. */
  const [found, setFound] = useState<{ matches: number; active: number }>();
  /** The toolbar's key the page last handed back (Ctrl+F, Ctrl+L), and when. */
  const [keyPressed, setKeyPressed] = useState<{ key: WebPageKey["key"]; at: number }>();
  const frame = useRef<HTMLDivElement | null>(null);
  const placed = useRef("");

  useEffect(() => {
    let live = true;
    let stop: (() => void) | undefined;
    const stops: (() => void)[] = [];
    const keep = (unlisten: () => void) => { if (live) stops.push(unlisten); else unlisten(); };
    void listenHost("web-page-state", (next) => { if (live && next.page === page) setState(next); })
      .then((unlisten) => { if (live) stop = unlisten; else unlisten(); })
      .catch(() => undefined);
    void listenHost("web-page-found", (next) => { if (live && next.page === page) setFound({ matches: next.matches, active: next.active }); })
      .then(keep).catch(() => undefined);
    void listenHost("web-page-key", (next) => { if (live && next.page === page) setKeyPressed({ key: next.key, at: Date.now() }); })
      .then(keep).catch(() => undefined);
    return () => {
      live = false;
      stop?.();
      for (const unlisten of stops) unlisten();
      placed.current = "";
      // A native view outlives a React unmount: put it away explicitly.
      void invokeHost("webPageSetBounds", { page, bounds: null }).catch(() => undefined);
    };
  }, [page]);

  const place = useCallback(() => {
    const node = frame.current;
    const visible = node && !suspended && node.offsetParent !== null;
    let bounds: PaneRect | null = null;
    if (visible) {
      const rect = node.getBoundingClientRect();
      bounds = { x: Math.round(rect.x), y: Math.round(rect.y), width: Math.round(rect.width), height: Math.round(rect.height) };
      if (bounds.width < 1 || bounds.height < 1) bounds = null;
    }
    const key = bounds ? `${bounds.x}:${bounds.y}:${bounds.width}:${bounds.height}` : "hidden";
    if (key === placed.current) return;
    placed.current = key;
    void invokeHost("webPageSetBounds", { page, bounds })
      .then((next) => { setState(next); setFailure(undefined); })
      .catch((error: Error) => { placed.current = ""; setFailure(error.message); });
  }, [page, suspended]);

  useEffect(() => {
    place();
    const node = frame.current;
    const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(place);
    if (node) observer?.observe(node);
    window.addEventListener("resize", place);
    // Panels move without resizing this node (a rail dragged, a dock
    // switched); a slow poll catches what no event reports.
    const timer = window.setInterval(place, 500);
    return () => { observer?.disconnect(); window.removeEventListener("resize", place); window.clearInterval(timer); };
  }, [place]);

  const act = useCallback((work: Promise<WebPageState>) => {
    void work.then((next) => { setState(next); setFailure(undefined); }).catch((error: Error) => setFailure(error.message));
  }, []);
  const navigate = useCallback((action: "back" | "forward" | "reload" | "stop") => act(invokeHost("webPageNavigate", { page, action })), [act, page]);
  const load = useCallback((url: string) => act(invokeHost("webPageLoad", { page, url })), [act, page]);
  const openExternal = useCallback(() => {
    void invokeHost("webPageOpenExternal", { page }).catch((error: Error) => setFailure(error.message));
  }, [page]);
  const zoom = useCallback((action: "in" | "out" | "reset") => act(invokeHost("webPageZoom", { page, action })), [act, page]);
  const find = useCallback((text: string, forward = true, findNext = false) => {
    if (!text) setFound(undefined);
    void invokeHost("webPageFind", { page, text, forward, findNext }).catch((error: Error) => setFailure(error.message));
  }, [page]);
  const stopFind = useCallback(() => {
    setFound(undefined);
    void invokeHost("webPageStopFind", { page }).catch(() => undefined);
  }, [page]);

  return { state, failure, frame, navigate, load, openExternal, zoom, find, stopFind, found, keyPressed };
}
