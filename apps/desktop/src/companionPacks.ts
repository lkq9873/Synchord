import catalogue from "./companionPacks.json";

/**
 * Companions whose clips are downloaded when one is chosen, not carried in the
 * installer (a character's set is some 80 MB, and six
 * in the installer would make it some 550 MB). Synchord's own stays in it.
 *
 * Each set is published once and never changed, at the `base` named here.
 * This catalogue is part of the app:
 * it names every file of a set with its size and SHA-256, and the host keeps
 * a file only when it matches, so nothing the network sends decides what
 * plays. Publishing a set writes it; it is not edited by hand.
 */
export interface CompanionPackFile { name: string; bytes: number; sha256: string }
export interface CompanionPack { revision: string; base: string; files: readonly CompanionPackFile[] }

export type PackPet = keyof typeof catalogue;
export const COMPANION_PACKS: Readonly<Record<PackPet, CompanionPack>> = catalogue;

export function isPackPet(pet: string): pet is PackPet {
  return Object.hasOwn(COMPANION_PACKS, pet);
}

/** A set's size in bytes. */
export function packBytes(pet: PackPet): number {
  return COMPANION_PACKS[pet].files.reduce((sum, file) => sum + file.bytes, 0);
}

/**
 * A file of a set, as the app's own origin serves it once the host has the
 * whole set, checked (main.ts's `companion-packs/` route); relative, so either
 * window resolves it against its own page.
 */
export function packFile(pet: PackPet, name: string): string {
  return `companion-packs/${pet}/${COMPANION_PACKS[pet].revision}/${name}`;
}
