/**
 * The bridge object a window receives, built without touching Electron.
 *
 * The preload is three lines of wiring around this, so the part worth testing
 * -- which commands a surface may invoke, which events it may hear, and what
 * happens to an error on the way back -- is testable before Electron is even
 * installed. The transport is the only Electron-shaped thing, and it is passed
 * in.
 */
import {
  DESKTOP_CONTRACT_VERSION,
  SURFACE_COMMANDS,
  SURFACE_EVENTS,
  type DesktopHostBridge,
  type DesktopSurface,
} from "../../src/desktopHostContract";
import { HOST_COMMAND_CHANNEL, HOST_EVENT_CHANNEL, type HostEventMessage, type HostResult } from "./channels";

export interface BridgeTransport {
  invoke(channel: string, payload: unknown): Promise<unknown>;
  on(channel: string, listener: (payload: unknown) => void): void;
}

export function createBridge(surface: DesktopSurface, transport: BridgeTransport): DesktopHostBridge {
  const commands = new Set<string>(SURFACE_COMMANDS[surface]);
  const events = new Set<string>(SURFACE_EVENTS[surface]);
  const listeners = new Map<string, Set<(payload: unknown) => void>>();

  transport.on(HOST_EVENT_CHANNEL, (raw) => {
    const message = raw as HostEventMessage | undefined;
    // An event the host should not be sending this surface is not delivered
    // even if it arrives: the window's allow-list is checked on both sides.
    if (!message || typeof message.event !== "string" || !events.has(message.event)) return;
    for (const listener of [...(listeners.get(message.event) ?? [])]) {
      try {
        listener(message.payload);
      } catch {
        // One bad subscriber must not stop the others from seeing the event.
      }
    }
  });

  return {
    host: "electron",
    surface,
    contractVersion: DESKTOP_CONTRACT_VERSION,
    async invoke(command: string, payload: unknown): Promise<unknown> {
      if (typeof command !== "string" || !commands.has(command)) {
        throw new Error(`${String(command)} is not available to the ${surface} window.`);
      }
      const answer = (await transport.invoke(HOST_COMMAND_CHANNEL, { command, payload })) as HostResult | undefined;
      if (!answer) throw new Error("The Synchord desktop host returned no answer.");
      if (answer.ok) return answer.value;
      // Exactly the host's sentence and nothing around it: the workbench parses
      // a connect failure out of this text, and a prefix would turn the message
      // that says what to fix into a generic spawn failure. A service's code and
      // data ride on the error, for the workbench to name a refusal.
      throw Object.assign(new Error(answer.error), answer.code === undefined ? {} : { code: answer.code, data: answer.data });
    },
    on(event: string, handler: (payload: unknown) => void): () => void {
      if (typeof event !== "string" || !events.has(event) || typeof handler !== "function") {
        return () => undefined;
      }
      let group = listeners.get(event);
      if (!group) {
        group = new Set();
        listeners.set(event, group);
      }
      group.add(handler);
      return () => {
        group?.delete(handler);
      };
    },
  };
}
