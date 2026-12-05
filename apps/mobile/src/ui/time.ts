import type { Locale } from "../../../desktop/src/i18n";
import type { RelativeWords } from "../../../desktop/src/quotaReadings";

const WEEKDAYS: Record<Locale, string[]> = {
  "zh-Hans": ["周日", "周一", "周二", "周三", "周四", "周五", "周六"],
  en: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
  ja: ["日曜", "月曜", "火曜", "水曜", "木曜", "金曜", "土曜"],
};
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/**
 * When something last happened, as a conversation list says it: "just now",
 * minutes, hours, yesterday, a weekday, then a date. Written out by hand
 * because Hermes does not ship `Intl.RelativeTimeFormat`.
 */
export function whenWords(locale: Locale, then: number, now = Date.now()): string {
  const minutes = Math.floor((now - then) / 60000);
  if (minutes < 1) return locale === "zh-Hans" ? "刚刚" : locale === "ja" ? "たった今" : "now";
  if (minutes < 60) return locale === "zh-Hans" ? `${minutes} 分钟` : locale === "ja" ? `${minutes}分前` : `${minutes}m`;
  const date = new Date(then), today = new Date(now);
  const startOfToday = new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime();
  const hours = Math.floor(minutes / 60);
  if (then >= startOfToday || hours < 6) return locale === "zh-Hans" ? `${hours} 小时` : locale === "ja" ? `${hours}時間前` : `${hours}h`;
  const days = Math.ceil((startOfToday - then) / 86400000);
  if (days <= 1) return locale === "zh-Hans" ? "昨天" : locale === "ja" ? "昨日" : "Yesterday";
  if (days < 7) return WEEKDAYS[locale][date.getDay()];
  return dateWords(locale, date, today);
}

function dateWords(locale: Locale, date: Date, today: Date): string {
  const sameYear = date.getFullYear() === today.getFullYear();
  if (locale === "en") return `${MONTHS[date.getMonth()]} ${date.getDate()}${sameYear ? "" : `, ${date.getFullYear()}`}`;
  return `${sameYear ? "" : `${date.getFullYear()}年`}${date.getMonth() + 1}月${date.getDate()}日`;
}

const UNITS: Record<Locale, Record<"minute" | "hour" | "day", string>> = {
  "zh-Hans": { minute: "分钟", hour: "小时", day: "天" },
  en: { minute: "minute", hour: "hour", day: "day" },
  ja: { minute: "分", hour: "時間", day: "日" },
};

/**
 * "in 3 hours" or "3 hours ago", for when an allowance resets (the desktop's
 * `resetIn`), by hand for the same reason: the sheet that asked Hermes for
 * an Intl.RelativeTimeFormat closed the app.
 */
export function relativeWords(locale: Locale): RelativeWords {
  return {
    format(value, unit) {
      const count = Math.abs(value), ahead = value >= 0, word = UNITS[locale][unit];
      if (locale === "zh-Hans") return `${count} ${word}${ahead ? "后" : "前"}`;
      if (locale === "ja") return `${count}${word}${ahead ? "後" : "前"}`;
      const words = `${count} ${word}${count === 1 ? "" : "s"}`;
      return ahead ? `in ${words}` : `${words} ago`;
    },
  };
}

/** When a reading was taken: the time on its day, with the date before it on another day. */
export function clockWords(locale: Locale, at: number, now = Date.now()): string {
  const date = new Date(at), today = new Date(now);
  const time = `${date.getHours()}:${String(date.getMinutes()).padStart(2, "0")}`;
  if (date.getFullYear() === today.getFullYear() && date.getMonth() === today.getMonth() && date.getDate() === today.getDate()) return time;
  return `${dateWords(locale, date, today)}${locale === "en" ? "," : ""} ${time}`;
}
