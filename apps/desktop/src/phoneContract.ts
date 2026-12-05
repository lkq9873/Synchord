import type { RpcId } from "./desktopHostContract";
import type { AgentAuthState } from "./generated/AgentAuthState";
import type { AgentKind } from "./generated/AgentKind";
import type { AgentModel } from "./generated/AgentModel";
import type { AgentQuotaWindow } from "./generated/AgentQuotaWindow";
import type { ApprovalRequest } from "./generated/ApprovalRequest";
import type { CollaborationRun } from "./generated/CollaborationRun";
import type { DurableProject } from "./generated/DurableProject";
import type { DurableSession } from "./generated/DurableSession";
import type { SessionSnapshot } from "./generated/SessionSnapshot";
import type { SessionRuntimeState } from "./generated/SessionRuntimeState";
import type { ModelReasoningEfforts } from "./generated/ModelReasoningEfforts";
import type { QuotaUnavailableReason } from "./generated/QuotaUnavailableReason";
import type { RunMemberStatus } from "./generated/RunMemberStatus";
import type { RunReviewLoopOutcome } from "./generated/RunReviewLoopOutcome";
import type { RunStatus } from "./generated/RunStatus";
import type { SessionConfigChoice } from "./generated/SessionConfigChoice";
import type { SessionTasks } from "./generated/SessionTasks";
import type { SessionTransport } from "./generated/SessionTransport";
import type { TurnId } from "./generated/TurnId";
import type { UserInputRequest } from "./generated/UserInputRequest";
import type { SequentialRunStatus, SequentialStepStatus } from "./sequentialWorkflow";
import type { SequentialStepRole } from "./sequentialRecipes";

/** Browser-safe phone gateway contract. */
// `manage`: rename, favourite, archive and delete a conversation.
// `runs`: collaboration runs followed and acted on -- competitions, reviews, discussions.
export type PhoneFeature = "pairing" | "sessions" | "operations" | "push" | "workflows" | "native_push" | "manage" | "runs" | "quota" | "accounts"
  /** Accounts and sign-in on the side asked (`side` on `agent.list`, `agent.account`, `agent.signIn.start`). */
  | "sides";

export interface PhoneDevice {
  id: string;
  name: string;
  createdAtUnixMs: number;
  lastSeenAtUnixMs: number;
  pushSubscribed: boolean;
}

export interface PhoneServiceState {
  connected: boolean;
  connectionId: string | null;
  reason?: string;
  /**
   * With WSL's and Windows' services at once (phase 4): each, and whether it
   * answers. The accounts page shows one at a time, as the desktop's Usage
   * and accounts does; absent with one service.
   */
  sides?: PhoneSide[];
}

/** A Windows desktop's two services, by where they run. */
export type PhoneSideName = "wsl" | "windows";
export interface PhoneSide { side: PhoneSideName; connected: boolean }

export interface PhoneBootstrap {
  protocolVersion: 1;
  serverId: string;
  bootId: string;
  device: PhoneDevice;
  features: PhoneFeature[];
  service: PhoneServiceState;
  push: PhonePushStatus;
  nativePush?: PhoneNativePushStatus;
}

export interface PhoneHttpError {
  error: { code: string; message: string; retryAfterSeconds?: number };
}

export interface PhonePairingCode {
  code: string;
  expiresAtUnixMs: number;
  /** The link the QR code shows: the Tailscale page's, or the relay's where there is no Tailscale address. */
  url: string;
  /** The relay's pairing link, with its room and key, while this desktop has a relay. */
  relayUrl?: string;
}

export interface PhonePairResponse {
  device: PhoneDevice;
  token: string;
  serverId: string;
  protocolVersion: 1;
}

export interface PhoneConfiguration {
  enabled: boolean;
  port: number;
  publicOrigin: string | null;
}

/** Tailscale on this computer, as the desktop reads it. */
export interface PhoneTailscale {
  state: "not_found" | "not_running" | "needs_login" | "running" | "unknown";
  /** Whether Tailscale serves the gateway's port over HTTPS; null when that could not be read. */
  serveConfigured: boolean | null;
  reason?: string;
  /** The HTTPS origin Tailscale serves the gateway at. */
  servedOrigin?: string;
  /** Whether the tailnet has HTTPS certificates on, which Serve needs. */
  https?: boolean;
  /** Tailscale's sign-in page, while it waits for one. */
  loginUrl?: string;
  /** Whether Funnel also puts that origin on the public internet. */
  funnel?: boolean;
  /** A setup the user started: while it runs, and how the last one ended. */
  setup?: PhoneTailscaleSetup;
}

