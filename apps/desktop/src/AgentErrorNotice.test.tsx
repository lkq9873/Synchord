import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { AgentErrorNotice } from "./AgentErrorNotice";
import { classifyAgentError } from "./agentErrors";

describe("AgentErrorNotice", () => {
  it("renders an actionable quota failure with native detail behind disclosure", () => {
    const message = "HTTP 429 rate limit reached";
    const html = renderToStaticMarkup(<AgentErrorNotice error={classifyAgentError(message)} message={message} onCheckHealth={() => undefined} />);
    expect(html).toContain("Agent quota or rate limit reached");
    expect(html).toContain("Check Agent health");
    expect(html).toContain("<details>");
    expect(html).toContain(message);
  });
});
