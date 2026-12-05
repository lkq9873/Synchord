import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { TurnRetryNotice } from "./TurnRetryNotice";
import { LocaleProvider } from "./locale";
import type { Locale } from "./i18n";

describe("native retry notice", () => {
  it.each(["en", "zh-Hans", "ja"] as Locale[])("shows the native reason and scheduled wait in %s without a send action", (locale) => {
    const html = renderToStaticMarkup(<LocaleProvider locale={locale}><TurnRetryNotice retry={{type:"turn_retry_scheduled",attempt:1,next_attempt:2,max_attempts:5,delay_ms:60000,reason:"HTTP 503 service unavailable"}} /></LocaleProvider>);
    expect(html).toContain('role="status"');
    expect(html).toContain("2/5");
    expect(html).toContain("60");
    expect(html).toContain("HTTP 503 service unavailable");
    expect(html).not.toContain("<button");
  });
});
