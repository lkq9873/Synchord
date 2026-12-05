import type { PhoneDesktopRequest } from "../../../src/phoneContract";
import type { InputField } from "../../../src/generated/InputField";

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}
const fieldsOnly = (value: Record<string, unknown>, fields: string[]) => Object.keys(value).every((key) => fields.includes(key));
const words = (value: unknown): value is string => typeof value === "string" && !/[\p{Cs}]/u.test(value);
const trimmed = (value: string) => value.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
const length = (value: string) => [...value].length;

/** Mirrors user_input::valid_response/valid_clarification; shared fixture tests
 * cover required alternatives, Unicode lengths and vendor choice semantics. */
function validField(field: InputField, value: unknown): boolean {
  switch (field.kind) {
    case "text": return words(value) && Buffer.byteLength(value) <= 16384
      && length(value) <= (field.maxLength ?? 4096) && length(value) >= (field.minLength ?? 0)
      && (!field.required || !!trimmed(value));
    case "single_select": return typeof value === "string" && field.choices.some((choice) => choice.value === value);
    case "multi_select": return Array.isArray(value) && value.length <= (field.maxItems ?? 32)
      && value.length >= (field.minItems ?? Number(field.required)) && new Set(value).size === value.length
      && value.every((item) => typeof item === "string" && field.choices.some((choice) => choice.value === item));
    case "boolean": return typeof value === "boolean";
    case "number": case "integer": return typeof value === "number" && Number.isFinite(value)
      && (field.kind !== "integer" || Number.isInteger(value)) && (field.minimum === null || value >= field.minimum)
      && (field.maximum === null || value <= field.maximum);
  }
}
export function validateDecision(entry: Pick<PhoneDesktopRequest, "method" | "params">, result: unknown): boolean {
  if (!record(result)) return false;
  if (entry.method === "approval.request") {
    if (!fieldsOnly(result, ["optionId", "feedback"])) return false;
    if (result.optionId === undefined || result.optionId === null) return result.feedback === undefined || result.feedback === null;
    const request = entry.params as Extract<PhoneDesktopRequest, { method: "approval.request" }>["params"];
    if (typeof result.optionId !== "string" || !request.options.some((option) => option.optionId === result.optionId)) return false;
    if (result.feedback === undefined || result.feedback === null) return true;
    return request.detail?.feedbackOption === result.optionId && words(result.feedback)
      && Buffer.byteLength(result.feedback) <= 16384 && length(result.feedback) <= 4096;
  }
  if (!fieldsOnly(result, ["action", "values", "clarification"]) || typeof result.action !== "string" || !["accept", "decline", "cancel"].includes(result.action)
    || !record(result.values)) return false;
  const request = entry.params as Extract<PhoneDesktopRequest, { method: "input.request" }>["params"];
  const values = result.values;
  if (result.clarification !== undefined && result.clarification !== null) {
    return request.clarifies === true && result.action === "accept" && Object.keys(values).length === 0
      && words(result.clarification) && !!trimmed(result.clarification) && length(result.clarification) <= 500;
  }
  if (result.action !== "accept") return Object.keys(values).length === 0;
  if (Object.keys(values).some((key) => !request.fields.some((field) => field.id === key))) return false;
  return request.fields.every((field) => {
    if (request.fields.some((other) => other.alternativeTo === field.id
      && typeof values[other.id] === "string" && !!trimmed(values[other.id] as string))) return true;
    return Object.hasOwn(values, field.id) ? validField(field, values[field.id]) : !field.required;
  });
}
