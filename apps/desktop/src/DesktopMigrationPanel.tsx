import { useRef, useState } from "react";
import { InfoTip } from "./InfoTip";
import { DESKTOP_MIGRATION_COPY, desktopDataErrorText, type Locale } from "./i18n";
import { DesktopDataError } from "./desktopDataErrors";
import { desktopHostKind } from "./desktopHost";
import { applyMigration, browserMigrationIO, exportMigration, inspectMigration, interruptedMigrationHere, MIGRATION_MAX_BYTES, readMigrationBackup, recoverInterruptedMigration, type MigrationPlan } from "./desktopMigration";

function download(value: unknown, name: string): void {
  const url = URL.createObjectURL(new Blob([JSON.stringify(value, null, 2)], { type: "application/json" }));
  const anchor = document.createElement("a"); anchor.href = url; anchor.download = name;
  document.body.append(anchor); anchor.click(); anchor.remove();
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
}

export function DesktopMigrationPanel({ locale, connected }: { locale: Locale; connected: boolean }) {
  const copy = DESKTOP_MIGRATION_COPY[locale]; const fileInput = useRef<HTMLInputElement>(null);
  const [plan, setPlan] = useState<MigrationPlan>(); const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string>(); const [error, setError] = useState<string>();
  const running = useRef(false);
  const [skipped, setSkipped] = useState<string[]>([]);
  // Read once, on the first render: an import that never finished is a fact
  // about the profile as it was found, not something this panel can change
  // except by recovering from it.
  const [interrupted, setInterrupted] = useState(interruptedMigrationHere);
  async function run(action: () => Promise<void>) {
    if (running.current) return;
    running.current = true; setBusy(true); setError(undefined); setMessage(undefined);
    try { await action(); } catch (failure) { setError(`${copy.failed}: ${desktopDataErrorText(locale, failure)}`); }
    finally { running.current = false; setBusy(false); }
  }
  return <section className="settings-card">
    {/* One line; the rest, and what importing needs, behind an (i). */}
    <h3>{copy.title}</h3><p className="settings-explainer">{copy.help}<InfoTip>{copy.helpMore} {copy.offline}</InfoTip></p>
    {interrupted && <div className="settings-warning" role="alert">
      <p>{copy.interrupted}</p>
      {interrupted.startedAt && <p>{copy.started}: {interrupted.startedAt}</p>}
      {interrupted.source && <p>{copy.source}: {interrupted.source}</p>}
      <button className="button primary" disabled={busy || connected} onClick={() => void run(async () => {
        await recoverInterruptedMigration(browserMigrationIO());
        setInterrupted(undefined);
        window.location.reload();
      })} type="button">{copy.recover}</button>
    </div>}
    <div className="settings-actions">
      <button className="button secondary" disabled={busy} onClick={() => void run(async () => {
        const exported = await exportMigration(browserMigrationIO(), `${document.title} (${desktopHostKind()}, ${location.origin})`);
        download(exported.document, "Synchord-desktop-data.json"); setSkipped(exported.skipped);
        setMessage(`${copy.saved}: ${exported.document.entries.length} ${copy.count}`);
      })} type="button">{copy.export}</button>
      <button className="button secondary" disabled={busy || connected} onClick={() => fileInput.current?.click()} title={connected ? copy.offline : undefined} type="button">{copy.import}</button>
      <button className="button ghost" disabled={busy} onClick={() => void run(async () => {
        const backup = await readMigrationBackup();
        if (!backup) throw new DesktopDataError("noBackup");
        download(backup, "Synchord-desktop-backup.json");
      })} type="button">{copy.backup}</button>
      <input ref={fileInput} type="file" hidden accept="application/json,.json" onChange={(event) => {
        const file = event.currentTarget.files?.[0]; event.currentTarget.value = ""; setPlan(undefined);
        if (file) void run(async () => {
          if (file.size > MIGRATION_MAX_BYTES) throw new DesktopDataError("tooLarge");
          const next = inspectMigration(await file.text()); setPlan(next); setSkipped(next.skipped);
        });
      }} />
    </div>
    {plan && <div role="status">
      <p>{copy.ready}: {plan.document.entries.length} {copy.count}</p>
      <p>{copy.source}: {plan.document.source}</p>
      {plan.document.removeKeys && <p>{copy.restore}</p>}
      {plan.retired.length > 0 && <p>{copy.retired}: {plan.retired.join(", ")}</p>}
      {plan.customPetLeftOut && <p>{copy.petLeftOut}</p>}
      <button className="button primary" disabled={busy || connected} onClick={() => void run(async () => {
        await applyMigration(plan, browserMigrationIO()); window.location.reload();
      })} type="button">{copy.apply}</button>
    </div>}
    {skipped.length > 0 && <details><summary>{copy.skipped}: {skipped.length}</summary><ul>{skipped.map((item, index) => <li key={index}>{item === "$invalidEntry" ? copy.invalidEntry : item}</li>)}</ul></details>}
    {message && <p role="status">{message}</p>}{error && <p role="alert">{error}</p>}
  </section>;
}
