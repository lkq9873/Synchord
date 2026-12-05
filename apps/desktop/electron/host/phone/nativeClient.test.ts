import { randomUUID } from "node:crypto";
import { describe, expect, it } from "vitest";
import { connectDesktop, pairDesktop } from "../../../../../packages/phone-client/nativePairing";
import { CommandId, GatewayError } from "../../../../../packages/phone-client/gateway";
import { gatewayFixture, ORIGIN } from "./testOperations";
import { loopbackTransport } from "./testNativeClient";

describe("the native client against the real phone HTTP gateway", () => {
  it("pairs, confirms identity, keeps uncertain operation identity and observes revocation without relaxing browser authority", async () => {
    const fixture = await gatewayFixture();
    try {
      const network = loopbackTransport(fixture.port);
      const { code } = await fixture.gateway.createPairingCode();
      const device = await pairDesktop(ORIGIN, code, "Native Android fixture", network);
      const { gateway } = await connectDesktop(device, network, randomUUID);
      expect(device.deviceId).not.toBe(fixture.device.id);
      expect((await gateway.socketTicket()).protocol).toBe("synchord.phone.v1");
      const command = new CommandId(randomUUID);
      let lost = true;
      const uncertain = { rpc: async <T,>(method: string, params: Record<string, unknown>, id?: string) => {
        const result = await gateway.rpc<T>(method, params, id);
        if (lost) { lost = false; throw new TypeError("Response lost after acceptance"); }
        return result;
      } };
      const params = { sessionId: "session", prompt: "Fixture only" };
      await expect(command.run(uncertain, "turn.start", params)).rejects.toThrow(/lost/);
      await command.run(uncertain, "turn.start", params);
      expect(fixture.service.sent.filter((frame) => frame.method === "turn.start")).toHaveLength(1);
      // The gateway still rejects a browser/native request with no Origin.
      const noOrigin = await network(`${ORIGIN}/phone/api/v1/ws-ticket`, {
        method: "POST", headers: { Authorization: `Bearer ${device.token}`, "Content-Type": "application/json" }, body: "{}",
      });
      expect(noOrigin.status).toBe(403);
      await fixture.gateway.revokeDevice(device.deviceId);
      const error = await gateway.bootstrap().catch((cause) => cause);
      expect(error).toBeInstanceOf(GatewayError);
      expect(error.unauthorized).toBe(true);
    } finally { await fixture.close(); }
  });
});
