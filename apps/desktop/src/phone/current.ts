import type { Gateway } from "./gateway";

let current: Gateway | undefined;

/** The paired gateway the reused desktop components call through, if any. */
export function setCurrentGateway(gateway: Gateway | undefined): void {
  current = gateway;
}

export function currentGateway(): Gateway | undefined {
  return current;
}
