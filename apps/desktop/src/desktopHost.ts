import {
  DESKTOP_CONTRACT_VERSION,
  DesktopHostUnavailable,
  type DesktopCommand,
  type DesktopCommandPayload,
  type DesktopCommandResult,
  type DesktopEvent,
  type DesktopEventPayload,
  type DesktopHostBridge,
  type DesktopHostKind,
} from "./desktopHostContract";

export { DesktopHostUnavailable };
export type { DesktopCommand, DesktopEvent, DesktopHostKind };

export type Unlisten = () => void;

declare global {
  interface Window {
    synchord?: DesktopHostBridge;
  }
}

interface DesktopHostAdapter {
  readonly kind: DesktopHostKind;
  invoke<C extends DesktopCommand>(command: C, payload: DesktopCommandPayload<C>): Promise<DesktopCommandResult<C>>;
  listen<E extends DesktopEvent>(event: E, handler: (payload: DesktopEventPayload<E>) => void): Promise<Unlisten>;
}

function electronAdapter(bridge: DesktopHostBridge): DesktopHostAdapter {
  return {
    kind: "electron",
    async invoke(command, payload) {
      return (await bridge.invoke(command, payload ?? null)) as DesktopCommandResult<typeof command>;
    },
    async listen(event, handler) {
      return bridge.on(event, (payload) => handler(payload as DesktopEventPayload<typeof event>));
    },
  };
}

/**
 * A page with no desktop host at all: `npm run dev` in a browser tab, and every
 * DOM test.
 *
 * It refuses rather than resolving, because the alternative -- an `invoke` that
 * quietly answers `undefined` -- is how a workbench ends up showing a connected
 * session that does not exist.
 */
const absentAdapter: DesktopHostAdapter = {
  kind: "absent",
  invoke(command) {
    return Promise.reject(new DesktopHostUnavailable(command, "absent"));
  },
  listen() {
    return Promise.resolve(() => undefined);
  },
};

function detectAdapter(): DesktopHostAdapter {
  if (typeof window === "undefined") return absentAdapter;
  const bridge = window.synchord;
  if (bridge && bridge.host === "electron") {
    if (bridge.contractVersion !== DESKTOP_CONTRACT_VERSION) {
      // A packaged preview launched against a stale `dist`. Half-working is
      // worse than refusing: the commands that still match would connect real
      // sessions the rest of the workbench cannot drive.
      throw new Error(
        `Synchord's desktop host speaks contract ${bridge.contractVersion}, this workbench speaks ${DESKTOP_CONTRACT_VERSION}. Rebuild the preview.`,
      );
    }
    return electronAdapter(bridge);
  }
  return absentAdapter;
}

let adapter: DesktopHostAdapter | undefined;

function host(): DesktopHostAdapter {
  adapter ??= detectAdapter();
  return adapter;
}

/** Test seam: forget which host was detected. */
export function resetDesktopHost(): void {
  adapter = undefined;
}

export function desktopHostKind(): DesktopHostKind {
  return host().kind;
}

export function invokeHost<C extends DesktopCommand>(
  command: C,
  payload: DesktopCommandPayload<C>,
): Promise<DesktopCommandResult<C>> {
  return host().invoke(command, payload);
}

export function listenHost<E extends DesktopEvent>(
  event: E,
  handler: (payload: DesktopEventPayload<E>) => void,
): Promise<Unlisten> {
  return host().listen(event, handler);
}

/**
 * For the actions the workbench can do without.
 *
 * The companion projection, window visibility and navigation are host features
 * a plain browser preview does not have, and the workbench already treats their
 * absence as normal. This keeps that tolerance in one named place instead of
 * six bare `catch {}` blocks that would also swallow a real failure silently.
 */
export async function invokeOptionalHost<C extends DesktopCommand>(
  command: C,
  payload: DesktopCommandPayload<C>,
  fallback: DesktopCommandResult<C>,
): Promise<DesktopCommandResult<C>> {
  try {
    return await host().invoke(command, payload);
  } catch {
    return fallback;
  }
}
