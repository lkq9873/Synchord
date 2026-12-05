// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";

import { LocaleProvider } from "./locale";
import { RichMessage } from "./RichMessage";

afterEach(cleanup);

// Antigravity's plans write GitHub alerts: the marker was drawn as text.
it("draws a GitHub alert with its kind's name instead of its marker", () => {
  const { container } = render(<LocaleProvider locale="zh-Hans"><RichMessage onOpenReference={() => undefined} workspacePath="/w">{"> [!IMPORTANT]\n> 会话有效期从 1 天延长到 30 天。\n\n> An ordinary quote."}</RichMessage></LocaleProvider>);
  const [alert, plain] = [...container.querySelectorAll("blockquote")];
  expect(alert.getAttribute("data-alert")).toBe("important");
  expect(alert.querySelector(".markdown-alert-label")?.textContent).toBe("重要");
  expect(alert.textContent).not.toContain("[!IMPORTANT]");
  expect(alert.textContent).toContain("会话有效期从 1 天延长到 30 天。");
  expect(plain.hasAttribute("data-alert")).toBe(false);
  expect(plain.querySelector(".markdown-alert-label")).toBeNull();
});
