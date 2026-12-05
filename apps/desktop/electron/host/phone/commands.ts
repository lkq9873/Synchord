import { PHONE_LOCAL_COMMANDS, type PhoneLocalCommand } from "../../../src/phoneContract";
import { PhoneGateway } from "./gateway";
import { UUID, invalidRequest, objectFields } from "./policy";

export function isPhoneCommand(command: string): command is PhoneLocalCommand {
  return (PHONE_LOCAL_COMMANDS as readonly string[]).includes(command);
}

/** Called only after the main process has authenticated the workbench surface. */
export async function phoneCommand(gateway: PhoneGateway, command: PhoneLocalCommand, payload: unknown): Promise<unknown> {
  if (command === "phoneConfigure") return gateway.configure(payload);
  if (command === "phoneConfirmFcmSender" || command === "phoneCancelFcmSender") {
    const fields = objectFields(payload, ["importId"]);
    if (typeof fields.importId !== "string" || !UUID.test(fields.importId)) invalidRequest();
    return command === "phoneConfirmFcmSender" ? gateway.confirmFcmSender(fields.importId) : gateway.cancelFcmSender(fields.importId);
  }
  if (command === "phoneRevokeDevice") {
    const fields = objectFields(payload, ["deviceId"]);
    if (typeof fields.deviceId !== "string" || !UUID.test(fields.deviceId)) invalidRequest();
    return gateway.revokeDevice(fields.deviceId);
  }
  if (command === "phoneSetUpRelay") return gateway.setUpRelay(payload);
  if (command === "phonePublishWorkflows") return gateway.publishWorkflows(payload);
  if (command === "phoneCompleteWorkflowStop") return gateway.completeWorkflowStop(payload);
  objectFields(payload, []);
  switch (command) {
    case "phoneGetPendingRequests": return gateway.getPendingRequests();
    case "phoneGetStatus": return gateway.getStatus();
    case "phonePrepareFcmSender": return gateway.prepareFcmSender();
    case "phoneRemoveFcmSender": return gateway.removeFcmSender();
    case "phoneCreatePairingCode": return gateway.createPairingCode();
    case "phoneCancelPairingCode": return gateway.cancelPairingCode();
    case "phoneCheckTailscale": return gateway.checkTailscale();
    case "phoneSetUpTailscale": return gateway.setUpTailscale();
    case "phoneCancelTailscaleSetup": return gateway.cancelTailscaleSetup();
    case "phoneRemoveRelay": return gateway.removeRelay();
  }
}
