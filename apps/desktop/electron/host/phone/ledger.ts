import { createHash } from "node:crypto";
import { chmodSync, lstatSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { PHONE_COMMAND_RETENTION_MS, type PhoneRpcRequest, type PhoneRpcResponse } from "../../../src/phoneContract";
import { AgentdRpcError } from "../agentdBridge";
import { PhoneRpcFailure, rpcError } from "./rpc";
import { UUID } from "./policy";
import { atomicWrite, storageUnavailable } from "./store";

type Entry = { deviceId: string; id: string; digest: string; createdAtUnixMs: number; result?: PhoneRpcResponse };
function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object") return `{${Object.keys(value).sort().map((key) => `${JSON.stringify(key)}:${canonical((value as Record<string, unknown>)[key])}`).join(",")}}`;
  return JSON.stringify(value);
}
const key = (deviceId: string, id: string) => `${deviceId}/${id}`;
const unknownOutcome = (id: string) => rpcError(id, new PhoneRpcFailure(-32043, "The command outcome is unknown. Refresh history and state; do not submit it under a new id."));

/** Reservation reaches durable storage before any operation. Only digests and
 * small acknowledgements/errors survive; prompts and answers never do. */
export class CommandLedger {
  private entries: Entry[] = [];
  private readonly pending = new Map<string, Promise<PhoneRpcResponse>>();
  private usable = true;
  private readonly path: string;
  constructor(private readonly directory: string, private readonly now = Date.now) {
    this.path = join(directory, "commands.json");
    try {
      let stat;
      try { stat = lstatSync(this.path); } catch (error) { if ((error as NodeJS.ErrnoException).code === "ENOENT") return; throw error; }
      if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 4 * 1024 * 1024) throw storageUnavailable();
      if (process.platform !== "win32") chmodSync(this.path, 0o600);
      const state = JSON.parse(readFileSync(this.path, "utf8"));
      if (state.version !== 1 || !Array.isArray(state.entries) || state.entries.length > 2048) throw storageUnavailable();
      const seen = new Set<string>(), counts = new Map<string, number>();
      for (const entry of state.entries) {
        if (!entry || typeof entry !== "object" || Object.keys(entry).some((field) => !["deviceId", "id", "digest", "createdAtUnixMs", "result"].includes(field))
          || !UUID.test(entry.deviceId) || !UUID.test(entry.id) || !/^[0-9a-f]{64}$/.test(entry.digest)
          || !Number.isSafeInteger(entry.createdAtUnixMs) || entry.createdAtUnixMs < 0 || seen.has(key(entry.deviceId, entry.id))) throw storageUnavailable();
        if (entry.result !== undefined && (entry.result?.jsonrpc !== "2.0" || entry.result.id !== entry.id
          || ("error" in entry.result ? !Number.isInteger(entry.result.error?.code) || typeof entry.result.error?.message !== "string"
            : !("result" in entry.result)) || Buffer.byteLength(JSON.stringify(entry.result)) > 4096)) throw storageUnavailable();
        seen.add(key(entry.deviceId, entry.id)); counts.set(entry.deviceId, (counts.get(entry.deviceId) ?? 0) + 1);
        if (counts.get(entry.deviceId)! > 128) throw storageUnavailable();
      }
      this.entries = state.entries;
    } catch { this.usable = false; }
  }
  get available(): boolean { return this.usable; }
  private save(entries: Entry[]): void {
    try { atomicWrite(this.directory, this.path, { version: 1, entries }); }
    catch { this.usable = false; throw storageUnavailable(); }
    this.entries = entries;
  }
  execute(deviceId: string, rpc: PhoneRpcRequest, operation: (submitted: () => void) => Promise<PhoneRpcResponse>): Promise<PhoneRpcResponse> {
    if (!this.usable) throw storageUnavailable();
    const digest = createHash("sha256").update(canonical({ method: rpc.method, params: rpc.params })).digest("hex");
    const commandKey = key(deviceId, rpc.id);
    // Clock rollback retains markers longer, and in-flight entries never expire.
    const retained = this.entries.filter((entry) => this.now() - entry.createdAtUnixMs < PHONE_COMMAND_RETENTION_MS || this.pending.has(key(entry.deviceId, entry.id)));
    const prior = retained.find((entry) => key(entry.deviceId, entry.id) === commandKey);
    if (prior) {
      if (prior.digest !== digest) return Promise.resolve(rpcError(rpc.id, new PhoneRpcFailure(-32042, "This command id was already used with different content.")));
      return this.pending.get(commandKey) ?? Promise.resolve(prior.result ?? unknownOutcome(rpc.id));
    }
    if (retained.length >= 2048 || retained.filter((entry) => entry.deviceId === deviceId).length >= 128) {
      return Promise.resolve(rpcError(rpc.id, new PhoneRpcFailure(-32042, "The command ledger is full. Wait for retained commands to expire.")));
    }
    const entry: Entry = { deviceId, id: rpc.id, digest, createdAtUnixMs: this.now() };
    this.save([...retained, entry]);
    let submitted = false;
    const promise = Promise.resolve().then(() => operation(() => { submitted = true; })).catch((error: unknown) => {
      return submitted && !(error instanceof AgentdRpcError) && !(error instanceof PhoneRpcFailure)
        ? unknownOutcome(rpc.id) : rpcError(rpc.id, error);
    }).then((result) => {
      // Unknown outcomes retain their marker across restart; never retry them.
      if (!("error" in result && result.error.code === -32043)) {
        if (Buffer.byteLength(JSON.stringify(result)) > 4096) return unknownOutcome(rpc.id);
        try { this.save(this.entries.map((current) => current === entry ? { ...entry, result } : current)); }
        catch { return unknownOutcome(rpc.id); }
      }
      return result;
    }).finally(() => this.pending.delete(commandKey));
    this.pending.set(commandKey, promise);
    return promise;
  }
}
