/** Schema-v1 named fan-out target sets. Sequential recipes use `synchord.sequential.recipes.v1`. */
export const NAMED_WORKFLOWS_KEY = "synchord.named.workflows.v1";
const MAX_BYTES = 64 * 1024;
const MAX_WORKFLOWS = 32;

export interface NamedWorkflow { id: string; name: string; agentSessionIds: string[]; }
interface Document { schemaVersion: 1; workflows: NamedWorkflow[]; }

export function readNamedWorkflows(storage: Pick<Storage, "getItem"> = localStorage): NamedWorkflow[] {
  try {
    const raw = storage.getItem(NAMED_WORKFLOWS_KEY);
    if (!raw || new TextEncoder().encode(raw).byteLength > MAX_BYTES) return [];
    const value: unknown = JSON.parse(raw);
    if (!validDocument(value)) return [];
    return value.workflows;
  } catch { return []; }
}

export function writeNamedWorkflows(workflows: NamedWorkflow[], storage: Pick<Storage, "setItem"> = localStorage): boolean {
  if (!validWorkflows(workflows)) return false;
  const raw = JSON.stringify({ schemaVersion: 1, workflows } satisfies Document);
  if (new TextEncoder().encode(raw).byteLength > MAX_BYTES) return false;
  storage.setItem(NAMED_WORKFLOWS_KEY, raw);
  return true;
}

export function validDocument(value: unknown): value is Document {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  return Object.keys(record).every((key) => ["schemaVersion", "workflows"].includes(key)) && record.schemaVersion === 1 && validWorkflows(record.workflows);
}

function validWorkflows(value: unknown): value is NamedWorkflow[] {
  return Array.isArray(value) && value.length <= MAX_WORKFLOWS && value.every((workflow) => {
    if (!workflow || typeof workflow !== "object" || Array.isArray(workflow)) return false;
    const record = workflow as Record<string, unknown>;
    return Object.keys(record).every((key) => ["id", "name", "agentSessionIds"].includes(key))
      && typeof record.id === "string" && record.id.length > 0 && record.id.length <= 80
      && typeof record.name === "string" && record.name.trim().length > 0 && record.name.length <= 80
      && Array.isArray(record.agentSessionIds) && record.agentSessionIds.length >= 2 && record.agentSessionIds.length <= 8
      && record.agentSessionIds.every((id) => typeof id === "string" && id.length > 0 && id.length <= 128);
  });
}
