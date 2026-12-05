/**
 * The desktop's `rpc.ts`, as the phone build gives it to the conversation
 * components the phone reuses (`vite.phone.config.ts`): their reads of tool
 * images, outputs and tasks go through the gateway, whose allowlist decides.
 * The rest of the desktop's transport is kept, and refuses as it does outside
 * a desktop host.
 */
import { currentGateway } from "./current";

export * from "../rpc";

export function callAgentd<T>(method: string, params: unknown): Promise<T> {
  const gateway = currentGateway();
  if (!gateway) return Promise.reject(new Error("This phone is not paired with Synchord."));
  return gateway.rpc<T>(method, (params ?? {}) as Record<string, unknown>);
}
