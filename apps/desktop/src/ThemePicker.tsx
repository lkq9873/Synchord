import type { CSSProperties } from "react";

import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { BUILTIN_SKINS, contrastRatio, type SkinPackage, type SkinPalette } from "./skinPackages";

type Group = "colors" | "agents" | "imported";

/**
 * The built-in shelf: the colours, round the colour wheel, and the Agents'
 * own themes in the Agents' order. Neutral and colourful were two groups
 * before, a split the user saw no use for. Fourteen colours are
 * two full rows of the settings dialog at its usual width.
 */
const GROUPS: ReadonlyArray<readonly [Group, readonly string[]]> = [
  ["colors", ["white", "cloud", "paper", "crimson", "clay", "amber", "jade", "teal", "sky", "mist", "wisteria", "plum", "blossom", "high_contrast"]],
  ["agents", ["gia", "clara", "mira", "greta", "vera"]],
];

/**
 * The color themes as small windows drawn in their own colors, so a shelf of
 * nineteen stays scannable: a list of names and three swatches each could not
 * say what a theme looks like. Each window shows the light or dark palette
 * the reader is in now.
 *
 * A person's own themes -- made from a colour, or imported -- are the last
 * group. With `onMake` it is always there and ends in the tile that makes
 * one; with `onRemove` each of them can be taken off the shelf by itself.
 */
export function ThemePicker({ skins, activeId, mode, onSelect, onMake, making = false, onRemove }: {
  skins: readonly SkinPackage[];
  activeId: string;
  mode: "dark" | "light";
  onSelect: (id: string) => void;
  onMake?: () => void;
  making?: boolean;
  onRemove?: (id: string) => void;
}) {
  const text = useUiText().customization;
  const builtIn = new Set(BUILTIN_SKINS.map((skin) => skin.id));
  const placed = new Set(GROUPS.flatMap(([, ids]) => ids));
  const sections: Array<[Group, SkinPackage[]]> = GROUPS.map(([group, ids]) => [
    group,
    ids.map((id) => skins.find((skin) => skin.id === id)).filter((skin): skin is SkinPackage => Boolean(skin)),
  ]);
  // A built-in no group names yet still shows, rather than going missing.
  sections[0][1].push(...skins.filter((skin) => builtIn.has(skin.id) && !placed.has(skin.id)));
  sections.push(["imported", skins.filter((skin) => !builtIn.has(skin.id))]);
  return (
    <div aria-label={text.skins} className="theme-picker" role="radiogroup">
      {sections.filter(([group, list]) => list.length > 0 || (group === "imported" && onMake)).map(([group, list]) => (
        <section aria-label={text.skinGroups[group]} className="theme-group" key={group}>
          <h4>{text.skinGroups[group]}</h4>
          <div className="theme-grid">
            {list.map((skin) => {
              const label = (group !== "imported" && text.skinNames[skin.id]) || skin.name;
              const card = <ThemeCard active={skin.id === activeId} key={skin.id} label={label} mode={mode} onSelect={onSelect} skin={skin} />;
              return group === "imported" && onRemove ? (
                <div className="theme-card-slot" key={skin.id}>
                  {card}
                  <button aria-label={text.removeSkin(label)} className="theme-card-remove" onClick={() => onRemove(skin.id)} title={text.removeSkin(label)} type="button"><Icon name="close" size={12} /></button>
                </div>
              ) : card;
            })}
            {group === "imported" && onMake && (
              <button aria-expanded={making} className="theme-card theme-card-make" onClick={onMake} type="button">
                <span aria-hidden="true" className="theme-preview theme-preview-make"><Icon name="plus" size={18} /></span>
                <span className="theme-name"><span>{text.makeSkin}</span></span>
              </button>
            )}
          </div>
        </section>
      ))}
    </div>
  );
}

/**
 * A window in a theme's own colours: its sidebar, a few lines, and the
 * composer as the workbench draws it -- a card with a crisp edge and nothing
 * of the accent in it, since the send button stopped being a disc of it. The theme's colour shows in the sidebar's first line.
 */
export function ThemePreview({ palette, className = "" }: { palette: SkinPalette; className?: string }) {
  // The composer's ground is the lighter of the two it can take: the field's
  // in a light palette, the raised one in a dark (`--composer-ground`).
  const lightness = (color: string) => contrastRatio(color, "#000000");
  const composer = lightness(palette.input) >= lightness(palette.panelRaised) ? palette.input : palette.panelRaised;
  const colors = {
    "--tp-bg": palette.panel,
    "--tp-side": palette.sidebar,
    "--tp-panel": composer,
    "--tp-line": palette.borderSubtle,
    "--tp-edge": palette.borderStrong,
    "--tp-text": palette.textPrimary,
    "--tp-muted": palette.textMuted,
    "--tp-accent": palette.accent,
  } as CSSProperties;
  return (
    <span aria-hidden="true" className={`theme-preview${className ? ` ${className}` : ""}`} style={colors}>
      <span className="theme-preview-side"><i /><i /><i /></span>
      <span className="theme-preview-main"><i /><i /><span className="theme-preview-composer" /></span>
    </span>
  );
}

function ThemeCard({ skin, label, active, mode, onSelect }: {
  skin: SkinPackage;
  label: string;
  active: boolean;
  mode: "dark" | "light";
  onSelect: (id: string) => void;
}) {
  return (
    <label className={`theme-card${active ? " is-active" : ""}`} data-skin={skin.id}>
      <input checked={active} className="visually-hidden" name="active-skin" onChange={() => onSelect(skin.id)} type="radio" />
      <ThemePreview palette={skin.palettes[mode]} />
      <span className="theme-name"><span>{label}</span>{active && <Icon name="check" size={14} />}</span>
    </label>
  );
}
