import { useUiText } from "../locale";
import { PHONE_LANGUAGES, type PhoneLanguage } from "./phoneLocale";

/** Each language in its own words, so it is found whatever the page shows. */
const NAMES: Record<Exclude<PhoneLanguage, "auto">, string> = { en: "English", "zh-Hans": "简体中文", ja: "日本語" };

/** The page's language, and its notifications': the phone's own, or one chosen here. */
export function LanguagePicker({ value, onChange }: { value: PhoneLanguage; onChange: (language: PhoneLanguage) => void }) {
  const text = useUiText().phone.language;
  return (
    <label className="phone-field phone-language">
      <span>{text.label}</span>
      <select onChange={(event) => onChange(event.target.value as PhoneLanguage)} value={value}>
        {PHONE_LANGUAGES.map((language) => <option key={language} value={language}>{language === "auto" ? text.auto : NAMES[language]}</option>)}
      </select>
    </label>
  );
}
