// @vitest-environment node
import { webcrypto } from "node:crypto";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
const disk = vi.hoisted(() => ({ files: new Map<string, Uint8Array>(), keys: new Map<string, string>(), write: vi.fn(), move: vi.fn(), remove: vi.fn(), setKey: vi.fn(), deleteKey: vi.fn(), fakeSize: undefined as number | undefined }));
vi.mock("expo", () => ({ NativeModule: class {}, registerWebModule: (Module: new () => unknown) => new Module() }));
vi.mock("expo-modules-core", () => ({ CodedError: class extends Error {} }));
vi.mock("expo-crypto", async () => {
  // Exercise the installed SDK's real AES-GCM WebCrypto implementation, not a
  // fake cipher. Android Keystore/native AES still needs physical acceptance.
  const { default: aes } = await import("../node_modules/expo-crypto/src/aes/ExpoCryptoAES.web");
  return { AESEncryptionKey: aes.EncryptionKey, AESSealedData: aes.SealedData,
    aesEncryptAsync: aes.encryptAsync.bind(aes), aesDecryptAsync: aes.decryptAsync.bind(aes) };
});
vi.mock("expo-secure-store", () => ({
  getItemAsync: async (key: string) => disk.keys.get(key) ?? null,
  setItemAsync: async (key: string, value: string) => { await disk.setKey(); disk.keys.set(key, value); },
  deleteItemAsync: async (key: string) => { await disk.deleteKey(); disk.keys.delete(key); },
}));
vi.mock("expo-file-system", () => {
  const location = (value: string | { uri: string }) => typeof value === "string" ? value : value.uri;
  return { Paths: { document: { uri: "file:///document/" } },
    Directory: class {
      uri: string;
      constructor(parent: string | { uri: string }, name: string) { this.uri = location(parent) + name + "/"; }
      get exists() { return [...disk.files.keys()].some((uri) => uri.startsWith(this.uri)); }
      create() {}
      delete() { disk.remove(); for (const uri of disk.files.keys()) if (uri.startsWith(this.uri)) disk.files.delete(uri); }
    }, File: class {
      uri: string;
      constructor(parent: string | { uri: string }, name: string) { this.uri = location(parent) + name; }
      get exists() { return disk.files.has(this.uri); }
      get size() { return disk.fakeSize ?? disk.files.get(this.uri)?.length ?? 0; }
      async bytes() { return new Uint8Array(disk.files.get(this.uri)!); }
      write(bytes: Uint8Array) { disk.write(bytes); disk.files.set(this.uri, new Uint8Array(bytes)); }
      async move(to: { uri: string }, options: unknown) { await disk.move(options); disk.files.set(to.uri, disk.files.get(this.uri)!); disk.files.delete(this.uri); this.uri = to.uri; }
    } };
});
import { createComposerStore } from "../src/client/composerStore";
import { createPickerStore } from "../src/client/pickerStore";
import { createShareStore } from "../src/client/shareStore";
import { SHARE_STORE_LIMIT, type ShareRecord } from "../src/client/shares";
import { RECOVERY_LIMIT, type PickerCheckpoint } from "../src/client/pickerRecovery";
const record: PickerCheckpoint = { version: 1, id: "picker", owner: { origin: "https://fixture.tailnet.ts.net", serverId: "desktop", deviceId: "phone" }, sessionId: "original", created: 1000, phase: "picking", draft: { prompt: "Private photo caption 日本語", photos: [] } };
const key = "synchord.phone.picker-key.v1", file = "file:///document/SynchordRecovery/picker.aes";
beforeAll(() => vi.stubGlobal("crypto", webcrypto));
afterEach(() => { vi.clearAllMocks(); disk.files.clear(); disk.keys.clear(); disk.fakeSize = undefined; });
describe("encrypted picker checkpoint (actual SDK WebCrypto, fixture filesystem/Keystore)", () => {
  it("round-trips Unicode and seals the whole owner/session/draft with a fresh nonce", async () => {
    const io = createPickerStore(); await io.save(record); const first = new Uint8Array(disk.files.get(file)!);
    expect(new TextDecoder().decode(first)).not.toContain(record.draft.prompt); expect(disk.keys.get(key)).toMatch(/^[a-f0-9]{64}$/i);
    expect(await createPickerStore().load()).toEqual(record);
    await io.save(record); expect(disk.files.get(file)).not.toEqual(first); expect(disk.move).toHaveBeenCalledWith({ overwrite: true });
    expect(disk.files.size).toBe(1); expect(await io.load()).toEqual(record);
  });
  it("refuses modified nonce, ciphertext and authentication tag", async () => {
    const io = createPickerStore(); await io.save(record); const original = new Uint8Array(disk.files.get(file)!);
    for (const index of [0, 16, original.length - 1]) { const bytes = new Uint8Array(original); bytes[index] ^= 1; disk.files.set(file, bytes); await expect(io.load()).rejects.toThrow(); }
  });
  it("cannot decrypt with a missing or replaced Keystore key", async () => {
    const io = createPickerStore(); await io.save(record); disk.keys.set(key, "00".repeat(32)); await expect(io.load()).rejects.toThrow();
    disk.keys.clear(); await expect(io.load()).rejects.toMatchObject({ reason: "storage" });
  });
  it("checks ciphertext size before reading/decrypting and bounds writes", async () => {
    const io = createPickerStore(); await io.save(record);
    for (const size of [0, 27, RECOVERY_LIMIT + 1]) { disk.fakeSize = size; await expect(io.load()).rejects.toMatchObject({ reason: "invalid" }); }
    await expect(io.save({ ...record, draft: { prompt: "x".repeat(RECOVERY_LIMIT), photos: [] } })).rejects.toMatchObject({ reason: "invalid" });
    expect(disk.write).toHaveBeenCalledTimes(1);
  });
  it("does not write plaintext or replace a valid checkpoint after write/move failure", async () => {
    const io = createPickerStore(); await io.save(record); disk.move.mockRejectedValueOnce(new Error("rename"));
    await expect(io.save({ ...record, draft: { prompt: "Another caption", photos: [] } })).rejects.toThrow("rename");
    expect(await io.load()).toEqual(record); expect(disk.files.size).toBe(2);
    await io.clear(); expect(disk.files.size).toBe(0); expect(disk.keys.size).toBe(0); expect(await io.load()).toBeUndefined();
  });
  it("erases the key before files and serializes forget behind an in-flight save", async () => {
    const io = createPickerStore(); const save = io.save(record), clear = io.clear(); await Promise.all([save, clear]);
    expect(disk.files.size).toBe(0); expect(disk.keys.size).toBe(0);
    await io.save(record); disk.deleteKey.mockRejectedValueOnce(new Error("keystore")); await expect(io.clear()).rejects.toThrow("keystore");
    expect(await io.load()).toEqual(record); expect(disk.remove).toHaveBeenCalledTimes(1);
  });
});

