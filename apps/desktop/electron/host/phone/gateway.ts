import { randomBytes, randomUUID } from "node:crypto";

import type {
  PhoneBootstrap, PhoneFeature, PhoneLocalStatus, PhonePairingCode, PhoneRelayStatus, PhoneServiceState, PhoneTailscale,
  PhoneTailscaleSetup, PhoneWorkflowStop, PhoneFcmImport,
} from "../../../src/phoneContract";
import { base64urlBytes, relayOrigin, relayPairingLink } from "../../../../../packages/phone-client/relay/pairingLink";
import type { RelaySocketLike } from "../../../../../packages/phone-client/relay/room";
import { webRelayCrypto } from "../../../../../packages/phone-client/relay/webCrypto";
import { RelayRoomStore, newRelayRoom, relayClaim, type RelayRoom } from "../relay/roomStore";
import { RelayTunnel, type RelayKey, type RelayTunnelState } from "../relay/tunnel";
import { PhonePush } from "./push";
import type { PushEncryption } from "./pushStore";
import type { PushSender } from "./pushTransport";
import { PhoneNativePush } from "./nativePush";
import type { FcmCredentials, FcmSender } from "./fcmProvider";
import { FcmConfiguration, readFirebaseImport } from "./fcmConfiguration";
import { CommandLedger } from "./ledger";
import { WorkflowBridge } from "./workflows";
import { operate, OPERATION_METHODS, operationParams } from "./operations";
import { PhoneRpcFailure, readRpc, rpcError, rpcResult } from "./rpc";
import { PhoneSignIns, SIGN_IN_OPERATIONS, SIGN_IN_READS } from "./signIn";
import type { PhoneRpcRequest, PhoneRpcResponse } from "../../../src/phoneContract";
import { PhoneAuthorization } from "./auth";
import { PhoneError, configurationChange, invalidRequest, objectFields, publicOrigin } from "./policy";
import { PhoneServer } from "./server";
import { PhoneReadModel, type PhoneService } from "./readModel";
import { PhoneStore, publicDevice, storageUnavailable, type StoredPhoneDevice } from "./store";
import { inspectTailscale, serveThroughTailscale, type TailscaleExec } from "./tailscale";

export interface PhoneGatewayOptions {
  directory: string;
  staticRoot: string;
  service(): PhoneServiceState;
  bridge?: PhoneService;
  encryption?: PushEncryption;
  /** Trusted test injection only; no IPC setting. */
  pushSender?: PushSender;
  /** Trusted fixture memory only; production restores the protected sender. */
  fcm?: FcmCredentials;
  /** Native workbench file chooser only. No renderer-supplied path. */
  pickFcmFile?(): Promise<string | undefined>;
  /** Trusted test injection only; no IPC setting. */
  fcmSender?: FcmSender;
  workflowStop?(event: PhoneWorkflowStop): boolean;
  /** A conversation the phone renamed, favoured, archived or deleted: the desktop reads its list again. */
  sessionsChanged?(event: { sessionId: string; deleted: boolean }): void;
  /** Tailscale's CLI when this computer has one, looked up on each use. */
  tailscale?(): TailscaleExec | undefined;
  status?(status: PhoneLocalStatus): void;
  /** Trusted test injection only: the relay's socket. */
  relayConnect?(url: string, protocols: string[]): RelaySocketLike;
  /** Trusted test injection only: how long the relay has to answer the keys. */
  relayKeysMs?: number;
  /** Only tests may accept an HTTP loopback public origin. Not an IPC setting. */
  testMode?: boolean;
  now?: () => number;
}

/** How long the desktop says a phone was turned away for an old app. */
const REFUSAL_SHOWN_MS = 60 * 60_000;

