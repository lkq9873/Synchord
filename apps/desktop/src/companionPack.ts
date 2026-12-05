import { useEffect, useState } from "react";

import type { CompanionPackStatus } from "./desktopHostContract";
import { invokeHost, listenHost } from "./desktopHost";
import { isPackPet } from "./companionPacks";

/**
 * A downloaded companion's set as the host has it (companionPacks.ts), kept
 * up to date as it arrives; undefined for a companion the installer carries,
 * and until the host has said.
 */
export function useCompanionPack(pet: string): CompanionPackStatus | undefined {
  const [status, setStatus] = useState<CompanionPackStatus>();
  useEffect(() => {
    setStatus(undefined);
    if (!isPackPet(pet)) return undefined;
    let current = true;
    let unlisten: (() => void) | undefined;
    listenHost("companion-pack", (next) => { if (current && next.pet === pet) setStatus(next); })
      .then((stop) => { if (current) unlisten = stop; else stop(); }, () => undefined);
    // What an event already said is newer than this answer.
    invokeHost("companionPackStatus", { pet })
      .then((next) => { if (current) setStatus((now) => now ?? next); }, () => undefined);
    return () => { current = false; unlisten?.(); };
  }, [pet]);
  return status;
}

/** A size as the chooser says it: whole megabytes. */
export function megabytes(bytes: number): string {
  return `${wholeMegabytes(bytes)} MB`;
}

/** Whole megabytes, at least one: a set is never said to be nothing. */
export function wholeMegabytes(bytes: number): number {
  return Math.max(1, Math.round(bytes / 1e6));
}