export interface PhoneTailscaleSetup {
  running: boolean;
  /** Tailscale's page for turning HTTPS on in the tailnet, when it asked for it. */
  consentUrl?: string;
  error?: string;
  cancelled?: boolean;
}

export interface PhoneLocalStatus extends PhoneConfiguration {
  push?: PhonePushStatus;
  nativePush?: PhoneNativePushStatus;
  nativePushSetup?: PhoneFcmSetup;
  listening: boolean;
  pageUrl: string | null;
  serverId: string;
  connected: boolean;
  features: PhoneFeature[];
  tailscale: PhoneTailscale;
  relay: PhoneRelayStatus;
  devices: PhoneDevice[];
  error?: string;
}

/**
 * The person's own relay on Cloudflare (services/relay): its address
 * while this desktop has a room there, and how the desktop's connection to
 * it stands. Its secrets stay in the main process; only the pairing code's
 * `relayUrl` carries the phones' key, to be shown as a QR code.
 */
export interface PhoneRelayStatus {
  /** Whether a room can be kept here: it needs the system's protected storage. */
  available: boolean;
  url: string | null;
  state: "connecting" | "connected" | "offline" | "stopped";
  detail?: string;
  reason?: string;
  /**
   * The last phone the relay turned away in the past hour, and why: an app
   * that kept a pairing code's key (`old_app`), or one holding the room's
   * key from before each phone had its own (`shared_key`). Either way its
   * app is to be updated and paired again.
   */
  refused?: { reason: "old_app" | "shared_key"; atUnixMs: number };
}

export const PHONE_LOCAL_COMMANDS = [
  "phoneGetStatus", "phoneConfigure", "phoneCreatePairingCode",
  "phoneCancelPairingCode", "phoneRevokeDevice", "phoneGetPendingRequests",
  "phonePublishWorkflows", "phoneCompleteWorkflowStop",
  "phoneCheckTailscale", "phoneSetUpTailscale", "phoneCancelTailscaleSetup",
  "phonePrepareFcmSender", "phoneConfirmFcmSender", "phoneCancelFcmSender", "phoneRemoveFcmSender",
  "phoneSetUpRelay", "phoneRemoveRelay",
] as const;
export type PhoneLocalCommand = typeof PHONE_LOCAL_COMMANDS[number];

/** Local workbench only. No file path, key or OAuth token crosses the bridge. */
export type PhoneFcmSetup = { available: boolean; stored: boolean; reason?: string };
export type PhoneFcmImport = { importId: string; projectId: string; replacing: boolean; expiresAtUnixMs: number };

export type PhoneAction = { available: boolean; reason?: string };
export type PhoneSessionSummary = Pick<DurableSession,
  "sessionId" | "workspaceRoot" | "workspacePath" | "agent" | "agentVersion" |
  "transport" | "title" | "favorite" | "archived" | "createdAtUnixMs" | "updatedAtUnixMs"
> & {
  runtime: SessionRuntimeState | null;
  live: boolean | null;
  activeTurnId?: TurnId;
  /** Its project's own name, where the computer lists the project: shown in place of the folder's. */
  projectName?: string;
  pending: { approvals: number; inputs: number };
  actions: { start: PhoneAction; cancel: PhoneAction; steer: PhoneAction };
};
export type PhoneCatalog = { projects: DurableProject[]; sessions: PhoneSessionSummary[] };
export type PhoneSessionView = {
  session: PhoneSessionSummary; snapshot: SessionSnapshot; live: boolean; unavailableReason?: string;
};
export type PhonePending =
  | { kind: "approval"; requestId: string; request: ApprovalRequest }
  | { kind: "input"; requestId: string; request: UserInputRequest };
