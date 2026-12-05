import { useCallback, useEffect, useRef, useState } from "react";
import { Linking, View } from "react-native";
import * as Clipboard from "expo-clipboard";
import type { PhoneConnection } from "../../../../packages/phone-client/connection";
import { PhoneRpcError } from "../../../../packages/phone-client/gateway";
import type { AgentKind } from "../../../desktop/src/generated/AgentKind";
import type { PhoneAccount, PhoneSideName, PhoneSignIn } from "../../../desktop/src/phoneContract";
import { authMethodLabel, quotaWindowLabel, shorterWindowsFirst } from "../../../desktop/src/agentdText";
import { allowanceTone, fullestWindow, parseResetTime, quotaUsedPercent } from "../../../desktop/src/quotaReadings";
import { AgentAvatar, Icon } from "./icons";
import { Banner, Button, Card, Group, Input, Row, SectionLabel, Segmented, Sheet, Spinner, T, Tag } from "./kit";
import { AGENTS, useLocale, useStrings, useText, type Strings } from "./strings";
import { useTheme } from "./theme";
import { clockWords } from "./time";
import { Meter, Windows } from "./Usage";

/**
 * Each Agent's account, and signing it in again or into another account,
 * from the phone. The
 * sign-in is the desktop's own "Sign in / switch account", run on the
 * computer; this shows its link and its screen and sends the code a sign-in
 * page gives (`packages/phone-client/accounts.ts`).
 */
const ORDER: AgentKind[] = ["codex", "claude", "antigravity", "grok", "muse"];
/**
 * What each Agent's sign-in wants typed into its terminal, measured on the
 * phone's own terminal: the code its page
 * gives, a bare Enter before Muse Code polls, or nothing (Codex and Grok Build
 * show a code for the page and wait).
 */
const ANSWER: Record<AgentKind, "code" | "enter" | "none"> = { codex: "none", claude: "code", antigravity: "code", grok: "none", muse: "enter" };
type Reading = { account?: PhoneAccount; error?: string; loading: boolean };
/** Each reading starts that Agent's CLI on the computer: Settings opened
 * again within this uses the last one ("重新读取" and a finished sign-in ask again). */
const FRESH_MS = 5 * 60_000;
/** By side and Agent: with WSL's and Windows' services at once, each side has its own accounts. */
const kept = new WeakMap<PhoneConnection, Map<string, { at: number; account: PhoneAccount }>>();
const keyOf = (agent: AgentKind, side?: PhoneSideName) => side ? `${side}:${agent}` : agent;
const SIDE_NAMES: Record<PhoneSideName, string> = { wsl: "WSL", windows: "Windows" };
function keptFor(client: PhoneConnection) {
  let readings = kept.get(client);
  if (!readings) kept.set(client, readings = new Map());
  return readings;
}
const messageOf = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause));

