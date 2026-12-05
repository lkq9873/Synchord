import { randomUUID } from "node:crypto";
import {
  chmodSync, closeSync, fsyncSync, lstatSync, mkdirSync, openSync,
  readFileSync, renameSync, unlinkSync, writeFileSync,
} from "node:fs";
import { join } from "node:path";

import type { PhoneConfiguration, PhoneDevice } from "../../../src/phoneContract";
import {
  DEFAULT_PHONE_CONFIGURATION, PhoneError, UUID, configurationChange, objectFields, validDeviceName,
} from "./policy";

export interface StoredPhoneDevice extends PhoneDevice { tokenDigest: string }
interface PhoneState {
  version: 1;
  serverId: string;
  configuration: PhoneConfiguration;
  devices: StoredPhoneDevice[];
}

export class UncertainStorageCommit extends Error {}

export function storageUnavailable(): PhoneError {
  return new PhoneError(500, "storage_unavailable", "Phone authorization storage is unavailable. Check the desktop.");
}

/** No migration/defaulting of unreadable auth data: it must fail closed. */
function validateState(raw: unknown, testMode: boolean): PhoneState {
  const state = objectFields(raw, ["version", "serverId", "configuration", "devices"]);
  if (state.version !== 1 || typeof state.serverId !== "string" || !UUID.test(state.serverId)
    || !Array.isArray(state.devices) || state.devices.length > 16) throw storageUnavailable();
  const configuration = configurationChange(state.configuration, testMode);
  if (Object.keys(configuration).length !== 3) throw storageUnavailable();
  const ids = new Set<string>();
  const digests = new Set<string>();
  const devices = state.devices.map((rawDevice) => {
    const device = objectFields(rawDevice, ["id", "name", "createdAtUnixMs", "lastSeenAtUnixMs", "pushSubscribed", "tokenDigest"]);
    if (typeof device.id !== "string" || !UUID.test(device.id) || ids.has(device.id)
      || !validDeviceName(device.name) || typeof device.tokenDigest !== "string"
      || !/^[0-9a-f]{64}$/.test(device.tokenDigest) || digests.has(device.tokenDigest)
      || device.pushSubscribed !== false
      || !Number.isSafeInteger(device.createdAtUnixMs) || (device.createdAtUnixMs as number) < 0
      || !Number.isSafeInteger(device.lastSeenAtUnixMs)
      || (device.lastSeenAtUnixMs as number) < (device.createdAtUnixMs as number)) throw storageUnavailable();
    ids.add(device.id);
    digests.add(device.tokenDigest);
    return device as unknown as StoredPhoneDevice;
  });
  return { version: 1, serverId: state.serverId, configuration: configuration as PhoneConfiguration, devices };
}

/** A whole replacement is synced before publication; memory changes last. */
export function atomicWrite(directory: string, path: string, state: unknown): void {
  const temporary = join(directory, `.state-${randomUUID()}.tmp`);
  let fd: number | undefined;
  try {
    fd = openSync(temporary, "wx", 0o600);
    writeFileSync(fd, `${JSON.stringify(state)}\n`);
    fsyncSync(fd);
    closeSync(fd);
    fd = undefined;
    renameSync(temporary, path);
    // Unix needs the containing directory synced as well as the file. A
    // failure after rename is ambiguous, so callers must stop authorizing.
    if (process.platform !== "win32") {
      let parent: number | undefined;
      try {
        parent = openSync(directory, "r");
        fsyncSync(parent);
      } catch { throw new UncertainStorageCommit(); }
      finally { if (parent !== undefined) closeSync(parent); }
    }
  } finally {
    if (fd !== undefined) closeSync(fd);
    try { unlinkSync(temporary); } catch { /* Only our unpublished temporary file. */ }
  }
}

export class PhoneStore {
  private state: PhoneState | undefined;
  readonly path: string;

  constructor(private readonly directory: string, testMode = false) {
    this.path = join(directory, "state.json");
    try {
      mkdirSync(directory, { recursive: true, mode: 0o700 });
      if (!lstatSync(directory).isDirectory() || lstatSync(directory).isSymbolicLink()) throw storageUnavailable();
      if (process.platform !== "win32") chmodSync(directory, 0o700);
      let exists = true;
      try {
        const stat = lstatSync(this.path);
        if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 128 * 1024) throw storageUnavailable();
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
        exists = false;
      }
      if (exists) {
        if (process.platform !== "win32") chmodSync(this.path, 0o600);
        this.state = validateState(JSON.parse(readFileSync(this.path, "utf8")), testMode);
      } else {
        const state: PhoneState = {
          version: 1, serverId: randomUUID(), configuration: { ...DEFAULT_PHONE_CONFIGURATION }, devices: [],
        };
        atomicWrite(directory, this.path, state);
        this.state = state;
      }
    } catch { /* Remains unavailable; never overwrite corrupt or unreadable data. */ }
  }

  get available(): boolean { return this.state !== undefined; }
  get serverId(): string { return this.state?.serverId ?? ""; }
  get configuration(): PhoneConfiguration {
    return { ...(this.state?.configuration ?? DEFAULT_PHONE_CONFIGURATION) };
  }
  get devices(): StoredPhoneDevice[] { return this.state?.devices.map((device) => ({ ...device })) ?? []; }

  requireAvailable(): void { if (!this.state) throw storageUnavailable(); }

  replace(change: { configuration?: PhoneConfiguration; devices?: StoredPhoneDevice[] }): void {
    this.requireAvailable();
    const next = { ...this.state!, ...change };
    try { atomicWrite(this.directory, this.path, next); } catch (error) {
      if (error instanceof UncertainStorageCommit) this.state = undefined;
      throw storageUnavailable();
    }
    this.state = structuredClone(next);
  }
}

export function publicDevice(device: StoredPhoneDevice): PhoneDevice {
  const { tokenDigest: _secret, ...metadata } = device;
  return metadata;
}
