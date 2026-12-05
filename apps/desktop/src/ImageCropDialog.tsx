import { useState } from "react";

import type { LocalImage } from "./localMedia";
import { cropImageRegion, cropRegion } from "./localMedia";
import { useModalBehavior } from "./modalBehavior";

/**
 * Choose which part of a local image survives.
 *
 * Square for an Agent avatar, and the window's own shape for the workbench
 * background: that one is painted with `background-size: cover`, so without a
 * crop a wide window can only ever show the middle band of a tall picture.
 * `aspect` is width over height, and the output is sized to match it.
 */
export function ImageCropDialog({ image, title, cancelLabel, saveLabel, zoomLabel, horizontalLabel, verticalLabel, aspect = 1, output = { width: 128, height: 128 }, previewShape = "circle", onCancel, onSave }: {
  image: LocalImage;
  aspect?: number;
  output?: { width: number; height: number; maxOutputBytes?: number };
  previewShape?: "circle" | "rect";
  title: string;
  cancelLabel: string;
  saveLabel: string;
  zoomLabel: string;
  horizontalLabel: string;
  verticalLabel: string;
  onCancel: () => void;
  onSave: (image: LocalImage) => void;
}) {
  const [zoom, setZoom] = useState(1);
  const [x, setX] = useState(0.5);
  const [y, setY] = useState(0.5);
  const [saving, setSaving] = useState(false);
  const dialogRef = useModalBehavior(true, onCancel, "avatar-crop");
  const previewWidth = previewShape === "circle" ? 256 : 384;
  const previewHeight = Math.round(previewWidth / aspect);
  const { sx: left, sy: top, width: sourceWidth, height: sourceHeight } = cropRegion(image, { x, y, zoom, aspect });
  return <div className="dialog-backdrop nested-dialog" role="presentation">
    <div aria-modal="true" className="avatar-crop-dialog" ref={dialogRef} role="dialog" tabIndex={-1}>
      <div className="new-session-dialog-heading"><h2>{title}</h2><button aria-label={cancelLabel} className="icon-button" onClick={onCancel} type="button">×</button></div>
      <div className="avatar-crop-preview"><canvas aria-label={title} className={previewShape === "circle" ? undefined : "crop-rect"} height={previewHeight} ref={(canvas) => {
        if (!canvas) return;
        const source = new Image();
        source.onload = () => canvas.getContext("2d")?.drawImage(source, left, top, sourceWidth, sourceHeight, 0, 0, previewWidth, previewHeight);
        source.src = image.dataUrl;
      }} width={previewWidth} /></div>
      <label>{zoomLabel}<input max="3" min="1" onChange={(event) => setZoom(Number(event.target.value))} step="0.05" type="range" value={zoom} /></label>
      <label>{horizontalLabel}<input max="1" min="0" onChange={(event) => setX(Number(event.target.value))} step="0.01" type="range" value={x} /></label>
      <label>{verticalLabel}<input max="1" min="0" onChange={(event) => setY(Number(event.target.value))} step="0.01" type="range" value={y} /></label>
      <div className="dialog-actions"><button className="button ghost" onClick={onCancel} type="button">{cancelLabel}</button><button className="button primary" disabled={saving} onClick={() => {
        setSaving(true);
        void cropImageRegion(image, { x, y, zoom, aspect }, output).then((cropped) => { if (cropped) onSave(cropped); else setSaving(false); });
      }} type="button">{saveLabel}</button></div>
    </div>
  </div>;
}