export type PhoneDismissReason = "answered" | "withdrawn" | "service_disconnected" | "unavailable";
export type PhoneTaskGroup = { sessionId: string; tasks: SessionTasks | null };
export type PhoneWorkflowSummary = {
  id: string; name: string; updatedAtUnixMs: number; status: SequentialRunStatus;
  currentStepIndex: number; steps: Array<{
    id: string; role: SequentialStepRole; sessionId: string; status: SequentialStepStatus; turnId?: string;
  }>;
  canStop: boolean; stopReason?: string;
};
export type PhoneWorkflowState = {
  revision: number; observing: boolean; runs: PhoneWorkflowSummary[]; unavailableReason?: string;
};
/**
 * A collaboration run as a phone's lists show it:
 * what it is, how it stands and who takes part. `run.read` gives the rest.
 */
export type PhoneRunSummary = {
  runId: string; kind: "competition" | "review" | "discussion"; task: string; status: RunStatus;
  workspacePath: string; originSessionId: string | null;
  members: Array<{ memberId: string; agent: AgentKind; status: RunMemberStatus; sessionId: string | null }>;
  /** A review in rounds: its reviewer, the round under way or last kept of how many, what the last decided round left. */
  review?: { reviewer: AgentKind; round: number; maxRounds: number; findingsLeft: number; outcome: RunReviewLoopOutcome | null };
  /** A discussion: its contributions so far, and the member speaking now. */
  discussion?: { contributions: number; speakingMemberId?: string };
  /** The member ranked first once ranked, the member adopted once adopted. */
  firstMemberId?: string; adoptedMemberId?: string;
  version: number; createdAtUnixMs: number; updatedAtUnixMs: number;
};
export type PhoneRunState = { observing: boolean; runs: PhoneRunSummary[]; unavailableReason?: string };
/** One run as the phone reads it: its diffs left out and its longest words cut, which `trimmed` says. */
export type PhoneRunView = { run: CollaborationRun; trimmed: boolean };
export type PhoneState = {
  revision: number; service: PhoneServiceState; catalog: PhoneCatalog | null;
  pending: PhonePending[]; tasks: PhoneTaskGroup[] | null; workflows: PhoneWorkflowState;
  /** Absent from a desktop before collaboration reached the phone. */
  runs?: PhoneRunState;
};
export type PhoneSocketTicket = { ticket: string; expiresAtUnixMs: number; protocol: "synchord.phone.v1" };
export type PhoneRpcRequest = { jsonrpc: "2.0"; id: string; method: string; params: Record<string, unknown> };
export type PhoneRpcResponse = { jsonrpc: "2.0"; id: string; result: unknown }
  | { jsonrpc: "2.0"; id: string; error: { code: number; message: string } };

/** Command outcomes are retained for this long; a later retry is unsafe. */
export const PHONE_COMMAND_RETENTION_MS = 24 * 60 * 60 * 1000;

export type PhoneDesktopRequest = { id: RpcId; requestId: string; connectionId: string } & (
  | { method: "approval.request"; params: ApprovalRequest }
  | { method: "input.request"; params: UserInputRequest }
);
export type PhoneWorkflowStop = { requestId: string; runId: string; workflowRevision: number };

export type PhonePushStatus = { available: boolean; applicationServerKey?: string; reason?: string; lastError?: string };
export type PhoneNativePushStatus = { provider: "fcm"; configured: boolean; available: boolean; projectId?: string; reason?: string; lastError?: string };
/** The language the phone shows; its notification text is written in it. */
export type PhoneNotificationLocale = "zh-Hans" | "en" | "ja";
export const PHONE_NOTIFICATION_LOCALES: readonly PhoneNotificationLocale[] = ["zh-Hans", "en", "ja"];
export type PhoneNativePushRegistration = {
  provider: "fcm"; projectId: string; token: string;
  notifications: { approval: boolean; input: boolean; turnCompleted: boolean };
  /** Absent from older phones, which get English. */
  locale?: PhoneNotificationLocale;
};
/**
 * How long a tapped notification can still open its target. A request is
 * opened only while it is still pending, so this bounds the receipt, not the
 * request. Google stops trying to deliver it after the shorter delivery TTL.
 */
