import { invokeHost } from "./desktopHost";
import type { WebDownload } from "./desktopHostContract";
import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { formatAttachmentSize } from "./attachments";

/**
 * What the panel's own web pages downloaded, newest first: each file
 * with how far it got, one still coming can be cancelled, a finished one
 * shown in its folder. The files are the user's; clearing the list leaves
 * them where they are.
 */
export function WebDownloadsView({ downloads, onError, onCleared }: { downloads: readonly WebDownload[]; onError: (error: unknown) => void; onCleared: () => void }) {
  const text = useUiText().tabs;
  const act = (work: Promise<unknown>) => void work.catch(onError);
  return (
    <section aria-label={text.downloads} className="web-downloads">
      {downloads.length === 0 && <p className="web-history-empty">{text.downloadsEmpty}</p>}
      {downloads.length > 0 && <ul className="web-downloads-list">
        {downloads.map((download) => {
          let host = download.url;
          try { host = new URL(download.url).host; } catch { /* the address as it is */ }
          const progress = download.totalBytes > 0 ? Math.min(100, Math.round(download.receivedBytes / download.totalBytes * 100)) : undefined;
          return <li className={`web-download is-${download.state}`} key={download.id}>
            <Icon name="file" size={16} />
            <div className="web-download-body">
              <strong title={download.filename}>{download.filename}</strong>
              <small>{host} · {download.state === "progressing"
                ? (download.totalBytes > 0 ? `${formatAttachmentSize(download.receivedBytes)} / ${formatAttachmentSize(download.totalBytes)}` : formatAttachmentSize(download.receivedBytes))
                : text.downloadState[download.state]}</small>
              {download.state === "progressing" && <progress aria-label={download.filename} max={100} value={progress} />}
            </div>
            {download.state === "progressing" && <button className="button ghost compact" onClick={() => act(invokeHost("webDownloadCancel", { id: download.id }))} type="button">{text.cancelDownload}</button>}
            {download.state === "completed" && <button className="button ghost compact" onClick={() => act(invokeHost("webDownloadShow", { id: download.id }))} type="button">{text.showInFolder}</button>}
          </li>;
        })}
      </ul>}
      {downloads.some((download) => download.state !== "progressing") && <div className="web-history-footer">
        <button className="button ghost compact" onClick={() => act(invokeHost("webDownloadsClear", undefined).then(onCleared))} type="button">{text.clearDownloads}</button>
      </div>}
    </section>
  );
}
