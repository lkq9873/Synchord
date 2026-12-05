import { describe, expect, it } from "vitest";

import { NAMED_WORKFLOWS_KEY, writeNamedWorkflows } from "./namedWorkflows";
import {
  SEQUENTIAL_RECIPES_KEY,
  implementReviewReviseRecipe,
  readSequentialRecipes,
  writeSequentialRecipes,
} from "./sequentialRecipes";

describe("sequential recipes", () => {
  it("round trips an implement → review → revise recipe without auto-run fields", () => {
    let raw: string | null = null;
    const recipe = implementReviewReviseRecipe("Ship review", "implement-session", "review-session", "implement-session");
    expect(recipe.steps.map((step) => step.role)).toEqual(["implement", "review", "revise"]);
    expect(recipe.steps[2].sessionId).toBe("implement-session");
    expect(writeSequentialRecipes([recipe], { setItem: (key, value) => { expect(key).toBe(SEQUENTIAL_RECIPES_KEY); raw = value; } })).toBe(true);
    expect(raw).not.toContain("prompt");
    expect(raw).not.toContain("auto");
    expect(readSequentialRecipes({ getItem: () => raw })).toEqual([recipe]);
  });

  it("rejects fan-out schema-v1 documents instead of migrating them", () => {
    const storage: Record<string, string> = {};
    expect(writeNamedWorkflows(
      [{ id: "fanout-1", name: "Two agents", agentSessionIds: ["one", "two"] }],
      { setItem: (key, value) => { storage[key] = value; } },
    )).toBe(true);
    expect(readSequentialRecipes({ getItem: (key) => key === SEQUENTIAL_RECIPES_KEY ? storage[NAMED_WORKFLOWS_KEY] : null })).toEqual([]);
    expect(readSequentialRecipes({ getItem: () => JSON.stringify({ schemaVersion: 1, workflows: [{ id: "x", name: "x", agentSessionIds: ["one", "two"] }] }) })).toEqual([]);
  });

  it("rejects unknown fields, missing review, and credential-shaped additions", () => {
    expect(readSequentialRecipes({
      getItem: () => JSON.stringify({
        schemaVersion: 1,
        recipes: [{
          id: "x",
          name: "x",
          token: "secret",
          steps: [
            { id: "a", role: "implement", sessionId: "one" },
            { id: "b", role: "revise", sessionId: "one" },
          ],
        }],
      }),
    })).toEqual([]);
  });
});
