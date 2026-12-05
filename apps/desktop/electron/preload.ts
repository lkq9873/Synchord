/**
 * The bridge a Synchord window gets, and nothing more.
 *
 * The renderer never sees `ipcRenderer`: it sees an object with `invoke` and
 * `on`, validated against the surface's allow-list here and validated again in
 * the main process against the surface the host assigned that window. A window
 * gets its surface from which preload the host loaded, so a page cannot claim
 * one.
 */
import { contextBridge, ipcRenderer } from "electron";

import { createBridge } from "./host/bridgeFactory";
import type { DesktopSurface } from "../src/desktopHostContract";

export function exposeBridge(surface: DesktopSurface): void {
  const bridge = createBridge(surface, {
    invoke: (channel, payload) => ipcRenderer.invoke(channel, payload),
    on: (channel, listener) => {
      ipcRenderer.on(channel, (_event, payload: unknown) => listener(payload));
    },
  });
  contextBridge.exposeInMainWorld("synchord", bridge);
}
