import type { ClaudeSettingKey } from "./generated/ClaudeSettingKey";
import type { ClaudeSettingScope } from "./generated/ClaudeSettingScope";
import type { ClaudeSettings } from "./generated/ClaudeSettings";
import type { JsonValue } from "./generated/serde_json/JsonValue";

/**
 * Claude Code's own settings (`session.claudeSettings.*`): which file sets a key, what is in effect,
 * and what a value typed in a box means for the key's kind.
 */

export const SCOPES: readonly ClaudeSettingScope[] = ["user", "project", "local"];

/**
 * How strongly a source counts: Claude Code composes local over project over
 * user, and its own layers (launch flags, managed policy) over all three.
 * A layer it reports under another name is its own, so above the files.
 */
function rank(scope: string): number {
  switch (scope) {
    case "user": return 0;
    case "project": return 1;
    case "local": return 2;
    case "policySettings": return 5;
    default: return 3;
  }
}

/** The value one source sets for a key, if it sets one. */
export function valueAt(settings: ClaudeSettings, scope: string, key: string): JsonValue | undefined {
  const source = settings.sources.find((candidate) => candidate.scope === scope);
  return source && Object.hasOwn(source.values, key) ? source.values[key] : undefined;
}

/** Which source the value in effect comes from; undefined when none sets it (Claude's default). */
export function winningSource(settings: ClaudeSettings, key: string): string | undefined {
  let best: string | undefined;
  for (const source of settings.sources) {
    if (!Object.hasOwn(source.values, key)) continue;
    if (best === undefined || rank(source.scope) >= rank(best)) best = source.scope;
  }
  return best;
}

/** A source above `scope` setting the key, which a write at `scope` would not move. */
export function shadowingSource(settings: ClaudeSettings, key: string, scope: ClaudeSettingScope): string | undefined {
  const winner = winningSource(settings, key);
  return winner !== undefined && rank(winner) > rank(scope) ? winner : undefined;
}

/**
 * One field of an `object` setting: a value of its own kind, a group of
 * further fields (`object`), or a list of entries made of them
 * (`object_list`, Claude Code's sandbox credentials). A required field is in
 * every value of its object (Antigravity's proxy address, a credential's path).
 */
export interface FieldShape {
  key: string;
  kind: string;
  description: string;
  fields?: FieldShape[];
  choices?: string[];
  required?: boolean;
}

/** What a row needs of a key, whichever Agent's catalog it is from (Claude Code's, Antigravity's). */
export interface SettingShape {
  key: string;
  kind: string;
  description: string;
  choices?: string[];
  fields?: FieldShape[];
  defaultValue?: JsonValue;
}

/** What a typed value is for the key's kind, or why it is not one. */
export function parseTyped(key: SettingShape, text: string): { value: JsonValue } | { problem: "number" | "choice" } {
  switch (key.kind) {
    case "integer": {
      const trimmed = text.trim();
      return /^-?\d+$/.test(trimmed) && Number.isSafeInteger(Number(trimmed)) ? { value: Number(trimmed) } : { problem: "number" };
    }
    case "string_list":
      return { value: text.split("\n").map((line) => line.trim()).filter(Boolean) };
    case "enum":
      return key.choices?.includes(text) ? { value: text } : { problem: "choice" };
    case "boolean":
      return { value: text === "true" };
    default:
      return { value: text };
  }
}

/** A value as the box shows it for editing. */
export function editable(key: SettingShape, value: JsonValue | undefined): string {
  if (value === undefined || value === null) return "";
  if (key.kind === "string_list" && Array.isArray(value)) return value.map(String).join("\n");
  return typeof value === "string" ? value : JSON.stringify(value);
}

export function sameValue(left: JsonValue | undefined, right: JsonValue | undefined): boolean {
  return JSON.stringify(left ?? null) === JSON.stringify(right ?? null);
}

/** What a search reads of a key or a field: its name, its words and its own fields'. */
interface Searchable {
  key: string;
  description: string;
  fields?: readonly Searchable[];
}

/**
 * Keys whose name or description -- as written or as shown in the reader's
 * language (`said`) -- or one of their fields' has every word of the query:
 * "domains" finds the sandbox, whose network rules are fields of its own.
 * Any Agent's catalog: Claude Code's keys, Grok Build's.
 */
export function matching<Key extends Searchable = ClaudeSettingKey>(keys: readonly Key[], query: string, said: (description: string) => string = (description) => description): Key[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [...keys];
  const written = (shape: Searchable): string => [shape.key, shape.description, said(shape.description), ...(shape.fields ?? []).map(written)].join(" ");
  return keys.filter((key) => {
    const haystack = written(key).toLowerCase();
    return words.every((word) => haystack.includes(word));
  });
}