describe("share inbox encryption (actual SDK WebCrypto, fixture filesystem/Keystore)", () => {
  const shareKey = "synchord.phone.share-key.v1", shareFile = "file:///document/SynchordShares/inbox.aes";
  const receipt: ShareRecord = { version: 1, serial: 1, entries: [{ id: 1, receipt: "private-receipt", owner: record.owner, status: "ready", draft: record.draft }] };
  it("seals prepared contents, identity and receipt independently of pairing/composer/picker keys", async () => {
    const io = createShareStore(); await io.save(receipt); expect(await createShareStore().load()).toEqual(receipt);
    const encrypted = new TextDecoder().decode(disk.files.get(shareFile)); for (const text of [record.draft.prompt, "private-receipt", "desktop"]) expect(encrypted).not.toContain(text);
    expect([...disk.keys.keys()]).toEqual([shareKey]); await createPickerStore().save(record); await io.clear(); expect(disk.keys.has(shareKey)).toBe(false); expect(await createPickerStore().load()).toEqual(record);
  });
  it("refuses composer ciphertext under inbox AAD even if its key is copied", async () => {
    await createComposerStore().save({ version: 1, owner: record.owner, entries: [] }); disk.keys.set(shareKey, disk.keys.get("synchord.phone.composer-key.v1")!); disk.files.set(shareFile, disk.files.get("file:///document/SynchordDrafts/composers.aes")!);
    await expect(createShareStore().load()).rejects.toThrow();
  });
  it("bounds the ciphertext before decryption and refuses oversized writes", async () => {
    const io = createShareStore(); await io.save(receipt); disk.fakeSize = SHARE_STORE_LIMIT + 1; await expect(io.load()).rejects.toMatchObject({ reason: "invalid" });
    await expect(io.save({ ...receipt, entries: [{ ...receipt.entries[0], draft: { prompt: "x".repeat(SHARE_STORE_LIMIT), photos: [] } }] })).rejects.toMatchObject({ reason: "invalid" }); expect(disk.write).toHaveBeenCalledOnce();
  });
});

describe("composer journal encryption (actual SDK WebCrypto, fixture filesystem/Keystore)", () => {
  const journal = { version: 1 as const, owner: record.owner, entries: [{ sessionId: "original", draft: record.draft }] };
  const composerKey = "synchord.phone.composer-key.v1", composerFile = "file:///document/SynchordDrafts/composers.aes";
  it("round-trips the independent journal without plaintext or a pairing token", async () => {
    const io = createComposerStore(); await io.save(journal); expect(await createComposerStore().load()).toEqual(journal);
    expect(new TextDecoder().decode(disk.files.get(composerFile))).not.toContain(record.draft.prompt);
    expect(disk.keys.has(composerKey)).toBe(true); expect(disk.keys.has(key)).toBe(false);
  });
  it("seals v2 form answers and original ids with the same independent key/path used by v1", async () => {
    const io = createComposerStore(); await io.save(journal);
    const before = disk.keys.get(composerKey);
    const forms = { ...journal, version: 2 as const, controls: [{ key: "approval:broker", draft: "Private feedback", intent: { version: 1 as const, method: "approval.respond" as const, id: "original", encodedParams: JSON.stringify({ requestId: "broker", response: { optionId: "feedback", feedback: "Private feedback" } }), owner: { bootId: "boot", connectionId: "service" }, firstSentAt: 1000, unknown: false } }] };
    await io.save(forms); expect(disk.keys.get(composerKey)).toBe(before); expect(await createComposerStore().load()).toEqual(forms);
    const encrypted = new TextDecoder().decode(disk.files.get(composerFile)); for (const words of ["Private feedback", "original", "approval:broker"]) expect(encrypted).not.toContain(words);
  });
  it("rejects picker ciphertext under composer AAD even when the key is copied", async () => {
    await createPickerStore().save(record); disk.keys.set(composerKey, disk.keys.get(key)!); disk.files.set(composerFile, disk.files.get(file)!);
    await expect(createComposerStore().load()).rejects.toThrow();
  });
  it("erases composers without erasing a still-pending picker", async () => {
    const io = createComposerStore(); await io.save(journal); await createPickerStore().save(record); await io.clear();
    expect(await io.load()).toBeUndefined(); expect(await createPickerStore().load()).toEqual(record);
  });
});
