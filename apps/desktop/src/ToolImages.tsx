import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { AttachmentSummary } from "./generated/AttachmentSummary";
import type { ToolImage } from "./generated/ToolImage";
import type { ReadToolImageResponse } from "./generated/ReadToolImageResponse";
import { formatAttachmentSize } from "./attachments";
import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd } from "./rpc";

type StoredImage = Extract<ToolImage, { type: "stored" }>;

export function ToolImages({ images, sessionId }: { images: ToolImage[]; sessionId?: string }) {
  const text = useUiText().toolImages;
  return <div className="tool-images" aria-label={text.title}>{images.map((image, index) =>
    image.type === "stored"
      ? <StoredToolImage key={sessionId + ":" + image.imageId} image={image} sessionId={sessionId} index={index} />
      : <p className="tool-image-unavailable" key={index} role="note">{text.unavailable(image.count)} {text.reason[image.reason]}</p>,
  )}</div>;
}

/**
 * An image the conversation keeps, as a URL the page may show: read by its
 * id once `wanted`, checked against what its record says of it, and freed
 * when it goes.
 */
function useStoredImage(image: StoredImage, sessionId: string | undefined, wanted = true) {
  const [attempt, setAttempt] = useState(0);
  const [state, setState] = useState<{ url?: string; failed?: boolean }>({});
  useEffect(() => {
    let disposed = false;
    let objectUrl: string | undefined;
    setState({});
    if (!wanted) return;
    if (!sessionId) { setState({ failed: true }); return; }
    void callAgentd<ReadToolImageResponse>("session.readToolImage", { sessionId, imageId: image.imageId })
      .then((result) => {
        if (disposed) return;
        // Only bounded, session-owned raster bytes may become a browser URL.
        if (result.imageId !== image.imageId || result.mimeType !== image.mimeType || result.byteLen !== image.byteLen
          || !["image/png", "image/jpeg", "image/gif", "image/webp"].includes(result.mimeType)
          || result.byteLen <= 0 || result.byteLen > 5 * 1024 * 1024 || result.dataBase64.length > Math.ceil(5 * 1024 * 1024 / 3) * 4) throw new Error("Invalid image response");
        const bytes = Uint8Array.from(atob(result.dataBase64), (character) => character.charCodeAt(0));
        if (bytes.length !== result.byteLen) throw new Error("Invalid image size");
        objectUrl = URL.createObjectURL(new Blob([bytes], { type: result.mimeType }));
        setState({ url: objectUrl });
      }).catch(() => { if (!disposed) setState({ failed: true }); });
    return () => {
      disposed = true;
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [sessionId, image.imageId, image.mimeType, image.byteLen, attempt, wanted]);
  return { ...state, fail: () => setState({ failed: true }), retry: () => setAttempt((value) => value + 1) };
}

function StoredToolImage({ image, sessionId, index }: { image: StoredImage; sessionId?: string; index: number }) {
  const text = useUiText().toolImages;
  const { retry, fail, ...state } = useStoredImage(image, sessionId);
  const [expanded, setExpanded] = useState(false);
  const label = text.image(index + 1);
  const failed = () => { setExpanded(false); fail(); };
  return <figure className="tool-image">
    {state.failed ? <div className="tool-image-placeholder" role="status"><span>{text.loadFailed}</span><button type="button" className="text-button" onClick={retry}>{text.retry}</button></div>
      : state.url ? <button className="tool-image-preview" type="button" aria-label={text.view(index + 1)} onClick={() => setExpanded(true)}>
        <img src={state.url} alt={label} onError={failed} />
      </button>
        : <div className="tool-image-placeholder" role="status">{text.loading}</div>}
    <figcaption>{label}<span>{image.mimeType.replace("image/", "").toUpperCase()} · {formatAttachmentSize(image.byteLen)}</span></figcaption>
    {expanded && state.url && <ImageDialog url={state.url} label={label} onClose={() => setExpanded(false)} onError={failed} />}
  </figure>;
}

function ImageDialog({ url, label, onClose, onError }: { url: string; label: string; onClose: () => void; onError: () => void }) {
  const text = useUiText();
  const titleId = useId();
  const dialog = useModalBehavior(true, onClose);
  return createPortal(<div className="dialog-backdrop tool-image-backdrop" role="presentation" onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
    <div className="tool-image-dialog" role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1} ref={dialog}>
      <header><strong id={titleId}>{label}</strong><button aria-label={text.common.close} className="dialog-close" onClick={onClose} title={text.common.close} type="button"><Icon name="close" size={14} /></button></header>
      <div className="tool-image-full"><img src={url} alt={label} onError={onError} /></div>
    </div>
  </div>, document.body);
}

/** What a message's attachment is by name, when there is no picture of it to show. */
function AttachmentChip({ attachment }: { attachment: AttachmentSummary }) {
  const text = useUiText().workbench;
  return <span className="message-attachment"><Icon name="paperclip" size={12} /><strong>{attachment.name}</strong><small>{formatAttachmentSize(attachment.sizeBytes)}</small>{attachment.readAsText && <small className="attachment-as-text" title={text.sentAsTextHelp}>{text.sentAsText}</small>}</span>;
}

/** A picture sent with a message, shown in it; read when it comes near the view. */
function SentPicture({ attachment, image, sessionId }: { attachment: AttachmentSummary; image: StoredImage; sessionId?: string }) {
  const text = useUiText().toolImages;
  const frame = useRef<HTMLButtonElement>(null);
  // A long conversation's pictures are not all read at once.
  const [near, setNear] = useState(typeof IntersectionObserver === "undefined");
  useEffect(() => {
    if (near || !frame.current) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) setNear(true);
    }, { rootMargin: "600px" });
    observer.observe(frame.current);
    return () => observer.disconnect();
  }, [near]);
  const { fail, ...state } = useStoredImage(image, sessionId, near);
  const [expanded, setExpanded] = useState(false);
  // Kept no longer, or damaged: its name says what was sent, as before pictures were kept.
  if (state.failed) return <AttachmentChip attachment={attachment} />;
  const failed = () => { setExpanded(false); fail(); };
  return <>
    <button aria-label={text.viewNamed(attachment.name)} className="message-picture" disabled={!state.url} onClick={() => setExpanded(true)} ref={frame} title={attachment.name} type="button">
      {state.url && <img alt={attachment.name} onError={failed} src={state.url} />}
    </button>
    {expanded && state.url && <ImageDialog label={attachment.name} onClose={() => setExpanded(false)} onError={failed} url={state.url} />}
  </>;
}

/**
 * What a message was sent with: its pictures as pictures, where the
 * conversation kept them, and everything else by name and size.
 */
export function MessageAttachments({ attachments, sessionId }: { attachments: AttachmentSummary[]; sessionId?: string }) {
  if (attachments.length === 0) return null;
  const pictures = attachments.filter((attachment) => attachment.image?.type === "stored");
  const named = attachments.filter((attachment) => attachment.image?.type !== "stored");
  return <>
    {pictures.length > 0 && <div className="message-pictures">{pictures.map((attachment) => {
      const image = attachment.image as StoredImage;
      return <SentPicture attachment={attachment} image={image} key={image.imageId} sessionId={sessionId} />;
    })}</div>}
    {named.length > 0 && <div className="message-attachments">{named.map((attachment) => <AttachmentChip attachment={attachment} key={`${attachment.name}:${attachment.sizeBytes}`} />)}</div>}
  </>;
}
