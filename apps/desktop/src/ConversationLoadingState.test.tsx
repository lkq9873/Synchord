import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { ConversationLoadingState } from "./ConversationLoadingState";

describe("ConversationLoadingState", () => {
  it("announces an immediate saved-session loading state", () => {
    const html = renderToStaticMarkup(<ConversationLoadingState />);
    expect(html).toContain("role=\"status\"");
    expect(html).toContain("aria-live=\"polite\"");
    expect(html).toContain("Opening conversation…");
    expect(html).toContain("Restoring the saved transcript");
  });
});
