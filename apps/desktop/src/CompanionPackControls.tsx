import { invokeHost } from "./desktopHost";
import { megabytes, useCompanionPack } from "./companionPack";
import { packBytes, type PackPet } from "./companionPacks";
import { useUiText } from "./locale";

/**
 * Choosing a companion whose clips are downloaded (companionPacks.ts): her size on the button, chosen at once and fetched,
 * standing still until her set is here; its progress with a way to stop it;
 * why it stopped, and trying again; and a downloaded set deleted from this
 * computer while another companion is worn.
 */
export function CompanionPackControls({ pet, name, chosen, onChoose }: { pet: PackPet; name: string; chosen: boolean; onChoose: () => void }) {
  const text = useUiText();
  const copy = text.companionPack;
  const status = useCompanionPack(pet);
  const size = megabytes(status?.bytes ?? packBytes(pet));
  const ask = (command: "companionPackDownload" | "companionPackCancel" | "companionPackRemove") => void invokeHost(command, { pet }).catch(() => undefined);
  if (status?.state === "downloading") {
    return <div className="pet-pack">
      <progress aria-label={copy.progress(name)} max={status.bytes} value={status.received} />
      <span className="pet-pack-line">{copy.downloading(megabytes(status.received), size)}</span>
      <button className="button ghost compact" onClick={() => ask("companionPackCancel")} type="button">{copy.cancel}</button>
    </div>;
  }
  if (status?.state === "ready") {
    return <div className="pet-pack">
      <button className="button secondary compact" disabled={chosen} onClick={onChoose} type="button">{chosen ? text.customization.selected : text.customization.select}</button>
      {!chosen && <button className="button ghost compact" onClick={() => ask("companionPackRemove")} type="button">{copy.remove(size)}</button>}
    </div>;
  }
  return <div className="pet-pack">
    {status?.state === "failed" && <p className="settings-error" role="alert">{copy.failed(status.error ?? "")}</p>}
    <button className="button secondary compact" disabled={!status} onClick={() => { ask("companionPackDownload"); if (!chosen) onChoose(); }} type="button">
      {status?.state === "failed" ? copy.retry(size) : chosen ? copy.download(size) : copy.downloadAndChoose(size)}
    </button>
    <small className="pet-pack-line">{copy.note}</small>
  </div>;
}
