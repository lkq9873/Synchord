import { mkdtempSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FcmConfiguration, firebaseCredentials, readFirebaseImport } from "./fcmConfiguration";
import { fixtureFcmCredentials } from "./testFcm";
import { testEncryption } from "./testPush";

const folders: string[] = [], configurations: FcmConfiguration[] = [];
afterEach(() => { for (const c of configurations.splice(0)) c.cancel(); for (const f of folders.splice(0)) rmSync(f, { recursive: true, force: true }); vi.useRealTimers(); });
const json = (change: Record<string, unknown> = {}) => JSON.stringify({ type: "service_account", project_id: fixtureFcmCredentials.projectId,
  client_email: fixtureFcmCredentials.clientEmail, private_key: fixtureFcmCredentials.privateKey,
  token_uri: "https://oauth2.googleapis.com/token", universe_domain: "googleapis.com", ...change });
function fixture() {
  const directory = mkdtempSync(join(tmpdir(), "synchord-fcm-config-fixture-")); folders.push(directory);
  const encryption = testEncryption(); const setup = new FcmConfiguration(directory, encryption); configurations.push(setup);
  return { directory, encryption, setup };
}

describe("trusted local Firebase imports", () => {
  it("reads only a bounded regular service-account file and normalizes fixed sender fields", async () => {
    const f = fixture(), file = join(f.directory, "generated-fixture.json"); writeFileSync(file, json());
    expect(await readFirebaseImport(file)).toEqual(fixtureFcmCredentials);
    expect(firebaseCredentials(json({ token_uri: "https://untrusted.invalid/exchange" }))).toEqual(fixtureFcmCredentials);
    await expect(readFirebaseImport(f.directory)).rejects.toThrow("Choose a Firebase service-account JSON");
    writeFileSync(file, Buffer.alloc(65537, 32)); await expect(readFirebaseImport(file)).rejects.toThrow("Choose a Firebase service-account JSON");
    writeFileSync(file, Buffer.from([0xff])); await expect(readFirebaseImport(file)).rejects.toThrow("Choose a Firebase service-account JSON");
    await expect(readFirebaseImport(join(f.directory, "missing-private-file.json"))).rejects.toThrow("Choose a Firebase service-account JSON");
  });
  it("rejects malformed, foreign-project, non-service-account and unsupported-universe files without echoing secrets", () => {
    const values = ["secret-invalid-content", json({ type: "authorized_user" }), json({ project_id: "foreign-project" }),
      json({ client_email: "remote@example.com" }), json({ private_key: "secret-key-placeholder" }), json({ universe_domain: "foreign.invalid" }),
      json({ extraSecret: "secret-value" }), json({ token_uri: { secret: "secret-value" } }), JSON.stringify({ project_info: { project_id: "android-file" } })];
    for (const value of values) {
      try { firebaseCredentials(value); throw new Error("accepted"); }
      catch (e) { expect((e as Error).message).toBe("Choose a Firebase service-account JSON file with a valid RSA private key for its project."); }
    }
  });
  it.skipIf(process.platform === "win32")("does not follow a symlink chosen as an import", async () => {
    const f = fixture(), target = join(f.directory, "fixture.json"), link = join(f.directory, "fixture-link.json");
    writeFileSync(target, json()); symlinkSync(target, link); await expect(readFirebaseImport(link)).rejects.toThrow("Choose a Firebase service-account JSON");
  });
});

describe("protected sender configuration and expiring review", () => {
  it("stages only public metadata, saves only after confirmation, restores encrypted state and rotates its generation", () => {
    const f = fixture(), preview = f.setup.stage(fixtureFcmCredentials);
    expect(Object.keys(preview).sort()).toEqual(["expiresAtUnixMs", "importId", "projectId", "replacing"]);
    expect(f.setup.status()).toEqual({ available: true, stored: false }); expect(f.setup.current).toBeUndefined();
    expect(() => readFileSync(f.setup.path)).toThrow();
    f.setup.save(f.setup.take(preview.importId));
    const stored = readFileSync(f.setup.path, "utf8"); expect(stored).not.toContain("PRIVATE KEY"); expect(stored).not.toContain(fixtureFcmCredentials.projectId);
    const restored = new FcmConfiguration(f.directory, f.encryption); configurations.push(restored);
    expect(restored.current?.credentials).toEqual(fixtureFcmCredentials); expect(restored.status()).toEqual({ available: true, stored: true });
    const generation = restored.current!.generation; restored.save(fixtureFcmCredentials); expect(restored.current!.generation).not.toBe(generation);
    restored.save(null); expect(restored.current?.credentials).toBeNull(); expect(restored.status().stored).toBe(false);
    expect(new FcmConfiguration(f.directory, f.encryption).current?.credentials).toBeNull();
    if (process.platform !== "win32") expect(statSync(f.setup.path).mode & 0o777).toBe(0o600);
  });
  it("expires, cancels and replaces pending reviews without letting stale IDs consume a newer candidate", () => {
    vi.useFakeTimers(); const f = fixture(), first = f.setup.stage(fixtureFcmCredentials), second = f.setup.stage(fixtureFcmCredentials);
    expect(() => f.setup.take(first.importId)).toThrow("expired or was cancelled");
    f.setup.cancel(first.importId); expect(f.setup.take(second.importId)).toEqual(fixtureFcmCredentials);
    expect(() => f.setup.take(second.importId)).toThrow("expired or was cancelled");
    const third = f.setup.stage(fixtureFcmCredentials); vi.advanceTimersByTime(300000);
    expect(() => f.setup.take(third.importId)).toThrow("expired or was cancelled");
    const fourth = f.setup.stage(fixtureFcmCredentials); vi.setSystemTime(Date.now() - 1000);
    expect(() => f.setup.take(fourth.importId)).toThrow("expired or was cancelled");
  });
  it("preserves corrupt state until explicit removal and refuses plaintext or missing OS protection", () => {
    const f = fixture(); writeFileSync(f.setup.path, json()); const corrupt = new FcmConfiguration(f.directory, f.encryption); configurations.push(corrupt);
    expect(corrupt.status()).toMatchObject({ available: false, stored: true }); expect(corrupt.current).toBeUndefined();
    expect(() => corrupt.stage(fixtureFcmCredentials)).toThrow("Secure Firebase configuration"); expect(readFileSync(corrupt.path, "utf8")).toBe(json());
    corrupt.save(null); expect(corrupt.status()).toEqual({ available: true, stored: false });
    const unprotected = new FcmConfiguration(f.directory, { ...f.encryption, available: () => false }); configurations.push(unprotected);
    expect(unprotected.status().available).toBe(false); expect(() => unprotected.save(fixtureFcmCredentials)).toThrow("Secure Firebase configuration");
    expect(() => unprotected.save(null)).toThrow("Secure Firebase configuration");
  });
  it("fails closed on encryption or filesystem commit failure", () => {
    const f = fixture(), encrypt = vi.fn(f.encryption.encrypt), setup = new FcmConfiguration(f.directory, { ...f.encryption, encrypt }); configurations.push(setup);
    setup.save(fixtureFcmCredentials); encrypt.mockImplementation(() => { throw new Error("secret encryption failure"); });
    expect(() => setup.save(null)).toThrow("Secure Firebase configuration"); expect(setup.status().available).toBe(false); expect(setup.current).toBeUndefined();
    const other = fixture(); rmSync(other.directory, { recursive: true });
    expect(() => other.setup.save(fixtureFcmCredentials)).toThrow("Secure Firebase configuration"); expect(other.setup.current).toBeUndefined();
  });
});