/** Host lifecycle/configuration is serialized; pairing commits synchronously. */
export class PhoneGateway {
  private readonly store: PhoneStore;
  private readonly authorization: PhoneAuthorization;
  private readonly model: PhoneReadModel;
  private readonly signIns: PhoneSignIns | undefined;
  private readonly push: PhonePush | undefined;
  private nativePush: PhoneNativePush | undefined;
  private readonly fcmConfiguration: FcmConfiguration | undefined;
  private fcmRevision = 0;
  private fcmImporting = false;
  private readonly ledger: CommandLedger;
  private readonly workflows: WorkflowBridge;
  private listener: PhoneServer | undefined;
  private bootId = "";
  private error: string | undefined;
  private queue: Promise<unknown> = Promise.resolve();
  private closing = false;
  private tailscale: PhoneTailscale = { state: "unknown", serveConfigured: null };
  /** Counts setups, so a reading begun before one ended does not undo it. */
  private tailscaleSetups = 0;
  private tailscaleReading: Promise<void> | undefined;
  private tailscaleSetup: AbortController | undefined;
  /** Whether the relay tunnel (host/relay) carries phones to this gateway now. */
  private relayRunning = false;
  private readonly relayRooms: RelayRoomStore | undefined;
  private tunnel: { room: RelayRoom; tunnel: RelayTunnel } | undefined;
  private relayState: { state: RelayTunnelState; detail?: string } = { state: "stopped" };
  /** The last phone the relay turned away for its key; said for an hour, or until a new pairing code. */
  private relayRefused: { reason: "old_app" | "shared_key"; atUnixMs: number } | undefined;
  /**
   * The key the current pairing code's QR carries: taken by
   * the relay for that code's five minutes alone, then for nothing. It is not
   * withdrawn when the code is used: the new phone fetches its own key over
   * the same connection.
   */
  private pairingKey: { secret: Uint8Array; expiresAtUnixMs: number } | undefined;
  private pairingKeyTimer: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly options: PhoneGatewayOptions) {
    options.bridge?.enableDecisionBroker?.();
    this.store = new PhoneStore(options.directory, options.testMode);
    this.authorization = new PhoneAuthorization(this.store, options.now);
    this.ledger = new CommandLedger(options.directory, options.now);
    this.workflows = new WorkflowBridge(options.workflowStop, () => this.model?.workflowsChanged());
    this.model = new PhoneReadModel(options.service, options.bridge, () => this.workflows.state());
    this.signIns = options.bridge ? new PhoneSignIns(options.bridge, { closed: (sessionId) => options.sessionsChanged?.({ sessionId, deleted: false }) }) : undefined;
    this.push = options.encryption && this.store.available ? new PhonePush({ directory: options.directory,
      encryption: options.encryption, sender: options.pushSender, model: this.model, now: options.now,
      authorized: (id) => { try { this.authorization.device(id); return true; } catch { return false; } },
      changed: () => this.publish() }) : undefined;
    this.fcmConfiguration = options.encryption && this.store.available ? new FcmConfiguration(options.directory, options.encryption, options.now) : undefined;
    this.relayRooms = options.encryption && this.store.available ? new RelayRoomStore(options.directory, options.encryption) : undefined;
    this.nativePush = this.createNativePush(options.fcm);
  }

  /**
   * The relay tunnel says it is up or down. While it is up the gateway takes
   * the requests it carries (`RELAY_ORIGIN`); when it goes down, sockets it
   * carried end with their tickets, and only those (every
   * socket used to end with 4403, revocation's code, on any drop of the
   * relay or a quit, and the phone page forgot its pairing).
   */
  setRelayActive(active: boolean): void {
    if (this.relayRunning === active) return;
    this.relayRunning = active;
    if (!active) this.listener?.relayDown();
  }

  getStatus(): PhoneLocalStatus {
    const configuration = this.store.configuration;
    return {
      ...configuration, listening: this.listener !== undefined && !this.closing,
      pageUrl: configuration.publicOrigin ? `${configuration.publicOrigin}/phone/` : null,
      serverId: this.store.serverId, connected: this.options.service().connected,
      features: this.features(), devices: this.store.devices.map((device) => this.publicDevice(device)),
      ...(this.push ? { push: this.push.status() } : {}),
      ...(this.nativePush ? { nativePush: this.nativePush.status() } : {}),
      nativePushSetup: this.fcmConfiguration?.status() ?? { available: false, stored: false, reason: "Secure Firebase configuration is unavailable." },
      tailscale: this.tailscale,
      relay: this.relayStatus(),
      ...(!this.store.available || !this.ledger.available ? { error: storageUnavailable().message } : this.error ? { error: this.error } : {}),
    };
  }

  serviceChanged(): void { this.publish(); }

  /** Choosing a file yields outside the lifecycle queue, so an open dialog
   * cannot block revocation, disable or quit. It never saves a credential. */
  async prepareFcmSender(): Promise<PhoneFcmImport | null> {
    this.store.requireAvailable();
    if (this.closing || !this.fcmConfiguration?.available || !this.options.pickFcmFile) throw new PhoneError(503, "fcm_configuration_unavailable", "Secure Firebase import is unavailable on this desktop.");
    if (this.fcmImporting) throw new PhoneError(409, "fcm_import_running", "A Firebase file is already being chosen.");
    const revision = this.fcmRevision;
    const guard = () => { if (this.closing || revision !== this.fcmRevision) throw new PhoneError(409, "fcm_import_expired", "This Firebase import was cancelled. Choose the file again."); };
    this.fcmImporting = true; this.fcmConfiguration.cancel();
    try {
      let path: string | undefined;
      try { path = await this.options.pickFcmFile(); }
      catch { throw new PhoneError(503, "fcm_import_unavailable", "The Firebase file chooser could not be opened."); }
      guard(); if (!path) return null;
      const value = await readFirebaseImport(path); guard();
      return this.fcmConfiguration.stage(value);
    } finally { this.fcmImporting = false; }
  }

  confirmFcmSender(importId: string): Promise<PhoneLocalStatus> {
    return this.serialize(async () => {
      if (this.closing || !this.fcmConfiguration) throw new PhoneError(503, "service_unavailable", "Firebase setup is unavailable.");
      const value = this.fcmConfiguration.take(importId);
      return this.saveFcmSender(value);
    });
  }
  cancelFcmSender(importId: string): { cancelled: true } { this.fcmConfiguration?.cancel(importId); return { cancelled: true }; }
  removeFcmSender(): Promise<PhoneLocalStatus> {
    return this.serialize(async () => {
      if (this.closing || !this.fcmConfiguration) throw new PhoneError(503, "service_unavailable", "Firebase setup is unavailable.");
      return this.saveFcmSender(null);
    });
  }
  private saveFcmSender(value: FcmCredentials | null): PhoneLocalStatus {
    this.store.requireAvailable(); this.fcmRevision += 1;
    // Abort the old sender before the protected commit. Its OAuth cache and
    // observers are discarded. On an uncertain write, stay unconfigured.
    this.nativePush?.dispose();
    try { this.fcmConfiguration!.save(value); this.error = undefined; }
    finally {
      this.nativePush = this.createNativePush();
      if (this.listener && !this.closing) this.nativePush?.start(this.pushOrigin());
      this.publish();
    }
    return this.getStatus();
  }
  private createNativePush(override?: FcmCredentials): PhoneNativePush | undefined {
    const { encryption } = this.options;
    if (!encryption || !this.store.available) return undefined;
    const saved = this.fcmConfiguration?.current;
    return new PhoneNativePush({ directory: this.options.directory, encryption,
      credentials: override ?? saved?.credentials ?? undefined, senderGeneration: override ? undefined : saved?.generation,
      sender: this.options.fcmSender, model: this.model, now: this.options.now,
      authorized: (id) => { try { this.authorization.device(id); return true; } catch { return false; } }, changed: () => this.publish() });
  }

  /**
   * The address Android notifications are registered under: the relay's,
   * which is how phones reach this desktop now that Tailscale is no longer
   * offered, else a Tailscale address saved before.
   * With neither, nothing is sent.
   */
  private pushOrigin(): string | null {
    return this.relayRooms?.current?.url ?? this.store.configuration.publicOrigin;
  }

  /** Restore only this profile's switch; never start or reconnect agentd. */
  restore(): Promise<PhoneLocalStatus> {
    if (!this.store.available || !this.store.configuration.enabled) return Promise.resolve(this.getStatus());
    return this.configure({}).catch(() => this.getStatus());
  }

  async configure(change: unknown): Promise<PhoneLocalStatus> {
    // Validate before joining the queue; a renderer cannot retain a mutable
    // payload whose fields change while a previous bind is awaited.
    const validated = configurationChange(change, this.options.testMode);
    return this.serialize(async () => {
      this.store.requireAvailable();
      if (this.closing) throw new PhoneError(503, "service_unavailable", "Synchord is closing.");
      const previous = this.store.configuration;
      const next = { ...previous, ...validated };
      const old = this.listener;
      let candidate: PhoneServer | undefined;
      try {
        if (next.enabled && (!old || previous.port !== next.port)) {
          candidate = this.createListener();
          await candidate.listen(next.port);
        }
        if (this.closing) throw new PhoneError(503, "service_unavailable", "Synchord is closing.");
        this.store.replace({ configuration: next });
      } catch (error) {
        if (candidate) await candidate.close();
        throw error;
      }
      if (candidate || !next.enabled || previous.publicOrigin !== next.publicOrigin) this.authorization.cancelCode();
      if (!next.enabled) this.listener = undefined;
      else if (candidate) { this.listener = candidate; this.bootId = randomUUID(); }
      if (previous.publicOrigin !== next.publicOrigin && old === this.listener) old?.originChanged();
      this.options.bridge?.setRetainDecisions?.(!!this.listener);
      this.model.setOperations(!!this.listener && !!this.options.bridge?.respondDecision && this.ledger.available);
      // Cancel push synchronously with the saved switch/origin. Closing the old
      // HTTP listener yields and must not leave its notification work active.
      if (this.listener) { this.model.start(); this.push?.start(next.publicOrigin); this.nativePush?.start(this.pushOrigin()); }
      else { this.model.stop(); this.workflows.lost(); this.push?.pause(true); this.nativePush?.pause(true); this.signIns?.cancel(); }
      if (old && old !== this.listener) await old.close();
      this.syncRelay();
      this.error = undefined;
      this.publish();
      return this.getStatus();
    });
  }

  createPairingCode(): Promise<PhonePairingCode> {
    return this.serialize(async () => {
      this.store.requireAvailable();
      const origin = this.store.configuration.publicOrigin;
      const room = this.relayRooms?.current;
      if (this.closing || !this.listener || (!origin && !room)) {
        throw new PhoneError(503, "service_unavailable", "Turn on phone access and connect the relay before pairing.");
      }
      const pairing = this.authorization.createCode(origin ?? room!.url);
      // The turned-away phone is being paired again: its note has done its work.
      this.relayRefused = undefined;
      if (!room) return pairing;
      // A phone pairs through the relay with the room and a key from the
      // link: this code's own, unless the relay is known to be
      // one from before keys, which knows the room's one key alone. Its own
      // too before the relay has said it knows keys (it is told them on
      // connecting): no relay that knows keys pairs a phone with the room's
      // one key, and a code made as the tunnel connected, or while the relay
      // was away, carried that one (the deployed relay showed it).
      let key = room.pairSecret;
      const tunnel = this.tunnel?.tunnel;
      // On a connection that is up, what the relay answered first.
      await tunnel?.settled();
      if (tunnel && !tunnel.outdated) {
        const secret = new Uint8Array(randomBytes(32));
        this.pairingKey = { secret, expiresAtUnixMs: pairing.expiresAtUnixMs };
        clearTimeout(this.pairingKeyTimer);
        this.pairingKeyTimer = setTimeout(() => { void this.refreshRelayKeys(); }, Math.max(0, pairing.expiresAtUnixMs - (this.options.now ?? Date.now)()) + 50);
        this.pairingKeyTimer.unref?.();
        await this.refreshRelayKeys();
        if (tunnel.outdated) { this.pairingKey = undefined; clearTimeout(this.pairingKeyTimer); }
        else key = Buffer.from(secret).toString("base64url");
      }
      // The room's one key outlasts the code: the link says so, and a phone
      // keeps only such a key where it cannot fetch its own.
      const relayUrl = relayPairingLink({ relay: room.url, room: room.room, key, code: pairing.code, ...(key === room.pairSecret ? { shared: true as const } : {}) });
      return { ...pairing, url: origin ? pairing.url : relayUrl, relayUrl };
    });
  }

  /**
   * The person's relay, by its address (`wrangler deploy` prints it): a new
   * room there, with secrets made here, and the tunnel to it while the
   * gateway runs. The same address again keeps the room, and its phones; a
   * different one gives the old room up.
   */
  setUpRelay(value: unknown): Promise<PhoneLocalStatus> {
    const fields = objectFields(value, ["url", "claim"]);
    if (typeof fields.url !== "string" || fields.url.length > 512 || (fields.claim !== undefined && typeof fields.claim !== "string")) invalidRequest();
    let url: string;
    try { url = relayOrigin(fields.url); }
    catch (error) { throw new PhoneError(400, "relay_url_invalid", error instanceof Error ? error.message : "Enter the relay's https address."); }
    // The relay's deployment key, when it was deployed with one.
    const claim = typeof fields.claim === "string" && fields.claim.trim() ? relayClaim(fields.claim) : undefined;
    return this.serialize(async () => {
      this.store.requireAvailable();
      if (this.closing) throw new PhoneError(503, "service_unavailable", "Synchord is closing.");
      if (!this.relayRooms || !this.options.encryption?.available()) throw new PhoneError(503, "relay_storage_unavailable", "Secure storage for the relay is unavailable on this desktop.");
      const current = this.relayRooms.current;
      if (current?.url !== url) {
        this.stopTunnel(true);
        this.relayRooms.save(newRelayRoom(url, claim));
      } else if (claim && current.claim !== claim) {
        this.relayRooms.save({ ...current, claim });
      }
      this.syncRelay();
      if (this.listener) this.nativePush?.start(this.pushOrigin());
      this.error = undefined;
      this.publish();
      return this.getStatus();
    });
  }

  /** Leave the relay: the room is given up, its phones let go, and its secrets removed here. */
  removeRelay(): Promise<PhoneLocalStatus> {
    return this.serialize(async () => {
      if (!this.relayRooms) throw new PhoneError(503, "relay_storage_unavailable", "Secure storage for the relay is unavailable on this desktop.");
      this.stopTunnel(true);
      this.pairingKey = undefined;
      this.relayRooms.save(null);
      if (this.listener && !this.closing) this.nativePush?.start(this.pushOrigin());
      this.publish();
      return this.getStatus();
    });
  }

  cancelPairingCode(): Promise<{ cancelled: boolean }> {
    return this.serialize(async () => {
      const cancelled = this.authorization.cancelCode();
      if (this.pairingKey) { this.pairingKey = undefined; await this.refreshRelayKeys(); }
      return { cancelled };
    });
  }

  revokeDevice(deviceId: string): Promise<PhoneLocalStatus> {
    return this.serialize(async () => {
      this.authorization.revoke(deviceId);
      this.listener?.revoke(deviceId);
      this.push?.revoke(deviceId);
      this.nativePush?.unregister(deviceId);
      this.signIns?.cancel(deviceId);
      // The relay closes what it carried for that phone: its
      // own key is withdrawn, and the room's one key from before, which a
      // phone revoked may still hold, with it -- a phone that never fetched
      // its own then pairs again. So is the current code's key, which the
      // phone may have paired with minutes ago.
      this.pairingKey = undefined;
      const room = this.relayRooms?.current;
      if (room && this.relayRooms && (room.legacy || room.deviceKeys[deviceId])) {
        const deviceKeys = { ...room.deviceKeys };
        delete deviceKeys[deviceId];
        this.relayRooms.save({ ...room, deviceKeys, legacy: false });
      }
      await this.refreshRelayKeys();
      this.publish();
      return this.getStatus();
    });
  }

  /** Read-only; a reading already under way is shared. */
  async checkTailscale(): Promise<PhoneLocalStatus> {
    if (this.options.tailscale) {
      const setups = this.tailscaleSetups;
      this.tailscaleReading ??= inspectTailscale(this.options.tailscale(), this.store.configuration.port).then((reading) => {
        if (setups === this.tailscaleSetups) this.tailscale = { ...reading, ...(this.tailscale.setup ? { setup: this.tailscale.setup } : {}) };
      }).finally(() => { this.tailscaleReading = undefined; this.publish(); });
      await this.tailscaleReading;
    }
    return this.getStatus();
  }

  /**
   * The user's click in Settings, then Phone: Tailscale serves the gateway's
   * port (tailscale.ts), and the address it serves becomes the saved origin,
   * with phone access on. While Tailscale waits for HTTPS to be turned on,
   * its page is in the status for the user to open.
   */
  async setUpTailscale(): Promise<PhoneLocalStatus> {
    this.store.requireAvailable();
    if (this.closing) throw new PhoneError(503, "service_unavailable", "Synchord is closing.");
    if (this.tailscaleSetup) throw new PhoneError(409, "setup_running", "Tailscale is being set up already.");
    const controller = new AbortController();
    this.tailscaleSetup = controller;
    const progress = (setup: PhoneTailscaleSetup) => { this.tailscale = { ...this.tailscale, setup }; this.publish(); };
    progress({ running: true });
    let ended: PhoneTailscaleSetup | undefined;
    try {
      const result = await serveThroughTailscale(this.options.tailscale?.(), this.store.configuration.port, {
        signal: controller.signal, consent: (consentUrl) => progress({ running: true, consentUrl }),
      });
      this.tailscaleSetups += 1;
      this.tailscale = result.status;
      const served = result.status.servedOrigin;
      if (served && !controller.signal.aborted) {
        let origin: string | null = null;
        try { origin = publicOrigin(served); } catch { /* not an address phones pair with */ }
        if (origin) await this.configure({ enabled: true, publicOrigin: origin });
        else ended = { running: false, error: `Tailscale serves the phone page at ${served}, which is not an https address on ts.net.` };
      } else if (controller.signal.aborted) {
        ended = { running: false, cancelled: true, ...(result.consentUrl ? { consentUrl: result.consentUrl } : {}) };
      } else if (result.error) {
        ended = { running: false, error: result.error, ...(result.consentUrl ? { consentUrl: result.consentUrl } : {}) };
      }
    } catch (error) {
      ended = { running: false, error: error instanceof PhoneError ? error.message : "Tailscale could not be set up." };
    } finally {
      this.tailscaleSetup = undefined;
      const { setup: _previous, ...reading } = this.tailscale;
      this.tailscale = { ...reading, ...(ended ? { setup: ended } : {}) };
      this.publish();
    }
    return this.getStatus();
  }

  cancelTailscaleSetup(): { cancelled: boolean } {
    const setup = this.tailscaleSetup;
    setup?.abort();
    return { cancelled: !!setup };
  }

  getPendingRequests(): unknown { return this.options.bridge?.getPendingRequests?.() ?? { connectionId: null, requests: [] }; }
  publishWorkflows(body: unknown): unknown { return this.workflows.publish(body); }
  completeWorkflowStop(body: unknown): unknown { return this.workflows.complete(body); }
  rendererLost(): void { this.workflows.lost(); }

  private async rpc(deviceId: string, rpc: PhoneRpcRequest, guard: () => void): Promise<PhoneRpcResponse> {
    if (SIGN_IN_READS.has(rpc.method) || SIGN_IN_OPERATIONS.has(rpc.method)) return this.signInRpc(deviceId, rpc, guard);
    if (!OPERATION_METHODS.has(rpc.method) || !this.options.bridge?.respondDecision) return readRpc(this.model, rpc);
    try {
      operationParams(rpc);
      if (!this.options.service().connected) throw new PhoneError(503, "service_unavailable", "Synchord's service is disconnected. Reconnect it on the desktop.");
      const result = await this.ledger.execute(deviceId, rpc, (submitted) => operate(this.model, this.workflows, rpc, guard, submitted));
      if (!this.ledger.available) { this.model.setOperations(false); this.publish(); }
      if ((rpc.method === "session.update" || rpc.method === "session.delete") && "result" in result) {
        this.options.sessionsChanged?.({ sessionId: String((rpc.params as { sessionId?: unknown }).sessionId), deleted: rpc.method === "session.delete" });
      }
      return result;
    } catch (error) { if (error instanceof PhoneError) throw error; return rpcError(rpc.id, error); }
  }

  /** An Agent's account and its sign-in from the phone (`signIn.ts`); its presses through the ledger. */
  private async signInRpc(deviceId: string, rpc: PhoneRpcRequest, guard: () => void): Promise<PhoneRpcResponse> {
    const signIns = this.signIns;
    try {
      if (!signIns || !this.options.bridge?.respondDecision || !this.ledger.available) return rpcError(rpc.id, new PhoneRpcFailure(-32601, "Phone sign-in is unavailable on this desktop."));
      if (!this.options.service().connected) throw new PhoneError(503, "service_unavailable", "Synchord's service is disconnected. Reconnect it on the desktop.");
      if (SIGN_IN_READS.has(rpc.method)) return rpcResult(rpc.id, await signIns.read(rpc, deviceId));
      return await this.ledger.execute(deviceId, rpc, async (submitted) => rpcResult(rpc.id, await signIns.operate(rpc, deviceId, guard, submitted)));
    } catch (error) { if (error instanceof PhoneError) throw error; return rpcError(rpc.id, error); }
  }

  /** Quitting keeps the saved switch/devices, but immediately blocks requests. */
  stop(): Promise<void> {
    this.closing = true;
    this.fcmRevision += 1; this.fcmConfiguration?.cancel();
    this.tailscaleSetup?.abort();
    this.authorization.cancelCode();
    this.pairingKey = undefined;
    clearTimeout(this.pairingKeyTimer);
    this.options.bridge?.setRetainDecisions?.(false);
    this.workflows.lost(); this.push?.dispose(); this.nativePush?.dispose();
    this.stopTunnel(false);
    return this.serialize(async () => {
      const listener = this.listener;
      this.listener = undefined;
      if (listener) await listener.close();
      this.model.dispose();
      this.signIns?.dispose();
      this.publish();
    });
  }

  /** The tunnel runs while the gateway listens and a room is kept, for that room. */
  private syncRelay(): void {
    const room = this.relayRooms?.current;
    const same = (left: RelayRoom, right: RelayRoom) => left.url === right.url && left.room === right.room && left.hostSecret === right.hostSecret && left.claim === right.claim;
    if (this.tunnel && (!room || !this.listener || this.closing || !same(this.tunnel.room, room))) this.stopTunnel(false);
    if (!room || !this.listener || this.closing) return;
    // The same room with other keys: the running tunnel is told, its phones kept.
    if (this.tunnel) { this.tunnel.room = room; void this.tunnel.tunnel.refreshKeys(); return; }
    const tunnel = new RelayTunnel({
      url: room.url, room: room.room, hostSecret: room.hostSecret, ...(room.claim ? { claim: room.claim } : {}), crypto: webRelayCrypto(),
      keys: () => this.relayKeys(),
      keyed: () => { if (this.tunnel?.tunnel === tunnel) this.publish(); },
      port: () => (this.listener && !this.closing ? this.store.configuration.port : undefined),
      active: (active) => this.setRelayActive(active),
      status: (state, detail) => {
        if (this.tunnel?.tunnel !== tunnel) return;
        this.relayState = { state, ...(detail ? { detail } : {}) };
        this.publish();
      },
      refused: (reason) => {
        if (this.tunnel?.tunnel !== tunnel) return;
        this.relayRefused = { reason, atUnixMs: (this.options.now ?? Date.now)() };
        this.publish();
      },
      ...(this.options.relayConnect ? { connect: this.options.relayConnect } : {}),
      ...(this.options.relayKeysMs ? { keysMs: this.options.relayKeysMs } : {}),
    });
    this.tunnel = { room, tunnel };
    void tunnel.start();
  }

  /**
   * The keys phones join the relay's room with now: each
   * paired phone's own, this pairing code's while it lasts, and the room's
   * one key from before while it is still honoured.
   */
  private relayKeys(): RelayKey[] {
    const room = this.relayRooms?.current;
    if (!room) return [];
    const keys: RelayKey[] = room.legacy ? [{ kind: "legacy", secret: base64urlBytes(room.pairSecret) }] : [];
    if (this.pairingKey && this.pairingKey.expiresAtUnixMs > (this.options.now ?? Date.now)()) keys.push({ kind: "pairing", secret: this.pairingKey.secret });
    const paired = new Set(this.store.available ? this.store.devices.map((device) => device.id) : []);
    for (const [deviceId, key] of Object.entries(room.deviceKeys)) if (paired.has(deviceId)) keys.push({ kind: "device", deviceId, secret: base64urlBytes(key) });
    return keys;
  }

  /** The tunnel, if one runs, tells the relay the keys as they are now, and this resolves once the relay has them. */
  private async refreshRelayKeys(): Promise<void> {
    if (this.pairingKey && this.pairingKey.expiresAtUnixMs <= (this.options.now ?? Date.now)()) this.pairingKey = undefined;
    await this.tunnel?.tunnel.refreshKeys();
  }

  /**
   * A paired phone's own key to the relay's room, made when it
   * first asks and kept with the room. Only from a relay that knows keys: on
   * an older one the phone keeps the room's one key.
   */
  async relayDeviceKey(deviceId: string): Promise<{ key: string }> {
    // A phone waiting in the room asks as the tunnel connects: the relay's
    // answer to the keys first, or the phone would keep the key it came with
    // (a code's lasts five minutes).
    await this.tunnel?.tunnel.settled();
    const room = this.relayRooms?.current;
    if (!room || !this.relayRooms) throw new PhoneError(409, "relay_not_set_up", "This desktop has no relay.");
    if (!this.tunnel?.tunnel.keyed) throw new PhoneError(409, "relay_outdated", "The relay does not know phones' own keys. Deploy it again from this version of Synchord.");
    let key = room.deviceKeys[deviceId];
    if (!key) {
      key = randomBytes(32).toString("base64url");
      this.relayRooms.save({ ...room, deviceKeys: { ...room.deviceKeys, [deviceId]: key } });
      if (this.tunnel) this.tunnel.room = this.relayRooms.current ?? this.tunnel.room;
    }
    // The relay takes it before the phone connects with it.
    await this.refreshRelayKeys();
    return { key };
  }

  /** Stop the tunnel; `leave` also gives its room up on the relay. */
  private stopTunnel(leave: boolean): void {
    const current = this.tunnel;
    this.tunnel = undefined;
    if (current) { if (leave) current.tunnel.leave(); else current.tunnel.stop(); }
    this.setRelayActive(false);
    this.relayState = { state: "stopped" };
  }

  private relayStatus(): PhoneRelayStatus {
    const room = this.relayRooms?.current;
    const available = !!this.relayRooms?.available;
    const refused = this.relayRefused && (this.options.now ?? Date.now)() - this.relayRefused.atUnixMs < REFUSAL_SHOWN_MS ? this.relayRefused : undefined;
    return {
      available, url: room?.url ?? null, state: room ? this.relayState.state : "stopped",
      ...(room && this.relayState.detail ? { detail: this.relayState.detail } : {}),
      ...(room && refused ? { refused } : {}),
      ...(!available ? { reason: this.relayRooms?.damaged ? "The saved relay could not be read. Set the relay up again." : "Secure storage for the relay is unavailable on this desktop." } : {}),
    };
  }

  private features(): PhoneFeature[] { const base: PhoneFeature[] = this.store.available ? this.options.bridge ? ["pairing", "sessions", "runs", "quota", ...(this.options.bridge.respondDecision && this.ledger.available ? ["operations" as const, "workflows" as const, "manage" as const, "accounts" as const, ...(this.options.bridge.callForSide ? ["sides" as const] : [])] : [])] : ["pairing"] : []; return [...base, ...(this.options.encryption && this.store.available ? ["push" as const] : []), ...(this.store.available && this.nativePush?.status().configured ? ["native_push" as const] : [])]; }
  private publish(): void { this.options.status?.(this.getStatus()); }

  private serialize<T>(operation: () => Promise<T>): Promise<T> {
    const result = this.queue.then(operation).catch((cause: unknown) => {
      const error = cause instanceof PhoneError ? cause : storageUnavailable();
      this.error = error.message;
      this.publish();
      throw error;
    });
    this.queue = result.catch(() => undefined);
    return result;
  }

  private createListener(): PhoneServer {
    const listener = new PhoneServer({
      authorization: this.authorization, staticRoot: this.options.staticRoot,
      model: this.model, now: this.options.now,
      rpc: (deviceId, request, guard) => this.rpc(deviceId, request, guard),
      ...(this.push ? { pushSubscribe: (id: string, body: unknown) => this.push!.subscribe(id, body),
        pushUnsubscribe: (id: string) => this.push!.unsubscribe(id) } : {}),
      ...(this.nativePush ? { nativePushRegister: (id: string, body: unknown) => this.nativePush!.register(id, body),
        nativePushUnregister: (id: string) => this.nativePush!.unregister(id), nativePushEvent: (id: string, eventId: string) => this.nativePush!.event(id, eventId) } : {}),
      configuration: () => this.store.configuration,
      active: () => this.listener === listener && !this.closing,
      relayActive: () => this.relayRunning,
      relayKey: (deviceId) => this.relayDeviceKey(deviceId),
      bootstrap: (device) => this.bootstrap(device), changed: () => this.publish(),
      failed: (error) => {
        this.error = error.message;
        if (!this.store.available) {
          this.authorization.cancelCode();
          this.listener = undefined;
          this.push?.pause(true); this.nativePush?.pause(true); this.model.stop(); this.model.setOperations(false); this.options.bridge?.setRetainDecisions?.(false); this.signIns?.cancel();
          this.syncRelay();
          void listener.close();
        }
        this.publish();
      },
    });
    return listener;
  }

  private publicDevice(device: StoredPhoneDevice) { return { ...publicDevice(device), pushSubscribed: !!this.push?.hasSubscription(device.id) || !!this.nativePush?.hasRegistration(device.id) }; }

  private bootstrap(device: StoredPhoneDevice): PhoneBootstrap {
    return {
      protocolVersion: 1, serverId: this.store.serverId, bootId: this.bootId,
      device: this.publicDevice(device), features: this.features(), service: this.options.service(),
      push: this.push?.status() ?? { available: false, reason: "Web Push is not implemented yet." },
      nativePush: this.nativePush?.status() ?? { provider: "fcm", configured: false, available: false, reason: "Secure Android notification storage is unavailable." },
    };
  }
}
