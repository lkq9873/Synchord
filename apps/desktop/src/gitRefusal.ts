import type { GitErrorData } from "./generated/GitErrorData";

/**
 * Git refusing a folder whose owner it does not trust, as Windows Git does a
 * WSL folder opened as a Windows project: the
 * service names it in the error's data, beside Git's own words, which say
 * the exact `safe.directory` line to add. Those words, or none for any other
 * failure.
 */
export function gitDistrust(cause: unknown): string | undefined {
  const data = (cause as { data?: Partial<GitErrorData> } | null | undefined)?.data;
  if (data?.kind !== "dubious_ownership") return undefined;
  const said = cause instanceof Error ? cause.message : String(cause);
  return (/^remote RPC error -?\d+: ([\s\S]*)$/.exec(said)?.[1] ?? said).trim();
}