export function AccountsSection({ client, connected }: { client: PhoneConnection; connected: boolean }) {
  const strings = useStrings(), copy = strings.accounts, text = useText(), locale = useLocale(), { colors } = useTheme();
  const snapshot = client.snapshot();
  const supported = snapshot.features?.includes("accounts") ?? false;
  // WSL's and Windows' services at once: one side's accounts at a time, as the desktop's Usage and accounts shows them.
  const sides = snapshot.features?.includes("sides") && (snapshot.state?.service.sides?.length ?? 0) > 1 ? snapshot.state!.service.sides! : undefined;
  const [chosen, setChosen] = useState<PhoneSideName>();
  const side = sides ? (sides.some((entry) => entry.side === chosen) ? chosen : sides[0].side) : undefined;
  const [agents, setAgents] = useState<AgentKind[]>([]);
  const [readings, setReadings] = useState<Partial<Record<string, Reading>>>(() =>
    Object.fromEntries([...keptFor(client)].map(([key, value]) => [key, { account: value.account, loading: false }])));
  const [open, setOpen] = useState<AgentKind>();
  const read = useCallback(async (agent: AgentKind, again = true, on?: PhoneSideName) => {
    const key = keyOf(agent, on);
    const known = keptFor(client).get(key);
    if (!again && known && Date.now() - known.at < FRESH_MS) return;
    setReadings((current) => ({ ...current, [key]: { ...current[key], loading: true, error: undefined } }));
    try {
      const account = await (on ? client.accounts.account(agent, on) : client.accounts.account(agent));
      keptFor(client).set(key, { at: Date.now(), account });
      setReadings((current) => ({ ...current, [key]: { account, loading: false } }));
    } catch (cause) {
      setReadings((current) => ({ ...current, [key]: { ...current[key], loading: false, error: messageOf(cause) } }));
    }
  }, [client]);
  // One at a time, as the desktop's Usage page asks: each starts its Agent's CLI there.
  useEffect(() => {
    if (!connected || !supported) return;
    let stopped = false;
    setAgents([]);
    void (side ? client.accounts.agents(side) : client.conversations.loadAgents()).then(async (list) => {
      const present = ORDER.filter((agent) => list.some((entry) => entry.id === agent && entry.available));
      if (stopped) return;
      setAgents(present);
      for (const agent of present) { if (stopped) return; await read(agent, false, side); }
    }, () => undefined);
    return () => { stopped = true; };
  }, [connected, supported, client, read, side]);
  if (!supported) {
    return (<><SectionLabel>{copy.title}</SectionLabel><Group><Row first icon="info" title={copy.desktopTooOld} /></Group></>);
  }
  return (
    <>
      <SectionLabel>{copy.title}</SectionLabel>
      {sides && side && <View style={{ flexDirection: "row", paddingHorizontal: 4, paddingBottom: 8 }}>
        <Segmented label={copy.side} value={side} onChange={(value) => { setOpen(undefined); setChosen(value); }}
          options={sides.map((entry) => ({ value: entry.side, label: SIDE_NAMES[entry.side] }))} />
      </View>}
      <Group>
        {agents.length === 0 && <Row first icon="clock" title={copy.reading} />}
        {/* One line an Agent, its own mark, and on the right the window nearest its limit or why there is none to read
            (the person chose this of three); all of them in its sheet. */}
        {agents.map((agent, index) => {
          const reading = readings[keyOf(agent, side)], account = reading?.account, name = AGENTS[agent] ?? agent;
          const fullest = account?.quotas ? fullestWindow(account.quotas) : undefined;
          const label = fullest && quotaWindowLabel(locale, fullest.quota.label);
          const tag = account?.auth === "signed_out" ? { label: text.account.signedOut, tone: "warn" as const }
            : account?.auth === "unknown" && !fullest ? { label: text.account.unknown, tone: "muted" as const } : undefined;
          const subtitle = summary(reading, copy, text.account, !!fullest);
          return <Row key={agent} first={index === 0} lead={<AgentAvatar agent={agent} size={30} />} title={name} subtitle={subtitle} subtitleLines={1}
            accessibilityLabel={[name, subtitle, fullest && `${label} ${text.account.used.replace("{percent}", String(fullest.usedPercent))}`, tag?.label].filter(Boolean).join(", ")}
            onPress={() => setOpen(agent)} right={<>
              {fullest ? <Fullest label={label!} used={fullest.usedPercent} /> : tag ? <Tag label={tag.label} tone={tag.tone} /> : null}
              <Icon name="chevronRight" size={18} color={colors.muted} />
            </>} />;
        })}
      </Group>
      {open && <AccountSheet client={client} agent={open} side={side} reading={readings[keyOf(open, side)]} onRead={() => void read(open, true, side)} onClose={() => setOpen(undefined)} />}
    </>
  );
}

type DesktopAccount = ReturnType<typeof useText>["account"];

/** Who and on what plan; how it is signed in where the tag on the right does not say it. */
function summary(reading: Reading | undefined, copy: Strings["accounts"], desktop: DesktopAccount, measured: boolean): string {
  const account = reading?.account;
  if (!account) return reading?.error ? copy.failed : copy.reading;
  const who = account.account?.email ?? account.account?.displayName;
  const words = [who, account.subscription].filter(Boolean).join(" · ");
  if (account.auth === "signed_in") return words || copy.signedIn;
  // Signed out, or unknown with no window to show: the tag says so.
  if (account.auth === "signed_out" || !measured) return words;
  return words ? `${words} · ${desktop.unknown}` : desktop.unknown;
}

