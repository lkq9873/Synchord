import type { InputField } from "./generated/InputField";
import type { UserInputResponse } from "./generated/UserInputResponse";
type Values = UserInputResponse["values"];

/** Shared desktop/native form agreement; the gateway owns final validation. */
export function inputValid(fields: InputField[], values: Values): boolean {
  return fields.every((f) => {
    if (fields.some((alternative) => alternative.alternativeTo === f.id && typeof values[alternative.id] === "string" && String(values[alternative.id]).trim())) return true;
    const v = values[f.id]; if (v === undefined) return !f.required;
    if (f.kind === "text") return typeof v === "string" && Array.from(v).length <= (f.maxLength ?? 4096) && Array.from(v).length >= (f.minLength ?? 0) && (!f.required || !!v.trim());
    if (f.kind === "single_select") return f.choices.some((c) => c.value === v);
    if (f.kind === "multi_select") return Array.isArray(v) && v.length >= (f.minItems ?? (f.required ? 1 : 0)) && v.length <= (f.maxItems ?? 32) && new Set(v).size === v.length && v.every((s) => f.choices.some((c) => c.value === s));
    if (f.kind === "boolean") return typeof v === "boolean";
    return typeof v === "number" && Number.isFinite(v) && (f.kind !== "integer" || Number.isInteger(v)) && (f.minimum === null || v >= f.minimum) && (f.maximum === null || v <= f.maximum);
  });
}
export function setInputValue(fields: InputField[], values: Values, id: string, value: Values[string] | undefined): Values {
  const next = { ...values };
  if (value === undefined) delete next[id];
  else {
    next[id] = value;
    const field = fields.find((f) => f.id === id);
    if (field?.alternativeTo) delete next[field.alternativeTo];
    for (const alternative of fields) if (alternative.alternativeTo === id) delete next[alternative.id];
  }
  return next;
}

/**
 * Grok Build's plan mode asks before it plans (`grok_questions.rs`, 1.0.77):
 * it marks only those questions as taking a reply, and its two ways out are
 * its own -- Chat about this, which carries no words (Grok asks in its next
 * message what to talk over), and Skip interview, which has it plan from what
 * it has. A reply in the person's own words would never reach it.
 */
export function planInterview(agent: string | undefined, request: { clarifies?: boolean }): boolean {
  return agent === "grok" && request.clarifies === true;
}

/** Chat about this: an accept with no answers. The adapter needs a reply to tell it from answers; Grok is given none of it. */
export const CHAT_ABOUT_THIS: UserInputResponse = { action: "accept", values: {}, clarification: "Chat about this" };
