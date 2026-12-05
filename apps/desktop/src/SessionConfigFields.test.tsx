import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { SessionConfigFields } from "./SessionConfigFields";

describe("SessionConfigFields", () => {
  it("keeps live options enabled and identifies new-session-only options", () => {
    const markup = renderToStaticMarkup(
      <SessionConfigFields
        disabled={false}
        onChange={() => undefined}
        options={[
          {
            id: "model",
            name: "Model",
            currentValue: "grok-4.6",
            choices: [{ value: "grok-4.6", name: "Grok 4.6", description: "Current default model" }, { value: "grok-4.5", name: "Grok 4.5" }],
            changeBehavior: "live",
          },
          {
            id: "reasoning_effort",
            name: "Reasoning effort",
            currentValue: "high",
            choices: [{ value: "high", name: "High Effort" }],
            changeBehavior: "new_session",
          },
        ]}
      />,
    );

    expect(markup).toContain('aria-label="Model"');
    expect(markup).toContain("New session only");
    expect(markup).toContain("Current default model");
    expect(markup.match(/disabled=""/g)).toHaveLength(1);
  });

  it("renders boolean options as on and off choices", () => {
    const markup = renderToStaticMarkup(
      <SessionConfigFields
        disabled={false}
        onChange={() => undefined}
        options={[{
          id: "thinking",
          name: "Thinking",
          currentValue: true,
          choices: [],
          changeBehavior: "live",
        }]}
      />,
    );

    expect(markup).toContain('<option value="true" selected="">On</option>');
    expect(markup).toContain('<option value="false">Off</option>');
  });

  it("renders string options without enumerated choices as free-form inputs", () => {
    const markup = renderToStaticMarkup(
      <SessionConfigFields
        disabled={false}
        onChange={() => undefined}
        options={[{
          id: "model",
          name: "Model ID",
          currentValue: "muse-spark-1.2-contributor",
          choices: [],
          changeBehavior: "live",
        }]}
      />,
    );

    expect(markup).toContain('aria-label="Model ID"');
    expect(markup).toContain('value="muse-spark-1.2-contributor"');
    expect(markup).not.toContain("<select");
  });
});