/** The window nearest its limit: its name, its share used, a short bar in the desktop's tones (amber from 80%, red used up). */
function Fullest({ label, used }: { label: string; used: number }) {
  const level = allowanceTone(used);
  return (
    <View style={{ width: 92, gap: 3, alignItems: "flex-end" }}>
      <T variant="caption" tone="muted" lines={1}>{label}</T>
      <T variant="smallStrong" tone={level === "danger" ? "danger" : level === "warning" ? "warning" : "text2"}>{`${used}%`}</T>
      <View style={{ alignSelf: "stretch" }}><Meter used={used} allowance height={3} /></View>
    </View>
  );
}

/**
 * Every window of the account, as the desktop's Usage card: shorter first,
 * each with its share and when it resets; those the Agent gave nothing for
 * named in one quiet line, and why there are none where the service said.
 */
function Allowance({ agent, account }: { agent: AgentKind; account: PhoneAccount }) {
  const text = useText(), locale = useLocale(), { colors, radius } = useTheme();
  const ordered = shorterWindowsFirst(account.quotas ?? []).slice(0, 24);
  const silent = ordered.filter((quota) => quotaUsedPercent(quota) === undefined && parseResetTime(quota.resetsAt) === undefined);
  const shown = ordered.filter((quota) => !silent.includes(quota));
  const reason = account.quotasUnavailableReason;
  // Signed out, the sign-in below is the answer (as the desktop's card leaves it).
  if (ordered.length === 0 && account.auth === "signed_out" && reason === "unavailable_for_auth") return null;
  const planless = reason === "unavailable_for_auth" && !!account.authMethod && account.authMethod !== "Claude account";
  const why = ordered.length > 0 ? undefined
    : planless ? text.sessionQuota.noPlanFor(authMethodLabel(locale, account.authMethod!))
      : reason ? text.sessionQuota.unavailableReason[reason]
        : agent === "muse" && account.auth === "signed_in" ? text.museBilling.afterReply : text.contextPanel.noAllowance;
  const note = [
    silent.length > 0 && text.account.silentWindows.replace("{windows}", silent.map((quota) => quotaWindowLabel(locale, quota.label)).join(locale === "en" ? ", " : "、")),
    account.quotasObservedAtMs !== undefined && text.account.reportedAt.replace("{time}", clockWords(locale, account.quotasObservedAtMs)),
  ].filter(Boolean).join(" · ");
  return (
    <View style={{ gap: 14, padding: 14, borderRadius: radius.lg, backgroundColor: colors.card, borderWidth: 1, borderColor: colors.line }}>
      <T variant="bodyStrong">{text.contextPanel.usageOnly}</T>
      {shown.length > 0 && <Windows windows={shown} limit={24} />}
      {!!why && <T variant="small" tone="muted">{why}</T>}
      {!!note && <T variant="caption" tone="muted">{note}</T>}
    </View>
  );
}

function startError(cause: unknown, copy: Strings["accounts"]): string {
  if (cause instanceof PhoneRpcError) {
    if (cause.code === -32015) return copy.errors.live;
    if (cause.code === -32016) return copy.errors.open;
    if (cause.code === -32017) return copy.errors.updating;
    if (cause.code === -32601) return copy.errors.old;
  }
  return messageOf(cause);
}

