import type { LocalImage } from "./localMedia";

/**
 * The person using Synchord, as they want to be shown: a name and a picture.
 * Asked for from use: the sidebar showed Synchord's own mark
 * where Claude's and Codex's apps show their user. Without a name of their
 * own, the name their computer account has stands in; without a picture, the
 * name's initials.
 */
export interface UserProfile {
  name: string;
  avatar?: LocalImage;
}

export interface ProfileDocument {
  schemaVersion: 1;
  name: string;
  avatar?: LocalImage;
}

const PROFILE_KEY = "synchord.desktop.profile.v1";
export const PROFILE_NAME_MAX = 48;
const AVATAR_MAX_SIZE = 128;
const AVATAR_MAX_BYTES = 256 * 1024;

function object(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function storageOrUndefined(): Storage | undefined {
  try { return globalThis.localStorage; } catch { return undefined; }
}

function bytes(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

// Control characters would reach the sidebar and every greeting.
// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f]/;

export function validName(value: unknown): value is string {
  return typeof value === "string" && value.length <= PROFILE_NAME_MAX && !CONTROL.test(value);
}

function validAvatar(value: unknown): value is LocalImage {
  if (!object(value) || Object.keys(value).length !== 4) return false;
  return (value.mimeType === "image/png" || value.mimeType === "image/jpeg" || value.mimeType === "image/webp")
    && Number.isInteger(value.width) && Number.isInteger(value.height)
    && (value.width as number) >= 1 && (value.width as number) <= AVATAR_MAX_SIZE
    && (value.height as number) >= 1 && (value.height as number) <= AVATAR_MAX_SIZE
    && typeof value.dataUrl === "string"
    && value.dataUrl.startsWith(`data:${value.mimeType};base64,`)
    && bytes(value.dataUrl) <= AVATAR_MAX_BYTES * 2;
}

export function validDocument(value: unknown): value is ProfileDocument {
  if (!object(value) || value.schemaVersion !== 1 || !validName(value.name)) return false;
  const keys = Object.keys(value);
  if (!keys.every((key) => ["schemaVersion", "name", "avatar"].includes(key))) return false;
  return value.avatar === undefined || validAvatar(value.avatar);
}

export function readUserProfile(storage = storageOrUndefined()): UserProfile {
  if (!storage) return { name: "" };
  try {
    const raw = storage.getItem(PROFILE_KEY);
    if (!raw || bytes(raw) > AVATAR_MAX_BYTES * 3) return { name: "" };
    const value: unknown = JSON.parse(raw);
    if (!validDocument(value)) return { name: "" };
    return value.avatar ? { name: value.name, avatar: value.avatar } : { name: value.name };
  } catch {
    return { name: "" };
  }
}

export function writeUserProfile(profile: UserProfile, storage = storageOrUndefined()): boolean {
  if (!storage) return false;
  const document: ProfileDocument = { schemaVersion: 1, name: profile.name.trim().slice(0, PROFILE_NAME_MAX) };
  if (profile.avatar) document.avatar = profile.avatar;
  if (!validDocument(document)) return false;
  try { storage.setItem(PROFILE_KEY, JSON.stringify(document)); return true; } catch { return false; }
}

/** The name shown: the one set here, else the computer account's. */
export function displayName(profile: UserProfile, systemName?: string | null): string {
  return profile.name.trim() || (systemName ?? "").trim();
}

/**
 * A picture's stand-in: the first letters of the first two words ("Ada
 * Lovelace" is AL), a name in one script without spaces its first character
 * (王小明 is 王), nothing for no name.
 */
export function initials(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  if (words.length === 0) return "";
  const first = (word: string) => Array.from(word)[0] ?? "";
  if (words.length === 1) return first(words[0]).toUpperCase();
  return (first(words[0]) + first(words[1])).toUpperCase();
}

type Period = "morning" | "noon" | "afternoon" | "evening" | "night";

/** The part of the day an hour belongs to, as a greeting counts it. */
export function periodOf(hour: number): Period {
  if (hour >= 5 && hour < 11) return "morning";
  if (hour >= 11 && hour < 13) return "noon";
  if (hour >= 13 && hour < 18) return "afternoon";
  if (hour >= 18 && hour < 23) return "evening";
  return "night";
}

/** Each part of the day's wordings, from the reader's resources; each takes
 * the name, which may be empty. */
export type Greetings = Record<Period, ReadonlyArray<(name: string) => string>>;

/**
 * The start page's greeting, for the part of the day it is, like Claude's
 * app. Which wording a period uses changes
 * from day to day, not from render to render.
 */
export function greeting(date: Date, name: string, greetings: Greetings): string {
  const choices = greetings[periodOf(date.getHours())];
  const day = Math.floor(Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / 86_400_000);
  return choices[day % choices.length](name.trim());
}
