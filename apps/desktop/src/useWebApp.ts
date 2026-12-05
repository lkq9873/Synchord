import { useCallback, useEffect, useRef, useState } from "react";

import { invokeHost, listenHost } from "./desktopHost";
import type { PaneRect, WebAppId, WebAppState } from "./desktopHostContract";

/**
 * The renderer's half of a web app tab: where on screen its page goes,
 * and what the page last said. The host owns the page and opens it the first
 * time it is given a rectangle; `null` hides it and keeps it, so leaving the
 * tab does not stop a reply that is still coming.
 */
export function useWebApp(app: WebAppId, suspended: boolean) {
  const [state, setState] = useState<WebAppState>();
  const [failure, setFailure] = useState<string>();
  const frame = useRef<HTMLDivElement | null>(null);
  const placed = useRef("");

  useEffect(() => {
    let live = true;
    let stop: (() => void) | undefined;
    void listenHost("web-app-state", (next) => { if (live && next.app === app) setState(next); })
      .then((unlisten) => { if (live) stop = unlisten; else unlisten(); })
      .catch(() => undefined);
    return () => {
      live = false;
      stop?.();
      placed.current = "";
      // A native view outlives a React unmount: put it away explicitly.
      void invokeHost("webAppSetBounds", { app, bounds: null }).catch(() => undefined);
    };
  }, [app]);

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
    void invokeHost("webAppSetBounds", { app, bounds })
      .then((next) => { setState(next); setFailure(undefined); })
      .catch((error: Error) => { placed.current = ""; setFailure(error.message); });
  }, [app, suspended]);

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

  const navigate = useCallback((action: "back" | "forward" | "reload") => {
    void invokeHost("webAppNavigate", { app, action }).then(setState).catch((error: Error) => setFailure(error.message));
  }, [app]);

  const openExternal = useCallback(() => {
    void invokeHost("webAppOpenExternal", { app }).catch((error: Error) => setFailure(error.message));
  }, [app]);

  return { state, failure, frame, navigate, openExternal };
}
