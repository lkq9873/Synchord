import { createHash } from "node:crypto";
import { existsSync, readdirSync } from "node:fs";
import { mkdir, open, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";

import type { CompanionPackStatus } from "../../src/desktopHostContract";
import { COMPANION_PACKS, type CompanionPack, type CompanionPackFile } from "../../src/companionPacks";

/**
 * The companions' sets downloaded when one is chosen (companionPacks.ts), kept in the app's data folder as
 * `<root>/<id>/<revision>/`.
 *
 * A set is made whole in a staging folder beside it -- each file checked
 * against the catalogue's size and SHA-256 as it arrives, and fetched again
 * a few times before the download fails -- then renamed into place, so a set
 * that is there is whole, and a staging folder is never played. A newer
 * revision of a character takes the older's place, taking from it the files
 * they share, and a set already here is brought up to the catalogue's
 * revision when the app starts (`update`). Only the files the catalogue
 * names are served (`file`), from the revision it names.
 */
export type PackFetch = (url: string, init: { signal: AbortSignal }) => Promise<Response>;

/**
 * Whether a file came from where the catalogue sends for it. GitHub hands a
 * release's files on to its own asset host; any other move is refused.
 */
export function sentFromItsHost(base: string, answered: string): boolean {
  const asked = new URL(base);
  const came = new URL(answered);
  if (came.origin === asked.origin) return true;
  return asked.origin === "https://github.com" && came.protocol === "https:" && came.hostname.endsWith(".githubusercontent.com");
}

/** A file not finished in this long is fetched again. */
const FILE_TIMEOUT_MS = 120_000;
const ATTEMPTS = 3;
/** Progress said at most this often while bytes arrive. */
const REPORT_MS = 250;
const COMPLETE = ".complete";
const SAFE_NAME = /^[a-z0-9][a-z0-9.-]{0,120}\.(webm|webp)$/;

interface Download { controller: AbortController; received: number; reported: number }

export class CompanionPackStore {
  private readonly downloads = new Map<string, Download>();
  private readonly failures = new Map<string, string>();

  constructor(
    private readonly root: string,
    private readonly fetch: PackFetch,
    private readonly report: (status: CompanionPackStatus) => void,
    private readonly packs: Readonly<Record<string, CompanionPack>> = COMPANION_PACKS,
    private readonly retryDelayMs = 1000,
  ) {}

  status(pet: unknown): CompanionPackStatus {
    const [id, pack] = this.pack(pet);
    const bytes = total(pack);
    const download = this.downloads.get(id);
    if (download) return { pet: id, state: "downloading", bytes, received: download.received };
    if (existsSync(join(this.root, id, pack.revision, COMPLETE))) return { pet: id, state: "ready", bytes, received: bytes };
    const error = this.failures.get(id);
    return error === undefined ? { pet: id, state: "absent", bytes, received: 0 } : { pet: id, state: "failed", bytes, received: 0, error };
  }

  /** Fetches the set where it is not here or on its way. */
  download(pet: unknown): CompanionPackStatus {
    const now = this.status(pet);
    if (now.state === "ready" || now.state === "downloading") return now;
    const [id, pack] = this.pack(pet);
    this.failures.delete(id);
    const download: Download = { controller: new AbortController(), received: 0, reported: 0 };
    this.downloads.set(id, download);
    void this.fetchSet(id, pack, download).then(
      () => undefined,
      (cause: unknown) => {
        if (!download.controller.signal.aborted) this.failures.set(id, cause instanceof Error ? cause.message : String(cause));
      },
    ).finally(() => {
      if (this.downloads.get(id) === download) this.downloads.delete(id);
      this.report(this.status(id));
    });
    const started = this.status(id);
    this.report(started);
    return started;
  }

  /**
   * Brings each set already downloaded up to the catalogue's revision, so
   * a companion kept on this computer plays again after the app is updated; only the files the revision changed are fetched.
   */
  update(): void {
    for (const id of Object.keys(this.packs)) {
      if (this.status(id).state === "absent" && this.older(id, this.packs[id].revision).length > 0) this.download(id);
    }
  }

  /** Stops a download; what had arrived goes with its staging folder. */
  cancel(pet: unknown): CompanionPackStatus {
    const [id] = this.pack(pet);
    const download = this.downloads.get(id);
    if (download) {
      download.controller.abort();
      this.downloads.delete(id);
    }
    const status = this.status(id);
    if (download) this.report(status);
    return status;
  }

  /** Deletes the character's sets from this computer, stopping a download of hers. */
  async remove(pet: unknown): Promise<CompanionPackStatus> {
    const [id] = this.pack(pet);
    this.downloads.get(id)?.controller.abort();
    this.downloads.delete(id);
    this.failures.delete(id);
    await rm(join(this.root, id), { recursive: true, force: true });
    const status = this.status(id);
    this.report(status);
    return status;
  }

  /** Where a whole set's file is, for the catalogue's revision and names only. */
  file(pet: string, revision: string, name: string): string | undefined {
    const pack = Object.hasOwn(this.packs, pet) ? this.packs[pet] : undefined;
    if (!pack || revision !== pack.revision || !pack.files.some((file) => file.name === name)) return undefined;
    const folder = join(this.root, pet, revision);
    return existsSync(join(folder, COMPLETE)) ? join(folder, name) : undefined;
  }

  private pack(pet: unknown): [string, CompanionPack] {
    if (typeof pet !== "string" || !Object.hasOwn(this.packs, pet)) throw new Error("That companion has no set to download.");
    return [pet, this.packs[pet]];
  }

  private async fetchSet(id: string, pack: CompanionPack, download: Download): Promise<void> {
    const staging = join(this.root, id, `${pack.revision}.part`);
    await rm(staging, { recursive: true, force: true });
    await mkdir(staging, { recursive: true });
    try {
      for (const file of pack.files) await this.fetchFile(id, pack, file, staging, download);
      if (download.controller.signal.aborted) throw new Error("The download was cancelled.");
      await writeFile(join(staging, COMPLETE), "");
      const target = join(this.root, id, pack.revision);
      await rm(target, { recursive: true, force: true });
      await rename(staging, target);
    } catch (cause) {
      await rm(staging, { recursive: true, force: true });
      throw cause;
    }
    // A revision the app no longer names goes once the one it names is here.
    for (const entry of await readdir(join(this.root, id))) {
      if (entry !== pack.revision) await rm(join(this.root, id, entry), { recursive: true, force: true });
    }
  }

  /** The character's whole sets of revisions other than this one. */
  private older(id: string, revision: string): string[] {
    try {
      return readdirSync(join(this.root, id)).filter((entry) => entry !== revision && existsSync(join(this.root, id, entry, COMPLETE)));
    } catch {
      return [];
    }
  }

  /** The file taken from an older set here where it is the same, checked as a fetched one is. */
  private async reuse(id: string, pack: CompanionPack, file: CompanionPackFile, path: string): Promise<boolean> {
    for (const revision of this.older(id, pack.revision)) {
      const data = await readFile(join(this.root, id, revision, file.name)).catch(() => undefined);
      if (data?.length !== file.bytes || createHash("sha256").update(data).digest("hex") !== file.sha256) continue;
      await writeFile(path, data);
      return true;
    }
    return false;
  }

  private async fetchFile(id: string, pack: CompanionPack, file: CompanionPackFile, staging: string, download: Download): Promise<void> {
    if (!SAFE_NAME.test(file.name)) throw new Error(`The catalogue names a file it may not: ${file.name}`);
    if (await this.reuse(id, pack, file, join(staging, file.name))) {
      download.received += file.bytes;
      return;
    }
    for (let attempt = 1; ; attempt += 1) {
      const before = download.received;
      try {
        await this.fetchOnce(id, pack, file, join(staging, file.name), download);
        return;
      } catch (cause) {
        download.received = before;
        if (download.controller.signal.aborted || attempt >= ATTEMPTS) throw cause;
        await new Promise((resolve) => setTimeout(resolve, this.retryDelayMs * attempt));
      }
    }
  }

  private async fetchOnce(id: string, pack: CompanionPack, file: CompanionPackFile, path: string, download: Download): Promise<void> {
    const url = new URL(file.name, pack.base).toString();
    const signal = AbortSignal.any([download.controller.signal, AbortSignal.timeout(FILE_TIMEOUT_MS)]);
    const response = await this.fetch(url, { signal });
    if (!response.ok || !response.body) throw new Error(`${file.name}: the server answered ${response.status}.`);
    if (response.url && !sentFromItsHost(pack.base, response.url)) throw new Error(`${file.name}: sent somewhere else.`);
    const hash = createHash("sha256");
    const handle = await open(path, "w");
    let size = 0;
    try {
      const reader = response.body.getReader();
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        size += value.length;
        if (size > file.bytes) { await reader.cancel(); throw new Error(`${file.name}: larger than the catalogue says.`); }
        hash.update(value);
        await handle.write(value);
        download.received += value.length;
        if (Date.now() - download.reported >= REPORT_MS) {
          download.reported = Date.now();
          this.report({ pet: id, state: "downloading", bytes: total(pack), received: download.received });
        }
      }
    } finally {
      await handle.close();
    }
    if (size !== file.bytes || hash.digest("hex") !== file.sha256) throw new Error(`${file.name}: does not match the catalogue.`);
  }
}

function total(pack: CompanionPack): number {
  return pack.files.reduce((sum, file) => sum + file.bytes, 0);
}
