import { REMOVED_AGENT_IDS } from "./desktopSettings";
import type { AgentKind } from "./generated/AgentKind";
import type { LocalImage } from "./localMedia";

interface AvatarRecord extends LocalImage {
  agent: AgentKind;
}

export interface AvatarDocument {
  schemaVersion: 1;
  items: AvatarRecord[];
}

const AVATARS_KEY = "synchord.desktop.avatars.v1";
const MAX_ITEM_BYTES = 256 * 1024;
const MAX_SIZE = 128;
const MAX_DOCUMENT = 2 * 1024 * 1024;
// A removed Agent's avatar is accepted and dropped on reading, so one old
// record cannot invalidate the rest.
const AGENTS = new Set<string>(["grok", "muse", "codex", "claude", "antigravity", ...REMOVED_AGENT_IDS]);

function object(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function storageOrUndefined(): Storage | undefined {
  try { return globalThis.localStorage; } catch { return undefined; }
}

function bytes(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

function validItem(value: unknown): value is AvatarRecord {
  if (!object(value) || Object.keys(value).length !== 5) return false;
  return AGENTS.has(value.agent as string)
    && (value.mimeType === "image/png" || value.mimeType === "image/jpeg" || value.mimeType === "image/webp")
    && Number.isInteger(value.width) && Number.isInteger(value.height)
    && (value.width as number) >= 1 && (value.width as number) <= MAX_SIZE
    && (value.height as number) >= 1 && (value.height as number) <= MAX_SIZE
    && typeof value.dataUrl === "string"
    && value.dataUrl.startsWith(`data:${value.mimeType};base64,`)
    && bytes(value.dataUrl) <= MAX_ITEM_BYTES * 2;
}

export function validDocument(value: unknown): value is AvatarDocument {
  if (!object(value) || Object.keys(value).length !== 2 || value.schemaVersion !== 1 || !Array.isArray(value.items) || value.items.length > 6) return false;
  const seen = new Set<string>();
  for (const item of value.items) {
    if (!validItem(item) || seen.has(item.agent)) return false;
    seen.add(item.agent);
  }
  return true;
}

/**
 * A valid avatars record as it is read: without removed Agents' avatars. What
 * desktop data carries between profiles, so a removed Agent's avatar does not
 * travel on.
 */
export function currentDocument(value: AvatarDocument): AvatarDocument {
  return { ...value, items: value.items.filter((item) => !REMOVED_AGENT_IDS.includes(item.agent)) };
}

export function readAgentAvatars(storage = storageOrUndefined()): AvatarRecord[] {
  if (!storage) return [];
  try {
    const raw = storage.getItem(AVATARS_KEY);
    if (!raw || bytes(raw) > MAX_DOCUMENT) return [];
    const value: unknown = JSON.parse(raw);
    return validDocument(value) ? currentDocument(value).items : [];
  } catch {
    return [];
  }
}

export function writeAgentAvatars(items: AvatarRecord[], storage = storageOrUndefined()): boolean {
  if (!storage) return false;
  const document: AvatarDocument = { schemaVersion: 1, items };
  const serialized = JSON.stringify(document);
  if (!validDocument(document) || bytes(serialized) > MAX_DOCUMENT) return false;
  try { storage.setItem(AVATARS_KEY, serialized); return true; } catch { return false; }
}

export function avatarFor(items: AvatarRecord[], agent: AgentKind): AvatarRecord | undefined {
  return items.find((item) => item.agent === agent);
}

export function saveAgentAvatar(
  agent: AgentKind,
  image: LocalImage,
  storage = storageOrUndefined(),
): AvatarRecord | undefined {
  const record: AvatarRecord = { agent, ...image };
  const items = [...readAgentAvatars(storage).filter((item) => item.agent !== agent), record];
  if (!writeAgentAvatars(items, storage)) return undefined;
  return record;
}

export function removeAgentAvatar(agent: AgentKind, storage = storageOrUndefined()): AvatarRecord[] {
  const items = readAgentAvatars(storage).filter((item) => item.agent !== agent);
  writeAgentAvatars(items, storage);
  return items;
}
