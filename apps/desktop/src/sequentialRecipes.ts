export const SEQUENTIAL_RECIPES_KEY = "synchord.sequential.recipes.v1";

const MAX_BYTES = 64 * 1024;
const MAX_RECIPES = 32;
const MAX_STEPS = 8;
const MIN_STEPS = 2;

export const SEQUENTIAL_STEP_ROLES = ["implement", "review", "revise"] as const;
export type SequentialStepRole = (typeof SEQUENTIAL_STEP_ROLES)[number];

export interface SequentialRecipeStep {
  id: string;
  role: SequentialStepRole;
  sessionId: string;
}

export interface SequentialRecipe {
  id: string;
  name: string;
  steps: SequentialRecipeStep[];
}

interface RecipeDocument {
  schemaVersion: 1;
  recipes: SequentialRecipe[];
}

export function implementReviewReviseRecipe(
  name: string,
  implementSessionId: string,
  reviewSessionId: string,
  reviseSessionId: string = implementSessionId,
): SequentialRecipe {
  return {
    id: crypto.randomUUID(),
    name: name.trim(),
    steps: [
      { id: crypto.randomUUID(), role: "implement", sessionId: implementSessionId },
      { id: crypto.randomUUID(), role: "review", sessionId: reviewSessionId },
      { id: crypto.randomUUID(), role: "revise", sessionId: reviseSessionId },
    ],
  };
}

function defaultStorage(): Pick<Storage, "getItem" | "setItem"> {
  return globalThis.localStorage ?? { getItem: () => null, setItem: () => undefined };
}

export function readSequentialRecipes(storage: Pick<Storage, "getItem"> = defaultStorage()): SequentialRecipe[] {
  try {
    const raw = storage.getItem(SEQUENTIAL_RECIPES_KEY);
    if (!raw || new TextEncoder().encode(raw).byteLength > MAX_BYTES) return [];
    const value: unknown = JSON.parse(raw);
    if (!validDocument(value)) return [];
    return value.recipes;
  } catch {
    return [];
  }
}

export function writeSequentialRecipes(
  recipes: SequentialRecipe[],
  storage: Pick<Storage, "setItem"> = defaultStorage(),
): boolean {
  if (!validRecipes(recipes)) return false;
  const raw = JSON.stringify({ schemaVersion: 1, recipes } satisfies RecipeDocument);
  if (new TextEncoder().encode(raw).byteLength > MAX_BYTES) return false;
  storage.setItem(SEQUENTIAL_RECIPES_KEY, raw);
  return true;
}

export function validDocument(value: unknown): value is RecipeDocument {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  return Object.keys(record).every((key) => ["schemaVersion", "recipes"].includes(key))
    && record.schemaVersion === 1
    && validRecipes(record.recipes);
}

function validRecipes(value: unknown): value is SequentialRecipe[] {
  return Array.isArray(value)
    && value.length <= MAX_RECIPES
    && value.every(validRecipe);
}

export function validRecipe(value: unknown): value is SequentialRecipe {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  if (Object.keys(record).some((key) => !["id", "name", "steps"].includes(key))) return false;
  if (typeof record.id !== "string" || record.id.length === 0 || record.id.length > 80) return false;
  if (typeof record.name !== "string" || record.name.trim().length === 0 || record.name.length > 80) return false;
  if (!Array.isArray(record.steps) || record.steps.length < MIN_STEPS || record.steps.length > MAX_STEPS) return false;
  const ids = new Set<string>();
  for (const step of record.steps) {
    if (!validStep(step)) return false;
    if (ids.has(step.id)) return false;
    ids.add(step.id);
  }
  return record.steps.some((step) => step.role === "implement")
    && record.steps.some((step) => step.role === "review");
}

function validStep(value: unknown): value is SequentialRecipeStep {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  return Object.keys(record).every((key) => ["id", "role", "sessionId"].includes(key))
    && typeof record.id === "string" && record.id.length > 0 && record.id.length <= 80
    && SEQUENTIAL_STEP_ROLES.includes(record.role as SequentialStepRole)
    && typeof record.sessionId === "string" && record.sessionId.length > 0 && record.sessionId.length <= 128;
}