export const NATIVE_PUSH_EVENT_LIFETIME_MS = 24 * 60 * 60 * 1000;
export const NATIVE_PUSH_DELIVERY_TTL_MS = 60 * 60 * 1000;
/** Opaque enrollment identity; never a desktop, session or pairing credential. */
export type PhoneNativePushReceipt = { subscribed: true; registrationId: string };
/** Resolved only on the authenticated gateway; never sent to Google. */
export type PhoneNativePushEvent = {
  version: 1; eventId: string; kind: "approval" | "input" | "turn_completed";
  sessionId: string; turnId?: string; requestId?: string; expiresAtUnixMs: number;
};
export type PhonePushSubscriptionParams = {
  subscription: { endpoint: string; expirationTime: number | null; keys: { p256dh: string; auth: string } };
  notifications: { approval: boolean; input: boolean; turnCompleted: boolean };
};
export type PhonePushPayload = {
  version: 1; eventId: string; kind: "approval" | "input" | "turn_completed";
  sessionId: string; turnId?: string; requestId?: string;
  title: string; body: string; url: string; tag: string; sentAtUnixMs: number;
};

/**
 * An Agent as a new conversation from the phone starts it (`agent.list`): on
 * the transport the desktop would choose, with what that transport offers.
 * `launch` says which of model, effort and approval mode may be chosen.
 */
export type PhoneAgent = {
  id: AgentKind; name: string; available: boolean;
  transport?: SessionTransport;
  models: string[]; modelDetails?: AgentModel[];
  reasoningEfforts: string[]; modelReasoningEfforts?: ModelReasoningEfforts[];
  permissionModes: SessionConfigChoice[];
  /** Approval modes that turn approvals off: chosen only with `acknowledged`. */
  dangerousPermissionModes: string[];
  launch: { model: boolean; reasoningEffort: boolean; permissionMode: boolean };
};
/** An Agent's sign-in as the phone shows it (`agent.account`): the desktop's Usage card, its account part. */
export type PhoneAccount = {
  agent: AgentKind; name: string; available: boolean; auth: AgentAuthState;
  /** The account this check reported; absent: none reported, which is not "signed out". */
  account?: { email?: string; displayName?: string };
  subscription?: string; detail?: string;
  /** "Sign in / switch account" is there for this Agent. */
  signIn: boolean;
  /** Its conversations whose Agent runs now: a sign-in closes them first (agentd refuses otherwise). */
  live: number;
  /**
   * The account's allowance windows, as the desktop's Usage card shows them
   * (the person chose the list with each Agent's fullest window).
   * Absent: a desktop from before they were sent. Empty: none reported, which
   * is not 0% used; a window with no share is one the Agent did not measure.
   */
  quotas?: Array<Pick<AgentQuotaWindow, "label" | "usedPercent" | "remainingPercent" | "resetsAt">>;
  /** Why there are no windows, where the service could tell. */
  quotasUnavailableReason?: QuotaUnavailableReason;
  /** When the windows were reported, where that was not during this check (Muse Code's last reading). */
  quotasObservedAtMs?: number;
  /** How it is signed in ("Claude account", an API key…): Claude Code signed in without a plan has no allowance to give. */
  authMethod?: string;
};
/** A sign-in started from the phone (`agent.signIn.*`), as its terminal on the desktop shows it. */
export type PhoneSignIn = {
  flowId: string; agent: AgentKind;
  /** The terminal's screen as words, the last 16 KB. */
  text: string;
  /** Its links, in the order they came, for a button each. */
  links: string[];
  state: "running" | "succeeded" | "failed" | "cancelled";
  exitCode?: number;
};
export type PhoneCreateSessionParams = {
  workspacePath: string; agent: AgentKind;
  model?: string; reasoningEffort?: string; permissionMode?: string; acknowledged?: boolean;
};
/** What the phone may change in a conversation: its model and reasoning effort. */
export type PhoneConfigureParams = { sessionId: string; configId: "model" | "reasoning_effort"; value: string };
/** Images a turn started from the phone carries, as the desktop's attachments are limited. */
export type PhoneImageAttachment = { type: "image"; name: string; media_type: string; data_base64: string };
export const PHONE_IMAGE_LIMITS = {
  count: 8, imageBytes: 4 * 1024 * 1024, totalBytes: 8 * 1024 * 1024,
  types: ["image/png", "image/jpeg", "image/gif", "image/webp"],
} as const;
