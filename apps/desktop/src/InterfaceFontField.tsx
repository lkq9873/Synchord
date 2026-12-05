import { useEffect, useId, useMemo, useState } from "react";

import type { AppearancePreferences } from "./desktopSettings";
import { useLocale, useUiText } from "./locale";
import { cleanFontName, effectiveUiFont, fontInstalled, localFontFamilies, offeredUiFonts, type UiFontFamily } from "./uiFonts";

/**
 * Settings > Appearance: the interface's font. The list holds the choices
 * this computer can show (`offeredUiFonts`); "another font" opens a field for
 * any installed font's name, with the computer's families to pick from where
 * the host lets the page list them. A name that matches nothing is said to,
 * and the system font shows meanwhile.
 */
export function InterfaceFontField({ family, custom, onChange }: {
  family: UiFontFamily; custom: string; onChange: (patch: Partial<AppearancePreferences>) => void;
}) {
  const text = useUiText().settings;
  const locale = useLocale();
  const listId = useId();
  // A choice this language does not offer reads as the system font here.
  const shown = effectiveUiFont(family, locale);
  const offered = useMemo(() => offeredUiFonts(shown, locale), [shown, locale]);
  const [families, setFamilies] = useState<string[]>();
  const [draft, setDraft] = useState(custom);
  // What is typed is kept as typed (a space before the next word); the saved
  // name replaces it only when it is another name altogether.
  useEffect(() => { setDraft((current) => cleanFontName(current) === custom ? current : custom); }, [custom]);
  // Chromium lists fonts only after a gesture, so the list is asked for when
  // the person turns to the field, once.
  const load = () => { if (!families) void localFontFamilies().then((found) => { if (found) setFamilies(found); }); };
  const name = cleanFontName(draft);
  const missing = shown === "custom" && name !== "" && fontInstalled(name) === false;
  const label: Record<UiFontFamily, string> = {
    system: text.system, noto_sans: text.fontNotoSans, dengxian: text.fontDengXian, misans: "MiSans",
    yu_gothic: text.fontYuGothic, meiryo: text.fontMeiryo, biz_ud: text.fontBizUd, segoe_ui: "Segoe UI",
    serif: text.serif, kaiti: text.fontKaiti, custom: text.fontOther,
  };
  return <div className="font-field">
    <label>{text.interfaceFont}<select value={shown} onChange={(event) => {
      const next = event.target.value as UiFontFamily;
      onChange({ uiFontFamily: next });
      if (next === "custom") load();
    }}>{offered.map((id) => <option key={id} value={id}>{label[id]}</option>)}</select></label>
    {shown === "custom" && <>
      <input aria-label={text.fontName} list={listId} maxLength={80} onChange={(event) => { setDraft(event.target.value); onChange({ uiFontCustom: cleanFontName(event.target.value) }); }}
        onFocus={load} placeholder={text.fontNamePlaceholder} spellCheck={false} type="text" value={draft} />
      <datalist id={listId}>{families?.map((item) => <option key={item} value={item} />)}</datalist>
      {missing && <small role="status">{text.fontMissing}</small>}
    </>}
  </div>;
}
