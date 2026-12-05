import { describe, expect, it } from "vitest";

import { alreadySettled, dismisses, liveConnectionsOf, onConnection, requestKeys, sameRequest } from "./agentdRequests";

describe("the keys a host gives a request it shares with a phone", () => {
  it("reads them from a request or a dismissal, and nothing from a host that sent none", () => {
    expect(requestKeys({ id: 7, requestId: "r1", connectionId: "c1" })).toEqual({ requestId: "r1", connectionId: "c1" });
    expect(requestKeys({ requestId: "r1" })).toEqual({ requestId: "r1" });
    expect(requestKeys({ id: 7 })).toBeUndefined();
    expect(requestKeys({ requestId: "", connectionId: "c1" })).toBeUndefined();
    expect(requestKeys(null)).toBeUndefined();
  });

  it("tells one request from another that reuses its RPC id after a reconnect", () => {
    expect(sameRequest({ rpcId: 7, requestId: "r1", connectionId: "c1" }, { rpcId: 7, requestId: "r1", connectionId: "c1" })).toBe(true);
    expect(sameRequest({ rpcId: 7, requestId: "r1", connectionId: "c1" }, { rpcId: 7, requestId: "r2", connectionId: "c2" })).toBe(false);
    // Without keys, the RPC id is all there is.
    expect(sameRequest({ rpcId: 7 }, { rpcId: 7 })).toBe(true);
    expect(sameRequest({ rpcId: 7 }, { rpcId: 8 })).toBe(false);
  });

  it("drops what an earlier connection asked, and keeps the queue itself when nothing is dropped", () => {
    const queue = [{ rpcId: 1, connectionId: "c1" }, { rpcId: 2 }, { rpcId: 3, connectionId: "c2" }];
    expect(onConnection(queue, "c2")).toEqual([{ rpcId: 2 }, { rpcId: 3, connectionId: "c2" }]);
    expect(onConnection(queue, null)).toBe(queue);
    const current = [{ rpcId: 3, connectionId: "c2" }];
    expect(onConnection(current, "c2")).toBe(current);
  });

  // Two services: the host names every live
  // connection, and one service's request keeps the other's waiting ones.
  it("keeps what any live connection asked where the host names them all, as a request carries them", () => {
    const queue = [{ rpcId: 1, connectionId: "wsl" }, { rpcId: 2, connectionId: "windows" }, { rpcId: 3, connectionId: "ended" }];
    expect(onConnection(queue, "windows+wsl")).toEqual([{ rpcId: 1, connectionId: "wsl" }, { rpcId: 2, connectionId: "windows" }]);
    expect(liveConnectionsOf({ connectionId: "windows", liveConnections: "windows+wsl" })).toBe("windows+wsl");
    expect(liveConnectionsOf({ connectionId: "windows" })).toBe("windows");
    expect(liveConnectionsOf({})).toBeUndefined();
  });

  it("matches a dismissal by its key when both carry one, else by the domain id alone", () => {
    expect(dismisses({ requestId: "r1" }, { requestId: "r1" })).toBe(true);
    expect(dismisses({ requestId: "r1" }, { requestId: "r2" })).toBe(false);
    expect(dismisses({}, { requestId: "r2" })).toBe(true);
    expect(dismisses({ requestId: "r1" }, {})).toBe(true);
  });

  it("knows a refusal nobody waits for from a real failure", () => {
    expect(alreadySettled(new Error("remote RPC error -32040: This request is no longer pending."))).toBe(true);
    expect(alreadySettled(new Error("the agentd request is no longer pending"))).toBe(true);
    expect(alreadySettled(new Error("agentd is not connected"))).toBe(false);
  });
});
