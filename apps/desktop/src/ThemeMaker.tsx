import { useEffect, useMemo, useRef, useState } from "react";

import { useUiText } from "./locale";
import { colorFromText, GROUND_TINTS, skinFromColor, type GroundTint } from "./skinFromColor";
import type { SkinPackage } from "./skinPackages";
import { ThemePreview } from "./ThemePicker";

/** Colours the shelf does not have, to start from: a press, not a commitment. */
const SUGGESTIONS = ["#764d30", "#8c2f45", "#c2571f", "#a16207", "#1f5c45", "#0e7490", "#1e3a8a", "#7c5cbf", "#475569", "#1c1c1c"] as const;

/**
 * A theme from one colour, made in place under the picker: the colour, how
 * much of it the grounds take, and a name. Both versions are drawn as the
 * colour moves, because the light one deepens a pale colour and the dark one
 * raises a deep one, and a person should see that before keeping it.
 *
 * `onSave` answers with what went wrong, or nothing when the theme is kept.
 */
export function ThemeMaker({ onSave, onClose }: {
  onSave: (skin: SkinPackage) => string | undefined;
  onClose: () => void;
}) {
  const uiText = useUiText();
  const copy = uiText.customization;
  const [text, setText] = useState<string>(SUGGESTIONS[0]);
  const [color, setColor] = useState<string>(SUGGESTIONS[0]);
  const [tint, setTint] = useState<GroundTint>("quiet");
  const [name, setName] = useState("");
  const [error, setError] = useState<string>();
  const skin = useMemo(() => skinFromColor(color, tint, name), [color, tint, name]);
  const panel = useRef<HTMLElement>(null);
  // It opens under a long shelf, usually below the fold of the dialog.
  useEffect(() => { panel.current?.scrollIntoView?.({ block: "nearest" }); }, []);

  function choose(value: string) {
    setText(value);
    setColor(value);
    setError(undefined);
  }

  function type(value: string) {
    setText(value);
    const read = colorFromText(value);
    if (read) setColor(read);
    setError(undefined);
  }

  function save() {
    if (!colorFromText(text) || !skin) {
      setError(copy.skinInvalidColor);
      return;
    }
    setError(onSave(skin));
  }

  return (
    <section aria-label={copy.makeTitle} className="theme-maker" ref={panel}>
      <h4>{copy.makeTitle}</h4>
      <div className="theme-maker-body">
        <div className="theme-maker-fields">
          <div className="theme-maker-field">
            <span className="theme-maker-label" id="theme-maker-color">{copy.makeColor}</span>
            <div className="theme-maker-color">
              <input aria-label={copy.makeColorPick} className="theme-maker-well" onChange={(event) => choose(event.target.value)} type="color" value={color} />
              <input aria-invalid={Boolean(error)} aria-label={copy.makeColorValue} autoFocus className="theme-maker-value" maxLength={7} onChange={(event) => type(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") save(); }} spellCheck={false} type="text" value={text} />
              <div aria-label={copy.makeSuggestions} className="theme-maker-suggestions" role="group">
                {SUGGESTIONS.map((value) => (
                  <button aria-label={value} aria-pressed={value === color} className="theme-maker-swatch" key={value} onClick={() => choose(value)} style={{ background: value }} title={value} type="button" />
                ))}
              </div>
            </div>
          </div>
          <div aria-labelledby="theme-maker-tint" className="theme-maker-field" role="radiogroup">
            <span className="theme-maker-label" id="theme-maker-tint">{copy.makeTint}</span>
            <div className="theme-maker-tints">
              {GROUND_TINTS.map((value) => (
                <label className={`theme-maker-tint${value === tint ? " is-active" : ""}`} key={value}>
                  <input checked={value === tint} className="visually-hidden" name="theme-maker-tint" onChange={() => setTint(value)} type="radio" />
                  {copy.makeTints[value]}
                </label>
              ))}
            </div>
          </div>
          <label className="theme-maker-field">
            <span className="theme-maker-label">{copy.makeName}</span>
            <input maxLength={40} onChange={(event) => setName(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") save(); }} placeholder={color} type="text" value={name} />
          </label>
        </div>
        {skin && (
          <div className="theme-maker-previews">
            <figure><ThemePreview className="is-large" palette={skin.palettes.light} /><figcaption>{uiText.settings.light}</figcaption></figure>
            <figure><ThemePreview className="is-large" palette={skin.palettes.dark} /><figcaption>{uiText.settings.dark}</figcaption></figure>
          </div>
        )}
      </div>
      <p className="settings-explainer">{copy.makeHelp}</p>
      {error && <div className="connection-notice error" role="alert">{error}</div>}
      <div className="settings-actions">
        <button className="button primary" onClick={save} type="button">{copy.makeSave}</button>
        <button className="button ghost" onClick={onClose} type="button">{copy.makeCancel}</button>
      </div>
    </section>
  );
}
