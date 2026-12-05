import { useRef, type CSSProperties } from "react";

import { AgentAvatar, accentColors, agentDefaultColors } from "./AgentIdentity";
import type { AgentAccent, AgentAvatarStyle, AgentPresentationPreference } from "./desktopSettings";
import type { AgentKind } from "./generated/AgentKind";
import { useUiText } from "./locale";

const ACCENTS = Object.keys(accentColors) as AgentAccent[];
const STYLES: AgentAvatarStyle[] = ["glyph", "initials", "bitmap"];

/**
 * How an Agent is shown -- its alias, colour and avatar -- edited in place
 * under its row. Reported from use: every Agent carried three
 * full-width selects, and the avatar was split between a style select there
 * and a second list of every Agent further down to choose the image. The
 * choices are now what they look like: swatches, and the three avatars side
 * by side, the picture among them.
 */
export function AgentLookEditor({ agent, name, presentation, image, onChange, onChooseImage, onRemoveImage }: {
  agent: AgentKind;
  name: string;
  presentation: AgentPresentationPreference;
  /** The picture chosen for this Agent, if any. */
  image?: string;
  onChange: (patch: Partial<AgentPresentationPreference>) => void;
  onChooseImage: (file: File | undefined) => void;
  onRemoveImage: () => void;
}) {
  const text = useUiText().settings;
  const file = useRef<HTMLInputElement>(null);
  const shown = presentation.alias.trim() || name;
  const styleName = { glyph: text.productGlyph, initials: text.initials, bitmap: text.bitmap };
  return <div className="agent-look-editor">
    <label className="agent-look-field">
      <span>{text.aliasLabel}</span>
      <input aria-label={text.aliasOf(name)} maxLength={80} onChange={(event) => onChange({ alias: event.target.value })} placeholder={name} value={presentation.alias} />
    </label>
    <div className="agent-look-field">
      <span id={`${agent}-look-color`}>{text.colorLabel}</span>
      <div aria-labelledby={`${agent}-look-color`} className="agent-look-swatches" role="radiogroup">
        {ACCENTS.map((accent) => <button
          aria-checked={presentation.accent === accent}
          aria-label={text.accents[accent]}
          className="agent-look-swatch"
          key={accent}
          onClick={() => onChange({ accent })}
          role="radio"
          style={{ "--swatch": accentColors[accent] ?? agentDefaultColors[agent] } as CSSProperties}
          title={text.accents[accent]}
          type="button"
        />)}
      </div>
    </div>
    <div className="agent-look-field">
      <span id={`${agent}-look-avatar`}>{text.avatarLabel}</span>
      <div className="agent-look-avatar-choices">
        <div aria-labelledby={`${agent}-look-avatar`} className="agent-look-avatars" role="radiogroup">
          {STYLES.map((style) => {
            // The picture is chosen before it can be the avatar.
            const needsPicture = style === "bitmap" && !image;
            return <button
              aria-checked={presentation.avatarStyle === style && !needsPicture}
              aria-label={needsPicture ? text.uploadImage : styleName[style]}
              className="agent-look-avatar"
              key={style}
              onClick={() => needsPicture ? file.current?.click() : onChange({ avatarStyle: style })}
              role="radio"
              type="button"
            >
              {needsPicture
                ? <span aria-hidden="true" className="agent-look-add">+</span>
                : <AgentAvatar agent={agent} bitmapSrc={image} label={shown} presentation={{ ...presentation, avatarStyle: style }} size={36} />}
              <small>{needsPicture ? text.uploadImage : styleName[style]}</small>
            </button>;
          })}
        </div>
        <div className="agent-look-image-actions">
          {image && <button className="button ghost compact" onClick={() => file.current?.click()} type="button">{text.replaceImage}</button>}
          {image && <button className="button ghost compact" onClick={onRemoveImage} type="button">{text.removeImage}</button>}
          <small>{text.imageHint}</small>
        </div>
        <input accept="image/png,image/jpeg,image/webp" aria-label={text.avatarImageOf(name)} hidden onChange={(event) => { onChooseImage(event.target.files?.[0]); event.currentTarget.value = ""; }} ref={file} type="file" />
      </div>
    </div>
  </div>;
}
