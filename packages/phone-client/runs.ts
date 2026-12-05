import type { PhoneRunView } from "../../apps/desktop/src/phoneContract";

/**
 * One collaboration run as the desktop's `run.read` gives it: its record,
 * diffs left out and its longest words cut, which `trimmed` says. Only the
 * shape a phone's pages read is checked; what the run holds is the desktop
 * service's.
 */
export function readRunView(value: unknown, runId: string): PhoneRunView {
  const bad = () => { throw new Error("The desktop returned an invalid collaboration run."); };
  if (!value || typeof value !== "object" || Array.isArray(value)) bad();
  const view = value as Record<string, unknown>;
  const run = view.run as Record<string, unknown> | undefined;
  if (!run || typeof run !== "object" || run.runId !== runId || typeof run.status !== "string" || typeof run.task !== "string"
    || !Array.isArray(run.members) || !Number.isSafeInteger(run.version) || typeof view.trimmed !== "boolean") bad();
  for (const member of run!.members as unknown[]) {
    const m = member as Record<string, unknown> | null;
    if (!m || typeof m.memberId !== "string" || !m.selection || typeof (m.selection as Record<string, unknown>).agent !== "string" || typeof m.status !== "string") bad();
  }
  return view as unknown as PhoneRunView;
}