function AccountSheet({ client, agent, side, reading, onRead, onClose }: {
  /** The side whose account it is, where the desktop runs both. */
  client: PhoneConnection; agent: AgentKind; side?: PhoneSideName; reading?: Reading; onRead(): void; onClose(): void;
}) {
  const strings = useStrings(), copy = strings.accounts, { colors, radius, font } = useTheme();
  const name = AGENTS[agent] ?? agent;
  const account = reading?.account;
  const [flowId, setFlowId] = useState<string>();
  const [flow, setFlow] = useState<PhoneSignIn>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [code, setCode] = useState("");
  const [sent, setSent] = useState(false);
  const [copied, setCopied] = useState<string>();
  /** The desktop no longer has this sign-in (it ended a while ago, or the desktop restarted). */
  const [gone, setGone] = useState(false);
  const state = gone ? undefined : flow?.state;
  const ended = gone || (state !== undefined && state !== "running");
  const running = !!flowId && !ended;
  const latest = useRef({ flowId, running });
  latest.current = { flowId, running };
  // The sign-in as the desktop has it now: once it ends, the account is read again.
  const settle = (value: PhoneSignIn) => { setFlow(value); if (value.state !== "running") onRead(); return value.state === "running"; };
  const lost = (cause: unknown) => {
    if (!(cause instanceof PhoneRpcError) || cause.code !== -32004) return false;
    setGone(true); onRead(); return true;
  };

  // The sign-in's screen, read again each second while it runs. A read that
  // fails is asked again: the phone away in the browser drops its connection,
  // and the sheet stood at 正在登录… after a sign-in had finished (no sign that it had worked).
  useEffect(() => {
    if (!flowId) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = async () => {
      try {
        const value = await client.accounts.read(flowId);
        if (stopped || !settle(value)) return;
      } catch (cause) { if (stopped || lost(cause)) return; }
      if (!stopped) timer = setTimeout(tick, 1000);
    };
    timer = setTimeout(tick, 300);
    return () => { stopped = true; clearTimeout(timer); };
  }, [client, flowId]); // eslint-disable-line react-hooks/exhaustive-deps

  const start = (closeLive: boolean) => {
    setBusy(true); setError(undefined); setFlow(undefined); setFlowId(undefined); setGone(false); setSent(false); setCode("");
    // The side only where the desktop runs both: one service is asked as before.
    (side ? client.accounts.start(agent, closeLive, side) : client.accounts.start(agent, closeLive)).then(setFlowId, (cause: unknown) => setError(startError(cause, copy))).finally(() => setBusy(false));
  };
  const answer = ANSWER[agent] ?? "code";
  const send = (text: string) => {
    if (!flowId) return;
    setBusy(true); setError(undefined);
    client.accounts.type(flowId, text).then(() => { setSent(true); setCode(""); }, (cause: unknown) => {
      // Over already: what the desktop has of it says how it ended.
      if (cause instanceof PhoneRpcError && cause.code === -32004) void client.accounts.read(flowId).then(settle, lost);
      else setError(messageOf(cause));
    }).finally(() => setBusy(false));
  };
  const submit = () => { if (code.trim()) send(code); };
  // Closing the sheet withdraws a sign-in still running, as closing its terminal on the desktop does.
  const close = () => {
    const { flowId: id, running: open } = latest.current;
    if (id && open) void client.accounts.cancel(id).catch(() => undefined);
    onClose();
  };
  const live = account?.live ?? 0;
  const lines = flow?.text.split("\n").slice(-24).join("\n");
  const who = account?.account?.email ?? account?.account?.displayName;
  return (
    <Sheet visible full title={copy.sheetTitle(name)} subtitle={side ? SIDE_NAMES[side] : undefined} onClose={close} closeLabel={strings.common.close}>
      <Card>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
          <AgentAvatar agent={agent} size={40} />
          <View style={{ flex: 1, gap: 2 }}>
            <T variant="bodyStrong">{account?.account?.email ?? account?.account?.displayName
              ?? (account?.auth === "signed_out" ? copy.signedOut : account ? copy.none : reading?.error ? copy.failed : copy.reading)}</T>
            {!!account?.subscription && <T variant="small" tone="text2">{account.subscription}</T>}
            {!!account?.detail && <T variant="caption" tone="muted">{account.detail}</T>}
          </View>
          {reading?.loading ? <Spinner label={copy.reading} /> : <Button small label={copy.readAgain} onPress={onRead} disabled={running} />}
        </View>
      </Card>
      {account?.quotas && !flowId && <Allowance agent={agent} account={account} />}
      {!ended && <T variant="small" tone="text2">{copy.guide[agent]}</T>}
      {!flowId && (
        <>
          {agent === "antigravity" && <T variant="small" tone="text2">{copy.antigravityNote}</T>}
          {live > 0 && <Banner tone="warn" icon="alert" title={copy.live(name, live)} />}
          <Button variant="primary" label={live > 0 ? copy.closeAndSignIn : copy.signIn} busy={busy} disabled={busy || account?.signIn === false}
            onPress={() => start(live > 0)} />
        </>
      )}
      {state === "succeeded" && (
        <>
          <Card>
            <View accessibilityRole="alert" style={{ alignItems: "center", gap: 6, paddingVertical: 10 }}>
              <Icon name="circleCheck" size={44} color={colors.success} />
              <T variant="title" tone="success">{copy.succeeded}</T>
              <T tone="text2" style={{ textAlign: "center" }}>{reading?.loading ? copy.readingNow : who ? copy.nowSignedIn(who) : copy.seeAbove}</T>
            </View>
          </Card>
          <View style={{ flexDirection: "row", gap: 8 }}>
            <Button grow variant="primary" label={copy.done} onPress={close} />
            <Button label={copy.again} onPress={() => start(live > 0)} busy={busy} disabled={busy} />
          </View>
        </>
      )}
      {gone && (
        <>
          <Banner icon="info" title={copy.gone} body={copy.goneBody} />
          <Button label={copy.again} onPress={() => start(live > 0)} busy={busy} disabled={busy} />
        </>
      )}
      {!!flowId && !gone && state !== "succeeded" && (
        <>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            {state === undefined || state === "running" ? <Spinner label={copy.running} /> : <Icon name="circleX" size={18} color={colors.muted} />}
            <T variant="bodyStrong">{state === "cancelled" ? copy.cancelled : state === "failed" ? copy.ended(flow?.exitCode) : copy.running}</T>
          </View>
          {!ended && (flow?.links ?? []).map((link, index) => (
            <View key={link} style={{ flexDirection: "row", gap: 8 }}>
              <Button grow variant={index === 0 ? "primary" : "secondary"} icon="external" label={index === 0 ? copy.openLink : copy.openOther(index + 1)}
                onPress={() => void Linking.openURL(link).catch((cause: unknown) => setError(messageOf(cause)))} />
              <Button icon="copy" label={copied === link ? copy.copied : strings.common.copy}
                onPress={() => void Clipboard.setStringAsync(link).then(() => setCopied(link), () => undefined)} />
            </View>
          ))}
          {state === "running" && (
            <View style={{ gap: 8 }}>
              {answer === "code" && <Input value={code} onChangeText={(value) => { setCode(value); setSent(false); }} placeholder={copy.codePlaceholder}
                accessibilityLabel={copy.code} autoCapitalize="none" autoCorrect={false} onSubmitEditing={submit} returnKeyType="send" />}
              <View style={{ flexDirection: "row", gap: 8 }}>
                {answer === "code" && <Button grow variant="primary" label={copy.submit} busy={busy} disabled={busy || !code.trim()} onPress={submit} />}
                {answer === "enter" && <Button grow variant="primary" label={copy.continue} busy={busy} disabled={busy} onPress={() => send("")} />}
                <Button grow={answer === "none"} label={copy.cancel} onPress={() => { void client.accounts.cancel(flowId).then(() => setFlow((current) => current && { ...current, state: "cancelled" }), (cause: unknown) => setError(messageOf(cause))); }} />
              </View>
              {sent && <T variant="small" tone="muted">{answer === "enter" ? copy.entered : copy.sent}</T>}
            </View>
          )}
          {state !== undefined && state !== "running" && <Button label={copy.again} onPress={() => start(live > 0)} busy={busy} disabled={busy} />}
          <T variant="caption" tone="muted">{copy.screen}</T>
          <View style={{ padding: 12, borderRadius: radius.md, backgroundColor: colors.raised }}>
            <T variant="small" selectable style={{ fontFamily: font.mono }}>{lines || copy.waiting}</T>
          </View>
        </>
      )}
      {!!error && <Banner tone="warn" icon="alert" title={error} />}
    </Sheet>
  );
}
