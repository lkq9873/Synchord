import { randomUUID } from "expo-crypto";
import type { Gateway } from "../../../../packages/phone-client/gateway";
import { PhoneActions, type PhoneActionObservation } from "../../../../packages/phone-client/operations";

/** Native screens provide observations; UUIDs always come from the native SDK. */
export function createPhoneActions(gateway: Pick<Gateway, "rpc">, observe: () => PhoneActionObservation): PhoneActions {
  return new PhoneActions(gateway, observe, randomUUID);
}

export { PhoneActionUnavailable } from "../../../../packages/phone-client/operations";
export type { PhoneActions, PhoneCommand, PhoneActionObservation, PhoneCommandStatus } from "../../../../packages/phone-client/operations";
