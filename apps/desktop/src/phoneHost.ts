/** Local workbench helpers for Claude's Settings UI; never used by the PWA. */
import { invokeHost, listenHost } from "./desktopHost";
import type { PhoneConfiguration, PhoneLocalStatus, PhoneWorkflowSummary, PhoneWorkflowStop } from "./phoneContract";

export const phoneGetStatus = () => invokeHost("phoneGetStatus", {});
export const phoneConfigure = (change: Partial<PhoneConfiguration>) => invokeHost("phoneConfigure", change);
export const phonePrepareFcmSender = () => invokeHost("phonePrepareFcmSender", {});
export const phoneConfirmFcmSender = (importId: string) => invokeHost("phoneConfirmFcmSender", { importId });
export const phoneCancelFcmSender = (importId: string) => invokeHost("phoneCancelFcmSender", { importId });
export const phoneRemoveFcmSender = () => invokeHost("phoneRemoveFcmSender", {});
export const phoneCreatePairingCode = () => invokeHost("phoneCreatePairingCode", {});
export const phoneCancelPairingCode = () => invokeHost("phoneCancelPairingCode", {});
export const phoneRevokeDevice = (deviceId: string) => invokeHost("phoneRevokeDevice", { deviceId });
export const onPhoneStatus = (handler: (status: PhoneLocalStatus) => void) => listenHost("phone-status", handler);
export const phoneCheckTailscale = () => invokeHost("phoneCheckTailscale", {});
export const phoneSetUpTailscale = () => invokeHost("phoneSetUpTailscale", {});
export const phoneCancelTailscaleSetup = () => invokeHost("phoneCancelTailscaleSetup", {});
export const phoneSetUpRelay = (url: string, claim?: string) => invokeHost("phoneSetUpRelay", { url, ...(claim ? { claim } : {}) });
export const phoneRemoveRelay = () => invokeHost("phoneRemoveRelay", {});

export const phoneGetPendingRequests = () => invokeHost("phoneGetPendingRequests", {});
export const phonePublishWorkflows = (runs: PhoneWorkflowSummary[]) => invokeHost("phonePublishWorkflows", { runs });
export const phoneCompleteWorkflowStop = (result: { requestId: string; accepted: boolean; error?: string }) => invokeHost("phoneCompleteWorkflowStop", result);
export const onPhoneWorkflowStop = (handler: (event: PhoneWorkflowStop) => void) => listenHost("phone-workflow-stop", handler);
/** A conversation a paired phone changed or deleted: the list is read again. */
export const onPhoneSessionsChanged = (handler: (event: { sessionId: string; deleted: boolean }) => void) => listenHost("phone-sessions-changed", handler);
