import { describe, expect, it } from "vitest";

import {
  FrameReader,
  MAX_RPC_FRAME_BYTES,
  RpcDecodeError,
  decodeMessage,
  encodeMessage,
} from "./jsonRpc";

/**
 * The wire format, tested against the byte sequences a pipe actually produces.
 *
 * `agentd` is unchanged by the host migration, so the only way this layer can break
 * the product is by misreading its stream. The cases below are the ones a
 * hand-written test usually skips and a real connection hits within seconds.
 */
describe("frame reading", () => {
  it("splits a chunk that carries several whole frames", () => {
    const reader = new FrameReader();
    expect(reader.push(Buffer.from('{"a":1}\n{"b":2}\n'))).toEqual(['{"a":1}', '{"b":2}']);
  });

  it("joins a frame that arrived in pieces", () => {
    const reader = new FrameReader();
    expect(reader.push(Buffer.from('{"met'))).toEqual([]);
    expect(reader.push(Buffer.from('hod":"x"}'))).toEqual([]);
    expect(reader.push(Buffer.from("\n"))).toEqual(['{"method":"x"}']);
  });

  /**
   * The case that would otherwise corrupt a transcript silently: a multi-byte
   * character split across two reads. Bytes are held until the newline, so the
   * decode sees a whole character and the Chinese in a message survives.
   */
  it("keeps a character that was split across two chunks", () => {
    const reader = new FrameReader();
    const payload = Buffer.from('{"text":"批准"}\n', "utf8");
    const at = payload.indexOf(Buffer.from("准", "utf8")) + 1;
    expect(reader.push(payload.subarray(0, at))).toEqual([]);
    const frames = reader.push(payload.subarray(at));
    expect(frames).toEqual(['{"text":"批准"}']);
    expect(JSON.parse(frames[0]).text).toBe("批准");
  });

  it("tolerates the CRLF a Windows pipe may add", () => {
    const reader = new FrameReader();
    expect(reader.push(Buffer.from('{"a":1}\r\n'))).toEqual(['{"a":1}']);
  });

  it("refuses a frame past the ceiling instead of growing without bound", () => {
    const reader = new FrameReader(64);
    expect(() => reader.push(Buffer.from("x".repeat(65)))).toThrow(RpcDecodeError);
    // The ceiling is the same one `synchord-protocol` enforces.
    expect(MAX_RPC_FRAME_BYTES).toBe(16 * 1024 * 1024);
  });

  it("refuses a frame that is not UTF-8", () => {
    const reader = new FrameReader();
    expect(() => reader.push(Buffer.from([0xff, 0xfe, 0x0a]))).toThrow(/not UTF-8/);
  });

  it("returns a trailing frame that never got its newline", () => {
    const reader = new FrameReader();
    reader.push(Buffer.from('{"a":1}'));
    expect(reader.flush()).toEqual(['{"a":1}']);
    expect(reader.flush()).toEqual([]);
  });
});

/**
 * `synchord-protocol` decodes with an untagged enum whose order is Request,
 * Notification, Success, Error. A frame with both `id` and `method` is a
 * request; the same frame read as a notification would be an approval nobody
 * answers.
 */
describe("message classification", () => {
  it("reads a request, not a notification, when an id is present", () => {
    const message = decodeMessage('{"jsonrpc":"2.0","id":7,"method":"approval.request","params":{"a":1}}');
    expect(message.kind).toBe("request");
    expect(message.kind === "request" && message.request.id).toBe(7);
  });

  it("reads a notification when there is no id", () => {
    const message = decodeMessage('{"jsonrpc":"2.0","method":"session.event","params":null}');
    expect(message.kind).toBe("notification");
  });

  it("distinguishes a success from an error response", () => {
    expect(decodeMessage('{"jsonrpc":"2.0","id":1,"result":{"ok":true}}').kind).toBe("success");
    const failed = decodeMessage('{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"no"}}');
    expect(failed.kind).toBe("error");
    expect(failed.kind === "error" && failed.error.message).toBe("no");
  });

  it("keeps a null result distinct from a response with no result at all", () => {
    expect(decodeMessage('{"jsonrpc":"2.0","id":1,"result":null}').kind).toBe("success");
    expect(() => decodeMessage('{"jsonrpc":"2.0","id":1}')).toThrow(RpcDecodeError);
  });

  it("accepts string ids, which a native peer may send", () => {
    const message = decodeMessage('{"jsonrpc":"2.0","id":"approval-1","method":"approval.request"}');
    expect(message.kind === "request" && message.request.id).toBe("approval-1");
  });

  it("refuses a frame that does not claim JSON-RPC 2.0", () => {
    expect(() => decodeMessage('{"id":1,"method":"x"}')).toThrow(/unsupported JSON-RPC version/);
    expect(() => decodeMessage('{"jsonrpc":"1.0","id":1,"method":"x"}')).toThrow(/unsupported JSON-RPC version/);
  });

  it("encodes one newline-terminated frame", () => {
    expect(encodeMessage({ jsonrpc: "2.0", id: 1, method: "x", params: {} })).toBe(
      '{"jsonrpc":"2.0","id":1,"method":"x","params":{}}\n',
    );
  });
});
