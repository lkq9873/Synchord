import { randomUUID } from "node:crypto";
import { afterEach, describe, expect, it } from "vitest";
import { PhoneConnection } from "../../../../../packages/phone-client/connection";
import { Gateway } from "../../../../../packages/phone-client/gateway";
import { pinnedFetch } from "../../../../../packages/phone-client/nativeAuthority";
import { readPhoneCommand } from "../../../../../packages/phone-client/commandRecovery";
import { gatewayFixture, ORIGIN, rpc } from "./testOperations";
import { loopbackTransport } from "./testNativeClient";

/**
 * A conversation renamed, favoured, archived or deleted from the phone, as
 * the desktop's list does it: through the gateway's
 * ledger to the service's own `session.update` and `session.delete`, the
 * desktop told to read its list again.
 */
const closers: Array<() => void | Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0).reverse()) await close(); });

async function client() {
  const changed: Array<{ sessionId: string; deleted: boolean }> = [];
  const f = await gatewayFixture({ sessionsChanged: (event) => changed.push(event) }); closers.push(f.close);
  f.service.override((method, params) => {
    if (method === "session.update") {
      const session = f.service.sessions.find((entry) => entry.sessionId === params.sessionId);
      if (!session) throw new Error("durable session not found");
      Object.assign(session, params);
      return session;
    }
    if (method === "session.delete") {
      const before = f.service.sessions.length;
      f.service.sessions.splice(0, f.service.sessions.length, ...f.service.sessions.filter((entry) => entry.sessionId !== params.sessionId));
      return { deleted: f.service.sessions.length < before };
    }
    return undefined;
  });
  const transport = loopbackTransport(f.port);
  const gateway = new Gateway(f.token, pinnedFetch(ORIGIN, transport), randomUUID);
  const connection = new PhoneConnection(gateway, { origin: ORIGIN, serverId: f.serverId, deviceId: f.device.id, requestId: randomUUID,
    makeSocket: (url, protocols) => new WebSocket(`ws://127.0.0.1:${f.port}${new URL(url).pathname}`, { protocols, headers: { Origin: ORIGIN } } as unknown as string[]) });
  closers.push(() => connection.dispose()); connection.setForeground(true);
  await expect.poll(() => connection.open).toBe(true);
  await expect.poll(() => connection.snapshot().state?.catalog?.sessions.length).toBeGreaterThan(0);
  return { ...f, connection, changed };
}

describe("managing conversations from the phone", () => {
  it("offers it, and renames, favours, archives and deletes through the service", async () => {
    const f = await client();
    expect(f.connection.snapshot().features).toContain("manage");
    const id = f.service.sessions[0].sessionId;

    await expect(f.connection.actions.prepareRename(id, "  Fix the login timeout  ").run()).resolves.toEqual({ accepted: true });
    await expect(f.connection.actions.prepareFavorite(id, true).run()).resolves.toEqual({ accepted: true });
    await expect(f.connection.actions.prepareArchive(id, true).run()).resolves.toEqual({ accepted: true });
    const updates = f.service.sent.filter((frame) => frame.method === "session.update").map((frame) => frame.params);
    // One change at a time; a name is the person's own (no derived source).
    expect(updates).toEqual([{ sessionId: id, title: "Fix the login timeout" }, { sessionId: id, favorite: true }, { sessionId: id, archived: true }]);

    await expect(f.connection.actions.prepareDelete(id).run()).resolves.toEqual({ deleted: true });
    expect(f.service.sent.filter((frame) => frame.method === "session.delete").map((frame) => frame.params)).toEqual([{ sessionId: id }]);
    expect(f.changed).toEqual([
      { sessionId: id, deleted: false }, { sessionId: id, deleted: false }, { sessionId: id, deleted: false }, { sessionId: id, deleted: true },
    ]);
    // Gone from the list the phone reads.
    await expect.poll(() => f.connection.snapshot().state?.catalog?.sessions.some((entry) => entry.sessionId === id)).toBe(false);
  });

  it("refuses an empty name, two changes at once, and a conversation the desktop does not list", async () => {
    const f = await client();
    const id = f.service.sessions[0].sessionId;
    expect(() => f.connection.actions.prepareRename(id, "   ")).toThrow(/name/);
    expect(() => f.connection.actions.prepareDelete("not-listed")).toThrow(/unavailable/);
    for (const params of [{ sessionId: id, title: "A", favorite: true }, { sessionId: id }, { sessionId: id, favorite: "yes" }, { sessionId: id, title: "  " }]) {
      const answer = await rpc(f, "session.update", params);
      expect(answer.json.error?.code, JSON.stringify(params)).toBe(-32602);
    }
    const missing = await rpc(f, "session.delete", { sessionId: "not-listed" });
    expect(missing.json.error?.code).toBe(-32004);
    expect(f.service.sent.some((frame) => frame.method === "session.update" || frame.method === "session.delete")).toBe(false);
    expect(f.changed).toEqual([]);
  });

  it("restores a saved rename or delete under its own id, and reads nothing else", () => {
    const owner = { bootId: "boot", connectionId: "connection" };
    const record = (method: string, params: unknown) => ({ version: 1, method, id: "command-1", encodedParams: JSON.stringify(params), owner, firstSentAt: 1, unknown: false });
    expect(readPhoneCommand(record("session.update", { sessionId: "s", title: "Name" })).method).toBe("session.update");
    expect(readPhoneCommand(record("session.delete", { sessionId: "s" })).method).toBe("session.delete");
    for (const params of [{ sessionId: "s", title: "A", archived: true }, { sessionId: "s", title: " " }, { sessionId: "s", favorite: 1 }, { sessionId: "s", extra: true }]) {
      expect(() => readPhoneCommand(record("session.update", params)), JSON.stringify(params)).toThrow();
    }
  });
});
