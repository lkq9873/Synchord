import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { AgentQuotaWindow } from "./generated/AgentQuotaWindow";
import { LOCALES, uiTextFor, type Locale } from "./i18n";
import { LocaleProvider } from "./locale";
import { QuotaWindows } from "./QuotaWindows";

const RESET_MS = 1788087735 * 1000;
const RESET_ISO = new Date(RESET_MS).toISOString();

function expectedReset(locale: Locale, ms: number): string {
  return new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }).format(ms);
}

function render(quotas: readonly AgentQuotaWindow[], locale: Locale = "en", maxItems?: number): string {
  return renderToStaticMarkup(
    <LocaleProvider locale={locale}>
      <QuotaWindows quotas={quotas} maxItems={maxItems} />
    </LocaleProvider>,
  );
}

describe("QuotaWindows", () => {
  it("renders nothing when no windows are supplied", () => {
    expect(render([])).toBe("");
  });

  it("shows each window's label and used percentage as distinct rows", () => {
    const html = render([
      { label: "Five hour", remainingPercent: 95 },
      { label: "Seven day", remainingPercent: 3 },
    ]);
    expect(html).toContain("5 hours");
    expect(html).toContain("7 days");
    expect(html).toContain("5% used");
    expect(html).toContain("97% used");
  });

  it("marks a window used up as exhausted, and an untouched one not", () => {
    const exhausted = render([{ label: "Five hour", remainingPercent: 0 }]);
    expect(exhausted).toContain("100% used");
    expect(exhausted).toContain("quota-exhausted");
    const full = render([{ label: "Five hour", remainingPercent: 100 }]);
    expect(full).toContain("0% used");
    expect(full).not.toContain("quota-exhausted");
  });

  it("shows unknown when both readings are missing", () => {
    const html = render([{ label: "Five hour" }]);
    expect(html).toContain("5 hours");
    expect(html).toContain("Unknown");
    expect(html).not.toContain("quota-exhausted");
  });

  it("shows a valid used-only reading as it is", () => {
    expect(render([{ label: "Window", usedPercent: 97 }])).toContain("97% used");
    expect(render([{ label: "Window", usedPercent: 0 }])).toContain("0% used");
    const exhausted = render([{ label: "Window", usedPercent: 100 }]);
    expect(exhausted).toContain("100% used");
    expect(exhausted).toContain("quota-exhausted");
  });

  it("prefers the remaining reading and shows its complement as used", () => {
    const html = render([{ label: "Window", usedPercent: 97, remainingPercent: 3 }]);
    expect(html).toContain("97% used");
    expect(html).not.toContain("3% used");
    expect(render([{ label: "Window", usedPercent: 5, remainingPercent: 90 }])).toContain("10% used");
  });

  it("rounds a finite in-range reading the way the service normalizes vendor input", () => {
    expect(render([{ label: "Window", remainingPercent: 57.2 }])).toContain("43% used");
  });

  it.each([
    ["NaN", NaN],
    ["Infinity", Infinity],
    ["negative", -1],
    ["above one hundred", 101],
  ])("treats an %s remaining reading as unknown", (_name, value) => {
    const html = render([{ label: "Window", remainingPercent: value }]);
    expect(html).toContain("Unknown");
    expect(html).not.toContain("quota-exhausted");
  });

  it("treats wrongly typed readings as unknown", () => {
    const quota = { label: "Window", remainingPercent: "50" } as unknown as AgentQuotaWindow;
    expect(render([quota])).toContain("Unknown");
  });

  it("takes a valid used reading when the remaining reading is invalid", () => {
    const html = render([{ label: "Window", usedPercent: 80, remainingPercent: 101 }]);
    expect(html).toContain("80% used");
  });

  it("shows unknown when every supplied reading is invalid", () => {
    const html = render([{ label: "Window", usedPercent: -5, remainingPercent: 200 }]);
    expect(html).toContain("Unknown");
  });

  it("keeps the four-window display bound by default", () => {
    const quotas = Array.from({ length: 6 }, (_, index) => ({ label: `Window ${index + 1}`, remainingPercent: 50 }));
    const html = render(quotas);
    for (const index of [1, 2, 3, 4]) expect(html).toContain(`Window ${index}`);
    expect(html).not.toContain("Window 5");
    expect(html).not.toContain("Window 6");
  });

  it("honors an explicit bound and caps an excessive one", () => {
    const quotas = Array.from({ length: 9 }, (_, index) => ({ label: `Window ${index + 1}`, remainingPercent: 50 }));
    const two = render(quotas, "en", 2);
    expect(two).toContain("Window 1");
    expect(two).toContain("Window 2");
    expect(two).not.toContain("Window 3");
    // The bound is wide enough for an Agent that reports a window per model
    // (Antigravity, fourteen), and still a bound.
    const many = Array.from({ length: 30 }, (_, index) => ({ label: `Window ${index + 1}.`, remainingPercent: 50 }));
    const capped = render(many, "en", 99);
    for (const index of [1, 9, 14, 24]) expect(capped).toContain(`Window ${index}.`);
    expect(capped).not.toContain("Window 25.");
  });

  it.each(LOCALES)("renders a valid ISO reset time in %s", (locale) => {
    const copy = uiTextFor(locale).account;
    const html = render([{ label: "Five hour", remainingPercent: 80, resetsAt: RESET_ISO }], locale);
    expect(html).toContain(copy.quotaResetsAt.replace("{time}", expectedReset(locale, RESET_MS)));
  });

  it.each(LOCALES)("renders a Unix reset time as the same instant in %s", (locale) => {
    const copy = uiTextFor(locale).account;
    const html = render([{ label: "Primary limit", remainingPercent: 43, resetsAt: "Unix 1788087735" }], locale);
    expect(html).toContain(copy.quotaResetsAt.replace("{time}", expectedReset(locale, RESET_MS)));
  });

  it("renders the reset line even when the reading is unknown", () => {
    const future = Date.now() + 86_400_000;
    const html = render([{ label: "Window", resetsAt: new Date(future).toISOString() }]);
    expect(html).toContain("Unknown");
    expect(html).toContain(`Resets ${expectedReset("en", future)}`);
  });

  /** A kept reading, as Muse Code's, leaves no share for a window that has
   *  reset since; it says so, and when the window reset. */
  it("says a window with no share has reset since, once its reset time has passed", () => {
    const html = render([{ label: "Window", resetsAt: RESET_ISO }]);
    expect(html).toContain("Not reported since its reset");
    expect(html).toContain(`Reset ${expectedReset("en", RESET_MS)}`);
    expect(html).not.toContain("Unknown");
    // A share that is known is shown as known, whenever the window resets.
    expect(render([{ label: "Window", remainingPercent: 80, resetsAt: RESET_ISO }])).toContain("20% used");
  });

  it("omits the reset line when no reset time is supplied", () => {
    const html = render([{ label: "Window", remainingPercent: 80 }]);
    expect(html).not.toContain("Resets");
  });

  it.each([
    ["free text", "tomorrow for person@example.com"],
    ["empty text", ""],
    ["blank text", "   "],
    ["non-numeric Unix", "Unix soon"],
    ["negative Unix", "Unix -5"],
    ["bare digits", "1788087735"],
    ["impossible date", "2026-13-99T99:99:99Z"],
  ])("never fabricates a reset time from %s", (_name, resetsAt) => {
    const html = render([{ label: "Window", remainingPercent: 80, resetsAt }]);
    expect(html).not.toContain("Resets");
    expect(html).not.toContain(expectedReset("en", 0));
  });

  it("shows a passed reset time as-is without replenishing the reading", () => {
    const past = "Unix 1000000000";
    const pastMs = 1000000000 * 1000;
    const html = render([{ label: "Window", remainingPercent: 0, resetsAt: past }]);
    expect(html).toContain("100% used");
    expect(html).toContain("quota-exhausted");
    expect(html).toContain(expectedReset("en", pastMs));
  });
});
