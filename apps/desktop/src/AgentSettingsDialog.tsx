import { Icon } from "./Icon";
import { useFollowUp, type FollowUp } from "./followUp";
import { DesktopMigrationPanel } from "./DesktopMigrationPanel";
import { BUNDLED_AGENTD_PATH } from "./serviceSelection";
import { agentBrowserSetting, callAgentd, setAgentBrowserVisible, setWindowBehavior, setWindowsToolEnabled, windowBehavior, windowsToolSetting } from "./rpc";
import { Fragment, useEffect, useId, useMemo, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";

import type { AgentBrowserSetting, WindowBehaviorSetting, WindowsToolSetting } from "./desktopHostContract";
import type { AgentCommands } from "./generated/AgentCommands";
import type { AgentCommandsParams } from "./generated/AgentCommandsParams";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";
import type { AgentKind } from "./generated/AgentKind";
import type { DurableProject } from "./generated/DurableProject";
import type { SessionCommand } from "./generated/SessionCommand";
import type { UserSettings } from "./generated/UserSettings";
import { normalizeBuiltinOrder, reorderBuiltinAgents } from "./agentPresentation";
import { AgentAvatar } from "./AgentIdentity";
import { AgentLookEditor } from "./AgentLookEditor";
import {
  DEFAULT_APPEARANCE,
  DEFAULT_FONTS,
  TRANSCRIPT_VIEWS,
  type TranscriptView,
  type AgentAccent,
  type AgentAvatarStyle,
  type AgentPresentationPreference,
  type AppearancePreferences,
  type DesktopSettings,
  type SoundPreference,
  type ThemePreference,
  effectiveTheme,
} from "./desktopSettings";
import { LOCALES, localeName, type Locale } from "./i18n";
import { useLocale, useUiText } from "./locale";
import { serviceMessage } from "./serviceText";
import { avatarFor, readAgentAvatars, removeAgentAvatar, saveAgentAvatar } from "./agentAvatars";
import { ImageCropDialog } from "./ImageCropDialog";
import { InterfaceFontField } from "./InterfaceFontField";
import { PhoneAccessPanel } from "./PhoneAccessPanel";
import { readLocalRasterFile, type LocalImage } from "./localMedia";
import { UserAvatar } from "./UserAvatar";
import { PROFILE_NAME_MAX, displayName, readUserProfile, writeUserProfile, type UserProfile } from "./userProfile";
import { clipHeight } from "./companionClips";
import { readCompanionBehavior, writeCompanionBehavior, type CompanionBehavior } from "./companionBehavior";
import { BACKGROUND_VISIBILITY, backgroundAspect, backgroundCropOutput, clearLocalBackground, readBackgroundSource, readBackgroundVisibility, readLocalBackground, writeBackgroundVisibility, writeLocalBackground } from "./localBackground";
import {
  availableSkins,
  BUILTIN_SKINS,
  DEFAULT_SKIN,
  exportSkinPackage,
  importSkinPackage,
  MAX_CUSTOM,
  readCustomSkinPackages,
  removeCustomSkinPackage,
  removeCustomSkinPackages,
  skinById,
  type SkinPackage,
} from "./skinPackages";
import { rememberedAgentCommands } from "./agentCommandMemory";
import { agentPageRows, type AgentPageOpen } from "./agentPageRows";
import { AgentPage, AgentPageRowView, type AgentStatusPage, type OpenConversation, type ProjectChoice } from "./AgentSettingsPages";
import { ThemeMaker } from "./ThemeMaker";
import { ThemePicker } from "./ThemePicker";
import { DEFAULT_SHORTCUTS, SHORTCUT_COMMANDS, displayChord, shortcutChordFromEvent, shortcutConflict, type ShortcutBindings, type ShortcutCommandId } from "./shortcuts";
import { useModalBehavior } from "./modalBehavior";
import { canInstallEmbedded, distroOptionLabel, hostStatusIsError, hostStatusSummary, type WslHostStatus } from "./wslHost";
import { EnvironmentSwitchConfirm, type EnvironmentControls } from "./EnvironmentSwitchConfirm";
import { InfoTip } from "./InfoTip";
import { WebBrowserSettingsCard } from "./WebBrowserSettingsCard";
import { CompanionPicker } from "./CompanionPicker";
import { projectDisplayName, workspaceDisplayName } from "./workspacePaths";

// `companion` is its own section rather than an eighth card inside Appearance:
// it configures a separate always-on-top window, not how the workbench looks,
// and it was the single largest card in the longest section.
/**
 * The nav, in order. The first entry is where the dialog opens, so this list is
 * the single place that decides both -- reported from use, after an earlier change put
 * General in front of Appearance and left the landing section behind.
 *
 * The profile is General's first card, not a section of its own: it stood first in the nav while Settings opened on the second
 * entry, and the avatar menu reaches the same card from its heading.
 *
 * What is changed often comes first, what is set once when installing last: Environment (`connection`, where the Agents run) and Phone.
 */
export const SETTINGS_SECTIONS = ["general", "appearance", "agents", "companion", "shortcuts", "connection", "phone"] as const;

export type SettingsSection = typeof SETTINGS_SECTIONS[number];

/** Settings → Agent: All Agents, or one Agent's page. */
export type AgentSettingsPage = "all" | AgentKind;

/**
 * The projects an Agent page offers, the open conversation's first where it
 * works outside any project; and the one chosen to begin with: the open
 * conversation's, else the one used last.
 */
export function agentPageProjects(projects: readonly DurableProject[], conversation?: OpenConversation): { choices: ProjectChoice[]; initial?: string } {
  const listed = [...projects].sort((left, right) => right.lastOpenedAtUnixMs - left.lastOpenedAtUnixMs)
    .map((project) => ({ id: project.workspaceRoot, path: project.workspacePath, name: projectDisplayName(project) }));
  const loose = conversation && !listed.some((choice) => choice.id === conversation.workspaceRoot)
    ? [{ id: conversation.workspaceRoot, path: conversation.workspacePath, name: workspaceDisplayName(conversation.workspacePath) }] : [];
  const choices = [...loose, ...listed];
  return { choices, initial: conversation?.workspaceRoot ?? choices[0]?.id };
}

export function AgentSettingsDialog({ agents, settings, desktop, initialSection, initialAgentPage = "all", initialCard, connection = "disconnected", environment, rescanning = false, rescanNotice, liveSessions, wslHost, wslHostLoading = false, systemName, conversation, projects = [], health = [], onClose, onUpdateSettings, onDesktopChange, onConnect, onDisconnect, onRescan, onRefreshWslHost, onInstallEmbedded, onResetLayout, onAssetsChange, onProfileChange, onOpenAgentSetting, onOpenStatusPage }: {
  agents: AgentDescriptor[];
  settings: UserSettings;
  desktop?: DesktopSettings;
  initialSection?: SettingsSection;
  /** Under Agent, the page it opens on. */
  initialAgentPage?: AgentSettingsPage;
  /** A card of the section to bring into view: the browser's ("web-browser"). */
  initialCard?: string;
  connection?: "disconnected" | "connecting" | "connected";
  /** Where a Windows desktop runs the Agents, and the switch; with both running, each side's state. */
  environment?: EnvironmentControls;
  onClose: () => void;
  onUpdateSettings: (settings: UserSettings) => Promise<void>;
  onDesktopChange?: (settings: DesktopSettings) => void;
  onConnect?: () => void;
  onDisconnect?: () => void;
  onRescan?: () => void;
  /** What the corner's drawer said before it went: a rescan under way, what it found, the Agents running now. */
  rescanning?: boolean;
  rescanNotice?: string;
  liveSessions?: string;
  onResetLayout?: () => void;
  onAssetsChange?: () => void;
  /** The computer account's name, the profile's until one is set. */
  systemName?: string | null;
  onProfileChange?: (profile: UserProfile) => void;
  wslHost?: WslHostStatus;
  wslHostLoading?: boolean;
  onRefreshWslHost?: (distro?: string, agentdPath?: string) => void;
  onInstallEmbedded?: () => void;
  /** The conversation open in the window: the Agent pages begin with its project, and its commands are its Agent's now. */
  conversation?: OpenConversation;
  /** The projects an Agent page's per-project rows can be read for. */
  projects?: readonly DurableProject[];
  /** Each Agent's account, as last read; an Agent not read yet is absent. */
  health?: readonly AgentHealth[];
  /** An Agent page's row opened: what its command opens in a conversation, for that Agent and the project chosen, with none open. */
  onOpenAgentSetting?: (agent: AgentKind, open: AgentPageOpen, workspacePath?: string) => void;
  /** The corner menu's Usage and accounts, or Agent updates. */
  onOpenStatusPage?: (page: AgentStatusPage) => void;
}) {
  const uiText = useUiText();
  const locale = useLocale();
  const copy = uiText.customization;
  const onWindows = environment?.current === "windows";
  const [followUp, setFollowUp] = useFollowUp();
  const connectionCopy = uiText.connection;
  // Offline the Desktop sections are unavailable, so Agents is the only one
  // with anything to show; otherwise the dialog opens on whatever the nav lists
  // first, rather than on a name that has to be kept in step by hand.
  const [section, setSection] = useState<SettingsSection>(initialSection ?? (desktop ? SETTINGS_SECTIONS[0] : "agents"));
  const [agentPage, setAgentPage] = useState<AgentSettingsPage>(initialAgentPage);
  const showAgents = (page: AgentSettingsPage) => { setSection("agents"); setAgentPage(page); };
  const pagesCopy = uiText.agentPages;
  // Every Agent page reads the same project, chosen once (the person may move between pages).
  const projectChoices = useMemo(() => agentPageProjects(projects, conversation), [projects, conversation]);
  const [pageProject, setPageProject] = useState(projectChoices.initial);
  // What each Agent's conversations listed when one was last open, read as the dialog opens.
  const [remembered] = useState(() => rememberedAgentCommands());
  const windowsToolTitle = useId();
  const [assetError, setAssetError] = useState<string>();
  const [skins, setSkins] = useState(() => availableSkins());
  const [makingSkin, setMakingSkin] = useState(false);
  const previewTheme = effectiveTheme(
    desktop?.theme ?? "system",
    typeof window !== "undefined" && Boolean(window.matchMedia?.("(prefers-color-scheme: dark)").matches),
  );
  const [background, setBackground] = useState(() => readLocalBackground());
  const [backgroundVisibility, setBackgroundVisibility] = useState(() => readBackgroundVisibility());
  const [windowsTool, setWindowsTool] = useState<WindowsToolSetting>();
  const [windowSetting, setWindowSetting] = useState<WindowBehaviorSetting>();
  const [agentBrowser, setAgentBrowser] = useState<AgentBrowserSetting>();
  useEffect(() => {
    let current = true;
    void windowsToolSetting().then((setting) => { if (current) setWindowsTool(setting); });
    void windowBehavior().then((setting) => { if (current) setWindowSetting(setting); });
    void agentBrowserSetting().then((setting) => { if (current) setAgentBrowser(setting); });
    return () => { current = false; };
  }, []);
  const [avatars, setAvatars] = useState(() => readAgentAvatars());
  const [avatarCrop, setAvatarCrop] = useState<{ agent: AgentKind; image: LocalImage }>();
  const [profile, setProfile] = useState(() => readUserProfile());
  // The name as typed: what is kept is trimmed, which would eat a space
  // between words as it is typed.
  const [nameDraft, setNameDraft] = useState(profile.name);
  const [profileCrop, setProfileCrop] = useState<LocalImage>();
  const [profileError, setProfileError] = useState<string>();
  function saveProfile(next: UserProfile) {
    if (!writeUserProfile(next)) { setProfileError(uiText.profile.rejected); return; }
    const saved = readUserProfile();
    setProfile(saved);
    setProfileError(undefined);
    onProfileChange?.(saved);
  }
  async function chooseProfileFile(file: File | undefined) {
    if (!file) return;
    const image = await readLocalRasterFile(file, { maxBytes: 8 * 1024 * 1024, maxWidth: 8192, maxHeight: 8192 }).catch(() => undefined);
    setProfileError(image ? undefined : uiText.profile.rejected);
    if (image) setProfileCrop(image);
  }
  const [backgroundCrop, setBackgroundCrop] = useState<{ image: LocalImage; aspect: number }>();
  // The companion window reads the same switches (companionBehavior.ts).
  const [behavior, setBehavior] = useState<CompanionBehavior>(() => readCompanionBehavior());
  const changeBehavior = (change: Partial<CompanionBehavior>) => {
    const next = { ...behavior, ...change };
    writeCompanionBehavior(next);
    setBehavior(next);
  };

  const [dragging, setDragging] = useState<string>();
  // One Agent's look is edited at a time, under its row.
  const [editing, setEditing] = useState<AgentKind>();
  // Where the Agents run: the side chosen and not yet confirmed.
  const [askingSide, setAskingSide] = useState<"windows" | "wsl">();
  const [shortcutError, setShortcutError] = useState<string>();
  const dialogRef = useModalBehavior(true, onClose);
  const builtinOrder = normalizeBuiltinOrder(settings.builtinAgentOrder);
  const builtins = builtinOrder.map((id) => agents.find((agent) => agent.id === id)).filter(Boolean) as AgentDescriptor[];
  // The Agent page shown; one the service no longer lists falls back to All Agents.
  const shownAgent = agentPage === "all" ? undefined : builtins.find((agent) => agent.id === agentPage);
  // Its commands as its service lists them with none of its conversations open
  // (`agent.commands`), read each time its
  // page is shown, for the project chosen: Claude Code names its own per
  // folder, and the folder takes the call to its side. Until they come, or
  // where the service cannot say, the open conversation's when it is this
  // Agent's, else the last ones seen.
  const listFolder = projectChoices.choices.find((each) => each.id === pageProject)?.path;
  const listFor = shownAgent?.available && connection === "connected" ? `${shownAgent.id}\n${listFolder ?? ""}` : undefined;
  const [listed, setListed] = useState<{ key: string; commands?: SessionCommand[] }>();
  useEffect(() => {
    if (!listFor || !shownAgent) return;
    let current = true;
    const params: AgentCommandsParams = { agent: shownAgent.id, ...(listFolder ? { workspacePath: listFolder } : {}) };
    callAgentd<AgentCommands>("agent.commands", params).then(
      (answer) => { if (current) setListed({ key: listFor, commands: Array.isArray(answer?.commands) ? answer.commands : undefined }); },
      // A service from before the method: the commands seen in a conversation stay.
      () => { if (current) setListed({ key: listFor }); },
    );
    return () => { current = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the key names the Agent and the folder
  }, [listFor]);
  const answered = listFor !== undefined && listed?.key === listFor;
  const shownCommands = shownAgent && ((answered ? listed?.commands : undefined)
    ?? (conversation?.agent === shownAgent.id && conversation.commands?.length ? conversation.commands : remembered[shownAgent.id]));



  async function move(id: AgentKind, direction: -1 | 1) {
    const order = [...builtinOrder];
    const index = order.indexOf(id);
    const target = index + direction;
    if (index < 0 || target < 0 || target >= order.length) return;
    [order[index], order[target]] = [order[target], order[index]];
    await onUpdateSettings({ ...settings, builtinAgentOrder: order });
  }

  async function moveBuiltinTo(sourceId: string, targetIndex: number) {
    const next = reorderBuiltinAgents(builtinOrder, sourceId as AgentKind, targetIndex);
    if (next.join(",") === builtinOrder.join(",")) return;
    await onUpdateSettings({ ...settings, builtinAgentOrder: next });
  }


  function updateDesktop(patch: Partial<DesktopSettings>) {
    if (desktop) onDesktopChange?.({ ...desktop, ...patch, schemaVersion: 11 });
  }

  function refreshAssets() {
    setSkins(availableSkins());
    setBackground(readLocalBackground());
    setAvatars(readAgentAvatars());
    onAssetsChange?.();
  }

  async function chooseSkinFile(file: File | undefined) {
    if (!file) return;
    const imported = importSkinPackage(await file.text());
    setAssetError(imported ? undefined : copy.skinRejected);
    if (imported) {
      updateDesktop({ activeSkinId: imported.id });
      refreshAssets();
    }
  }

  /** Keeps a theme made from a colour and puts it on; says why when it cannot. */
  function keepMadeSkin(skin: SkinPackage): string | undefined {
    const own = readCustomSkinPackages();
    if (own.length >= MAX_CUSTOM && !own.some((item) => item.id === skin.id)) return copy.skinShelfFull(MAX_CUSTOM);
    const kept = importSkinPackage(exportSkinPackage(skin));
    if (!kept) return copy.skinRejected;
    setAssetError(undefined);
    setMakingSkin(false);
    updateDesktop({ activeSkinId: kept.id });
    refreshAssets();
    return undefined;
  }

  function removeSkin(id: string) {
    if (!desktop || !removeCustomSkinPackage(id)) return;
    if (desktop.activeSkinId === id) updateDesktop({ activeSkinId: DEFAULT_SKIN.id });
    refreshAssets();
  }

  function exportActiveSkin() {
    if (!desktop) return;
    const blob = new Blob([exportSkinPackage(skinById(desktop.activeSkinId))], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `${desktop.activeSkinId}.synchord-skin.json`;
    link.click();
    URL.revokeObjectURL(url);
  }

  async function chooseBackgroundFile(file: File | undefined) {
    if (!file) return;
    // The workbench paints the background with `cover`, so whichever region the
    // user keeps here is the one a wide window can actually show.
    const image = await readBackgroundSource(file).catch(() => undefined);
    setAssetError(image ? undefined : copy.backgroundRejected);
    if (image) setBackgroundCrop({ image, aspect: backgroundAspect(globalThis.innerWidth, globalThis.innerHeight) });
  }

  async function chooseAvatarFile(agent: AgentKind, file: File | undefined) {
    if (!file) return;
    const image = await readLocalRasterFile(file, { maxBytes: 8 * 1024 * 1024, maxWidth: 8192, maxHeight: 8192 }).catch(() => undefined);
    setAssetError(image ? undefined : copy.avatarRejected);
    if (image) setAvatarCrop({ agent, image });
  }

  function updateAppearance(patch: Partial<AppearancePreferences>) {
    if (desktop) updateDesktop({ appearance: { ...desktop.appearance, ...patch } });
  }

  function updatePresentation(agent: AgentKind, patch: Partial<AgentPresentationPreference>) {
    if (!desktop) return;
    const current = desktop.agentPresentation.find((item) => item.agent === agent)
      ?? { agent, alias: "", accent: "default" as AgentAccent, avatarStyle: "glyph" as AgentAvatarStyle };
    updateDesktop({ agentPresentation: [...desktop.agentPresentation.filter((item) => item.agent !== agent), { ...current, ...patch }] });
  }

  function captureShortcut(commandId: ShortcutCommandId, event: ReactKeyboardEvent<HTMLInputElement>) {
    event.preventDefault();
    event.stopPropagation();
    if (!desktop) return;
    const chord = shortcutChordFromEvent(event);
    if (!chord) return;
    const conflict = shortcutConflict(desktop.shortcuts, commandId, chord);
    if (conflict) {
      setShortcutError(uiText.settings.shortcutTaken(displayChord(chord), uiText.settings.shortcutNames[conflict]));
      return;
    }
    setShortcutError(undefined);
    updateDesktop({ shortcuts: { ...desktop.shortcuts, [commandId]: chord } as ShortcutBindings });
  }

  function resetShortcut(commandId: ShortcutCommandId) {
    if (!desktop) return;
    const chord = DEFAULT_SHORTCUTS[commandId];
    const conflict = shortcutConflict(desktop.shortcuts, commandId, chord);
    if (conflict) {
      setShortcutError(uiText.settings.shortcutRestoreFirst(uiText.settings.shortcutNames[conflict], uiText.settings.shortcutNames[commandId]));
      return;
    }
    setShortcutError(undefined);
    updateDesktop({ shortcuts: { ...desktop.shortcuts, [commandId]: chord } });
  }

  return (
    <div className="dialog-backdrop" role="presentation">
      <div aria-labelledby="agent-settings-title" aria-modal="true" className="settings-dialog" ref={dialogRef} role="dialog" tabIndex={-1}>
        <div className="new-session-dialog-heading">
          <div><span className="kicker">{uiText.settings.title}</span><h2 id="agent-settings-title">{section !== "agents" ? uiText.settings[section] : shownAgent?.name ?? pagesCopy.all}</h2></div>
          <button aria-label={uiText.common.close} className="dialog-close" onClick={onClose} title={uiText.common.close} type="button"><Icon name="close" size={14} /></button>
        </div>
        {/* One wrapper so the redesign can put the section list beside the
            content instead of above it. Both wrappers are `display: contents`
            in the shipped shell, so its layout is unchanged. */}
        <div className="settings-layout">
        {desktop && <div className="settings-primary-tabs" role="tablist">
          {SETTINGS_SECTIONS.map((item) => item !== "agents"
            ? <button aria-selected={section === item} key={item} onClick={() => setSection(item)} role="tab" type="button">{uiText.settings[item]}</button>
            // Agent heads its pages: All Agents, then each Agent in
            // the order chosen there, hidden ones too, dimmed, so their settings stay reachable.
            // Folded while another section is open (always open was untidy).
            : <Fragment key={item}>
              <button aria-expanded={section === "agents"} aria-selected={false} className="settings-nav-parent" onClick={() => showAgents("all")} role="tab" type="button">{uiText.settings.agents}</button>
              {section === "agents" && <div aria-label={uiText.settings.agents} className="settings-nav-sub" role="group">
                <button aria-selected={section === "agents" && agentPage === "all"} onClick={() => showAgents("all")} role="tab" type="button"><span aria-hidden="true" className="settings-nav-mark"><Icon name="grid" size={14} /></span><span>{pagesCopy.all}</span></button>
                {builtins.map((agent) => {
                  const presentation = desktop?.agentPresentation.find((entry) => entry.agent === agent.id);
                  const hidden = settings.hiddenBuiltinAgents.includes(agent.id);
                  return <button aria-selected={section === "agents" && agentPage === agent.id} className={hidden ? "is-hidden" : undefined} key={agent.id} onClick={() => showAgents(agent.id)} role="tab" title={hidden ? pagesCopy.hidden : undefined} type="button">
                    <AgentAvatar agent={agent.id} bitmapSrc={avatarFor(avatars, agent.id)?.dataUrl} label={presentation?.alias.trim() || agent.name} presentation={presentation} size={16} /><span>{presentation?.alias.trim() || agent.name}</span>
                  </button>;
                })}
              </div>}
            </Fragment>)}
        </div>}

        <div className="settings-content">
        {section === "agents" && shownAgent && <AgentPage
          agent={shownAgent}
          agentBrowser={agentBrowser}
          avatar={avatarFor(avatars, shownAgent.id)?.dataUrl}
          commandsKnown={shownCommands !== undefined || (listFor !== undefined && !answered)}
          connected={connection === "connected"}
          health={health.find((reading) => reading.id === shownAgent.id)}
          hiddenInAll={settings.hiddenBuiltinAgents.includes(shownAgent.id)}
          key={shownAgent.id}
          onAgentBrowser={(visible) => void setAgentBrowserVisible(visible).then(setAgentBrowser)}
          onOpen={(open, workspacePath) => onOpenAgentSetting?.(shownAgent.id, open, workspacePath)}
          onProject={setPageProject}
          onShowAll={() => showAgents("all")}
          onStatusPage={(page) => onOpenStatusPage?.(page)}
          onUpdateSettings={onUpdateSettings}
          presentation={desktop?.agentPresentation.find((item) => item.agent === shownAgent.id)}
          project={pageProject}
          projects={projectChoices.choices}
          rows={agentPageRows(shownAgent.id, shownCommands, uiText.commandMenu.desktop)}
          settings={settings}
          windowsService={Boolean(environment?.windowsService)}
        />}
        {section === "agents" && !shownAgent && <div className="settings-dialog-body">
          {connection !== "connected" && <div className="connection-notice" role="status">{uiText.settings.offlineAgents}</div>}
          {/* All Agents holds what is every Agent's:
              the order, whether each is offered and how it looks, kept here
              alone; the tools Synchord gives them all; and finding them again.
              What is one Agent's is on its own page. */}
          <section aria-labelledby="agent-settings-display" className="settings-group">
            <h3 className="settings-group-title" id="agent-settings-display">{pagesCopy.order}</h3>
            <p className="settings-explainer">{uiText.settings.visibilityHelp}</p>
            <div className="agent-settings-list">{builtins.map((agent, index) => {
              const hidden = settings.hiddenBuiltinAgents.includes(agent.id);
              const presentation = desktop?.agentPresentation.find((item) => item.agent === agent.id);
              const reorderable = connection === "connected";
              return <div
                className={`agent-settings-row builtin-agent-row ${dragging === agent.id ? "dragging" : ""}`}
                draggable={reorderable}
                key={agent.id}
                onDragEnd={() => setDragging(undefined)}
                onDragOver={(event) => { if (dragging) event.preventDefault(); }}
                onDragStart={(event) => { setDragging(agent.id); event.dataTransfer.effectAllowed = "move"; event.dataTransfer.setData("text/synchord-builtin-agent", agent.id); }}
                onDrop={(event) => { event.preventDefault(); const sourceId = event.dataTransfer.getData("text/synchord-builtin-agent"); setDragging(undefined); if (sourceId && sourceId !== agent.id) void moveBuiltinTo(sourceId, index); }}
              >
                {/* The grip is the keyboard control too. Drag alone would have
                    removed the only way to reorder without a pointer, and two
                    separate affordances for one action is what the arrows were.
                    Its title follows `reorderable`: the hint used to be shown in
                    both states, so a grip that was inert because agentd is
                    offline still promised drag and arrow keys. A control that
                    goes quietly dead has to say why. */}
                <span
                  aria-disabled={!reorderable}
                  aria-label={uiText.settings.reorderAgent(agent.name)}
                  className="agent-row-grip"
                  onKeyDown={(event) => {
                    if (!reorderable) return;
                    if (event.key === "ArrowUp" && index > 0) { event.preventDefault(); void move(agent.id, -1); }
                    if (event.key === "ArrowDown" && index < builtins.length - 1) { event.preventDefault(); void move(agent.id, 1); }
                  }}
                  role="button"
                  tabIndex={reorderable ? 0 : -1}
                  title={reorderable ? uiText.settings.reorderHint : uiText.settings.reorderOffline}
                >⠿</span>
                {desktop && <AgentAvatar agent={agent.id} bitmapSrc={avatarFor(avatars, agent.id)?.dataUrl} label={presentation?.alias.trim() || agent.name} presentation={presentation} size={32} />}
                <span className="agent-row-identity"><strong>{presentation?.alias.trim() || agent.name}</strong><small>{presentation?.alias.trim() ? `${agent.name} · ` : ""}{agent.available ? agent.version ?? uiText.settings.installed : uiText.settings.notFound}</small>
                  {/* Not found used to be the whole story: it named neither
                      what was looked for, nor where, nor how to fix it, so a
                      reinstall landing outside agentd's PATH needed a
                      hand-written diagnosis. */}
                  {!agent.available && agent.discovery && <small className="agent-row-diagnosis">{uiText.settings.notFoundDetail(agent.discovery.command, agent.discovery.pathOverride, agent.discovery.searchedPath.length)}</small>}
                  </span>
                <label className="agent-row-visible"><span>{uiText.settings.visible}</span><input checked={!hidden} disabled={connection !== "connected"} onChange={() => void onUpdateSettings({ ...settings, hiddenBuiltinAgents: hidden ? settings.hiddenBuiltinAgents.filter((id) => id !== agent.id) : [...settings.hiddenBuiltinAgents, agent.id] })} type="checkbox" /></label>
                {desktop && <button aria-expanded={editing === agent.id} aria-label={`${editing === agent.id ? uiText.settings.doneEditing : uiText.settings.editLook} ${agent.name}`} className="button ghost compact agent-row-edit" onClick={() => setEditing(editing === agent.id ? undefined : agent.id)} type="button">{editing === agent.id ? uiText.settings.doneEditing : uiText.settings.editLook}</button>}
                {desktop && editing === agent.id && <AgentLookEditor
                  agent={agent.id}
                  image={avatarFor(avatars, agent.id)?.dataUrl}
                  name={agent.name}
                  onChange={(patch) => updatePresentation(agent.id, patch)}
                  onChooseImage={(file) => void chooseAvatarFile(agent.id, file)}
                  onRemoveImage={() => { removeAgentAvatar(agent.id); updatePresentation(agent.id, { avatarStyle: "glyph" }); refreshAssets(); }}
                  presentation={presentation ?? { agent: agent.id, alias: "", accent: "default", avatarStyle: "glyph" }}
                />}
              </div>;
            })}</div>
            {assetError && section === "agents" && <div className="connection-notice error" role="alert">{assetError}</div>}
          </section>

          {/* Only a Windows desktop offers it; the host keeps the switch. Antigravity does not carry it. */}
          {windowsTool?.available && <section aria-labelledby="agent-settings-tools" className="settings-group">
            <h3 className="settings-group-title" id="agent-settings-tools">{pagesCopy.tools}</h3>
            <ul className="agent-page-rows">
              <li className="agent-page-row" data-kind="windows_tool">
                <div className="agent-page-row-text">
                  <strong id={windowsToolTitle}>{copy.windowsToolOffer}</strong>
                  <span className="agent-page-row-detail">{copy.windowsToolHelp}<InfoTip>{copy.windowsToolMore}</InfoTip></span>
                </div>
                <div className="agent-page-row-control"><input aria-labelledby={windowsToolTitle} checked={windowsTool.enabled} onChange={(event) => void setWindowsToolEnabled(event.target.checked).then(setWindowsTool)} type="checkbox" /></div>
              </li>
            </ul>
          </section>}
          {/* Also in Environment, where it was alone: an Agent that is not found is looked for from here. */}
          <section aria-labelledby="agent-settings-find" className="settings-group">
            <h3 className="settings-group-title" id="agent-settings-find">{pagesCopy.finding}</h3>
            <ul className="agent-page-rows">
              <AgentPageRowView detail={pagesCopy.rescanHelp} kind="rescan" title={pagesCopy.rescanTitle} why={connection === "connected" ? undefined : pagesCopy.rescanOffline}
                control={<button className="button secondary compact" disabled={connection !== "connected" || environment?.switching || rescanning} onClick={onRescan} type="button">{rescanning ? uiText.workbench.rescanning : pagesCopy.rescan}</button>}>
                {rescanNotice && <span className="agent-page-row-detail" role="status">{rescanNotice}</span>}
              </AgentPageRowView>
            </ul>
          </section>
        </div>}

        {section === "general" && desktop && <div className="settings-dialog-body settings-form">
          {/* Language was under Appearance and the attention sound was under
              Companion. Neither is what its section is about: one is regional
              and one fires on approvals and errors whether or not the pet is
              even shown, which is where nobody would look for it. What is set
              often comes first; moving data between versions, rarely, last.
              The profile leads: it is who the window greets, and the avatar
              menu's heading opens Settings here for it. */}
          <section className="settings-card profile-card"><h3>{uiText.settings.profile}</h3>
            <div className="profile-picture">
              <UserAvatar name={displayName({ ...profile, name: nameDraft }, systemName)} profile={profile} size={64} />
              <div className="settings-actions">
                <label className="button secondary">{uiText.profile.upload}<input accept="image/png,image/jpeg,image/webp" aria-label={uiText.profile.upload} hidden onChange={(event) => { void chooseProfileFile(event.target.files?.[0]); event.currentTarget.value = ""; }} type="file" /></label>
                {profile.avatar && <button className="button ghost" onClick={() => saveProfile({ name: nameDraft, avatar: undefined })} type="button">{uiText.profile.useInitials}</button>}
              </div>
            </div>
            <p className="settings-explainer">{uiText.profile.pictureHelp}</p>
            {profileError && <div className="connection-notice error" role="alert">{profileError}</div>}
            <label className="settings-field">{uiText.profile.name}<input maxLength={PROFILE_NAME_MAX} onChange={(event) => { setNameDraft(event.target.value); saveProfile({ ...profile, name: event.target.value }); }} placeholder={systemName || uiText.profile.namePlaceholder} value={nameDraft} /></label>
            <p className="settings-explainer">{uiText.profile.nameHelp}{systemName && !nameDraft.trim() ? ` ${uiText.profile.nameFromAccount(systemName)}` : ""}</p>
          </section>
          <section className="settings-card"><h3>{copy.language}</h3>
            <label className="settings-field">{copy.language}<select value={desktop.locale} onChange={(event) => updateDesktop({ locale: event.target.value as Locale })}>{LOCALES.map((item) => <option key={item} value={item}>{localeName(item, copy)}</option>)}</select></label>
            <p className="settings-explainer">{copy.languageHelp}</p>
          </section>
          <section className="settings-card"><h3>{copy.notifications}</h3>
            <label className="settings-field">{copy.sound}<select value={desktop.sound} onChange={(event) => updateDesktop({ sound: event.target.value as SoundPreference })}><option value="off">{copy.soundOff}</option><option value="attention">{copy.soundAttention}</option></select></label>
            <p className="settings-explainer">{copy.soundHelp}</p>
          </section>
          <section className="settings-card"><h3>{copy.followUp}</h3>
            <label className="settings-field">{copy.followUpWhen}<select value={followUp} onChange={(event) => setFollowUp(event.target.value as FollowUp)}>
              <option value="queue">{copy.followUpQueue}</option><option value="steer">{copy.followUpSteer}</option>
            </select></label>
            <p className="settings-explainer">{copy.followUpHelp}</p>
          </section>
          {/* The repositories' own hooks, which agentd's git runs only at
              the person's word (crate::git::repository_hooks): off unless
              chosen, since they run outside every Agent's sandbox; a switch
              for those who rely on them. */}
          <section className="settings-card"><h3>{copy.git}</h3>
            <label className="check-setting"><input checked={settings.runRepositoryHooks === true} disabled={connection !== "connected"} onChange={(event) => void onUpdateSettings({ ...settings, runRepositoryHooks: event.target.checked })} type="checkbox" />{copy.runRepositoryHooks}</label>
            <p className="settings-explainer">{copy.runRepositoryHooksHelp}</p>
          </section>
          {/* Only a Windows desktop offers it; the host keeps the switch. */}
          {windowSetting?.available && <section className="settings-card"><h3>{copy.windowBehavior}</h3>
            <label className="check-setting"><input checked={windowSetting.closeToTray} onChange={(event) => void setWindowBehavior({ closeToTray: event.target.checked }).then(setWindowSetting)} type="checkbox" />{copy.closeToTray}</label>
            <p className="settings-explainer">{copy.closeToTrayHelp}</p>
          </section>}
          <WebBrowserSettingsCard focused={initialCard === "web-browser"} />
          <DesktopMigrationPanel locale={desktop.locale} connected={connection !== "disconnected"} />
        </div>}

        {section === "appearance" && desktop && <div className="settings-dialog-body settings-form">
          <p className="settings-explainer">{uiText.settings.presentationHelp}</p>
          <section className="settings-card"><h3>{uiText.settings.themeSurfaces}</h3><div className="settings-grid">
            <label>{uiText.settings.theme}<select value={desktop.theme} onChange={(event) => updateDesktop({ theme: event.target.value as ThemePreference })}><option value="system">{uiText.settings.followSystem}</option><option value="dark">{uiText.settings.dark}</option><option value="light">{uiText.settings.light}</option></select></label>
            <label>{uiText.settings.motion}<select value={desktop.appearance.motion} onChange={(event) => updateAppearance({ motion: event.target.value as AppearancePreferences["motion"] })}><option value="system">{uiText.settings.followSystem}</option><option value="reduce">{uiText.settings.reduce}</option><option value="full">{uiText.settings.full}</option></select></label>
            <label>{uiText.settings.diffEmphasis}<select value={desktop.appearance.diffStyle} onChange={(event) => updateAppearance({ diffStyle: event.target.value as AppearancePreferences["diffStyle"] })}><option value="color">{uiText.settings.color}</option><option value="markers">{uiText.settings.markers}</option><option value="both">{uiText.settings.colorMarkers}</option></select></label>
            <label title={uiText.transcriptView.settingHelp}>{uiText.transcriptView.setting}<select value={desktop.appearance.transcriptView} onChange={(event) => updateAppearance({ transcriptView: event.target.value as TranscriptView })}>
              {TRANSCRIPT_VIEWS.map((view) => <option key={view} value={view}>{uiText.transcriptView[view]}</option>)}
            </select></label>
            {/* A choice like its neighbours, not a switch: the one switch among
                these selects sat out of line with them. */}
            <label title={uiText.settings.pointerHelp}>{uiText.settings.pointer}<select value={desktop.appearance.pointerCursor ? "hand" : "arrow"} onChange={(event) => updateAppearance({ pointerCursor: event.target.value === "hand" })}><option value="hand">{uiText.settings.pointerHand}</option><option value="arrow">{uiText.settings.pointerArrow}</option></select></label>
          </div><p className="settings-explainer">{uiText.transcriptView.settingHelp}</p></section>
          <section className="settings-card"><h3>{uiText.settings.typography}</h3><div className="settings-grid typography-grid">
            <InterfaceFontField custom={desktop.appearance.uiFontCustom} family={desktop.appearance.uiFontFamily} onChange={updateAppearance} />
            <label>{uiText.settings.interfaceSize}<input max={18} min={11} onChange={(event) => updateAppearance({ uiFontSize: Math.min(18, Math.max(11, Number(event.target.value) || DEFAULT_APPEARANCE.uiFontSize)) })} type="number" value={desktop.appearance.uiFontSize} /></label>
            <label>{uiText.settings.codeFont}<select value={desktop.appearance.codeFontFamily} onChange={(event) => updateAppearance({ codeFontFamily: event.target.value as AppearancePreferences["codeFontFamily"] })}><option value="system_mono">{uiText.settings.systemMono}</option><option value="cascadia">Cascadia Code</option><option value="consolas">Consolas</option></select></label>
            <label>{uiText.settings.codeSize}<input max={20} min={11} onChange={(event) => updateAppearance({ codeFontSize: Math.min(20, Math.max(11, Number(event.target.value) || DEFAULT_APPEARANCE.codeFontSize)) })} type="number" value={desktop.appearance.codeFontSize} /></label>
            <label>{uiText.settings.terminalFont}<select value={desktop.appearance.terminalFontFamily} onChange={(event) => updateAppearance({ terminalFontFamily: event.target.value as AppearancePreferences["terminalFontFamily"] })}><option value="system_mono">{uiText.settings.systemMono}</option><option value="cascadia">Cascadia Code</option><option value="consolas">Consolas</option></select></label>
            <label>{uiText.settings.terminalSize}<input max={22} min={10} onChange={(event) => updateAppearance({ terminalFontSize: Math.min(22, Math.max(10, Number(event.target.value) || DEFAULT_APPEARANCE.terminalFontSize)) })} type="number" value={desktop.appearance.terminalFontSize} /></label>
          </div><button className="button ghost" onClick={() => updateAppearance(DEFAULT_FONTS)} type="button">{uiText.settings.resetFonts}</button></section>
          <section className="settings-card"><h3>{copy.skins}</h3>
            <p className="settings-explainer">{copy.skinsHelp}</p>
            <ThemePicker activeId={desktop.activeSkinId} making={makingSkin} mode={previewTheme} onMake={() => setMakingSkin((open) => !open)} onRemove={removeSkin} onSelect={(id) => updateDesktop({ activeSkinId: id })} skins={skins} />
            {makingSkin && <ThemeMaker onClose={() => setMakingSkin(false)} onSave={keepMadeSkin} />}
            <div className="settings-actions">
              <button className="button secondary" onClick={exportActiveSkin} type="button">{copy.exportSkin}</button>
              <label className="button secondary">{copy.importSkin}<input accept="application/json,.json" hidden onChange={(event) => { void chooseSkinFile(event.target.files?.[0]); event.currentTarget.value = ""; }} type="file" /></label>
              <button className="button ghost" onClick={() => { removeCustomSkinPackages(); if (!BUILTIN_SKINS.some((skin) => skin.id === desktop.activeSkinId)) updateDesktop({ activeSkinId: DEFAULT_SKIN.id }); refreshAssets(); }} disabled={skins.length === BUILTIN_SKINS.length} type="button">{copy.removeCustom}</button>
            </div>
          </section>
          <section className="settings-card"><h3>{copy.background}</h3>
            <p className="settings-explainer">{copy.backgroundHelp}</p>
            {background && <div className="background-settings-preview"><img alt="" src={background.dataUrl} /><span>{background.width}×{background.height}</span></div>}
            {/* Applied as it moves, so the workbench behind the dialog shows the result. */}
            {background && <label>{copy.backgroundVisibility}<input max={BACKGROUND_VISIBILITY.max} min={BACKGROUND_VISIBILITY.min} onChange={(event) => { const value = Number(event.target.value); setBackgroundVisibility(value); writeBackgroundVisibility(value); refreshAssets(); }} step={BACKGROUND_VISIBILITY.step} type="range" value={backgroundVisibility} /><small>{backgroundVisibility}%</small></label>}
            {background && <p className="settings-explainer">{copy.backgroundVisibilityHelp}</p>}
            <div className="settings-actions">
              <label className="button secondary">{copy.chooseBackground}<input accept="image/png,image/jpeg,image/webp" hidden onChange={(event) => { void chooseBackgroundFile(event.target.files?.[0]); event.currentTarget.value = ""; }} type="file" /></label>
              <button className="button ghost" disabled={!background} onClick={() => { clearLocalBackground(); refreshAssets(); }} type="button">{copy.clearBackground}</button>
            </div>
          </section>
          {assetError && <div className="connection-notice error" role="alert">{assetError}</div>}
          <section className="settings-card"><h3>{uiText.settings.layout}</h3><p className="settings-explainer">{uiText.settings.layoutHelp}</p><button className="button secondary" onClick={onResetLayout} type="button">{uiText.settings.resetPanels}</button></section>
        </div>}

        {section === "companion" && desktop && <div className="settings-dialog-body settings-form">
          <section className="settings-card"><h3>{copy.companion}</h3>
            <p className="settings-explainer">{copy.companionHelp}</p>
            <label className="check-setting"><input checked={desktop.companionVisible} onChange={(event) => updateDesktop({ companionVisible: event.target.checked })} type="checkbox" />{copy.showCompanion}</label>
            <h4>{copy.choosePet}</h4>
            <CompanionPicker chosen={desktop.companionPet} onChoose={(pet) => updateDesktop({ companionPet: pet })} onReorder={(order) => updateDesktop({ companionOrder: order })} order={desktop.companionOrder} />
            <label>{copy.petSize}<input max="160" min="72" onChange={(event) => updateDesktop({ companionSize: Number(event.target.value) })} type="range" value={desktop.companionSize} /><small>{clipHeight(desktop.companionSize)}px</small></label>
          </section>
          <section className="settings-card"><h3>{copy.petBehavior}</h3>
            <label className="check-setting"><input checked={behavior.actions} onChange={(event) => changeBehavior({ actions: event.target.checked })} type="checkbox" />{copy.petActions}</label>
            <p className="settings-explainer">{copy.petActionsHelp}</p>
            <label className="check-setting"><input checked={behavior.bubbles} onChange={(event) => changeBehavior({ bubbles: event.target.checked })} type="checkbox" />{copy.petBubbles}</label>
            <label className="check-setting"><input checked={behavior.quietNight} disabled={!behavior.bubbles} onChange={(event) => changeBehavior({ quietNight: event.target.checked })} type="checkbox" />{copy.petQuietNight}</label>
            <label className="check-setting"><input checked={behavior.wander} onChange={(event) => changeBehavior({ wander: event.target.checked })} type="checkbox" />{copy.petWander}</label>
          </section>
        </div>}

        {section === "connection" && desktop && <div className="settings-dialog-body settings-form">
          {/* Both running: each side has its part, neither is the default. */}
          {environment?.both && <p className="settings-explainer">{connectionCopy.bothRun}</p>}
          <section className="settings-card"><h3>{onWindows ? connectionCopy.titleWindows : connectionCopy.title}</h3><p className="settings-explainer">{onWindows ? connectionCopy.explainerWindows : connectionCopy.explainer}</p>
            {environment && !environment.both && <>
              <div className="environment-segmented-row"><strong>{connectionCopy.runsOn}</strong>
                <div aria-label={connectionCopy.runsOn} className="environment-segmented" role="group">
                  {([["windows", "Windows"], ["wsl", "WSL"]] as const).map(([side, name]) => <button aria-pressed={environment.current === side} key={side}
                    disabled={environment.current !== side && (environment.switching || connection === "connecting" || (side === "windows" && !environment.windowsService))}
                    onClick={() => {
                      if (environment.current === side) return;
                      setAskingSide(askingSide === side ? undefined : side);
                    }} title={side === "windows" && !environment.windowsService ? connectionCopy.noWindowsService : undefined} type="button">{name}</button>)}
                </div>
              </div>
              <p className="settings-explainer">{environment.switching ? connectionCopy.switching : connectionCopy.environmentHelp}</p>
              {/* What a switch does is said when the other side is chosen. */}
              {askingSide && askingSide !== environment.current && !environment.switching && <EnvironmentSwitchConfirm name={askingSide === "windows" ? "Windows" : environment.wslName} running={environment.running}
                onCancel={() => setAskingSide(undefined)} onConfirm={() => { setAskingSide(undefined); environment.onSwitch(askingSide); }} />}
            </>}
            {/* Held while connected, and said so rather than left grey. */}
            {connection !== "disconnected" && !onWindows && <p className="settings-explainer" role="note">{connectionCopy.disconnectToChange}</p>}
            {(environment ? !onWindows : wslHost?.hostKind !== "native") && <label>{connectionCopy.distro} <small>{connectionCopy.distroOptional}</small>
              {wslHost && wslHost.distros.length > 0 ? (
                <select disabled={connection !== "disconnected"} aria-label={connectionCopy.distro} value={desktop.distro} onChange={(event) => { const next = event.target.value; updateDesktop({ distro: next }); onRefreshWslHost?.(next); }}>
                  <option value="">{connectionCopy.defaultDistroOption}</option>
                  {wslHost.distros.map((distro) => <option key={distro.name} value={distro.name}>{distroOptionLabel(distro)}</option>)}
                  {desktop.distro && !wslHost.distros.some((distro) => distro.name === desktop.distro) ? <option value={desktop.distro}>{desktop.distro}</option> : null}
                </select>
              ) : (
                <input maxLength={128} placeholder="Ubuntu" value={desktop.distro} onChange={(event) => updateDesktop({ distro: event.target.value })} />
              )}
            </label>}
            {!onWindows && <><label className="settings-field">{connectionCopy.serviceSource}<select disabled={connection !== "disconnected"} value={desktop.agentdPath === BUNDLED_AGENTD_PATH ? "bundled" : "custom"} onChange={(event) => { const next = event.target.value === "bundled" ? BUNDLED_AGENTD_PATH : "agentd"; updateDesktop({ agentdPath: next }); onRefreshWslHost?.(undefined, next); }}>
              <option value="bundled">{connectionCopy.bundledService}</option>
              <option value="custom">{connectionCopy.customService}</option>
            </select></label>
            {desktop.agentdPath === BUNDLED_AGENTD_PATH ? <p className="settings-explainer">{connectionCopy.bundledHelp}</p>
              : <label className="settings-field">{connectionCopy.agentdPath}<input disabled={connection !== "disconnected"} maxLength={4096} value={desktop.agentdPath} onBlur={(event) => onRefreshWslHost?.(undefined, event.target.value)} onChange={(event) => updateDesktop({ agentdPath: event.target.value })} /></label>}</>}
            {(wslHostLoading || wslHost) && <div className={`connection-notice ${wslHost && hostStatusIsError(wslHost) ? "error" : ""}`} role="status">{wslHostLoading ? (onWindows ? connectionCopy.probingWindows : connectionCopy.probing) : wslHost ? serviceMessage(locale, hostStatusSummary(wslHost)) : connectionCopy.probing}</div>}
            {connection === "connected" && liveSessions && <p className="settings-explainer">{uiText.workbench.liveAgents}{uiText.workbench.liveAgentsSeparator}{liveSessions}</p>}
            {rescanNotice && <p className="connection-notice" role="status">{rescanNotice}</p>}
            <div className="settings-actions"><span><i className={`status-dot ${connection}`} />{uiText.companion[connection]}</span>
              <button className="button ghost" disabled={wslHostLoading || environment?.switching} onClick={() => onRefreshWslHost?.()} type="button">{onWindows ? connectionCopy.refreshWindows : connectionCopy.refreshHost}</button>
              {!onWindows && wslHost && canInstallEmbedded(wslHost) && connection !== "connected" ? <button className="button secondary" disabled={wslHostLoading} onClick={onInstallEmbedded} type="button">{wslHost.agentd.status === "found" ? connectionCopy.replaceEmbedded : connectionCopy.installEmbedded}</button> : null}
              {!onWindows && wslHost && !wslHost.embedded.available && wslHost.agentd.status === "missing" ? <small>{connectionCopy.noEmbedded}</small> : null}
              {connection === "connected" ? <><button className="button secondary" disabled={environment?.switching || rescanning} onClick={onRescan} type="button">{rescanning ? uiText.workbench.rescanning : connectionCopy.rescan}</button><button className="button ghost" disabled={environment?.switching} onClick={onDisconnect} type="button">{connectionCopy.disconnect}</button></> : <button className="button primary" disabled={connection === "connecting" || environment?.switching} onClick={onConnect} type="button">{connection === "connecting" ? connectionCopy.connecting : onWindows ? connectionCopy.connectWindows : connectionCopy.connect}</button>}
            </div>
          </section>
          {environment?.both && (() => {
            // The side not in front: how it is, and a start if it is down.
            const other = environment.current === "windows" ? "wsl" : "windows";
            const state = environment.both.states[other];
            return <section aria-label={other === "windows" ? connectionCopy.titleWindows : connectionCopy.title} className="settings-card">
              <h3>{other === "windows" ? connectionCopy.titleWindows : connectionCopy.title}</h3>
              <p className="settings-explainer">{other === "windows" ? connectionCopy.explainerWindows : connectionCopy.wslRow}</p>
              <div className="settings-actions"><span><i className={`status-dot ${state === "connected" || state === "connecting" ? state : "disconnected"}`} />{state === "connected" ? uiText.companion.connected : state === "connecting" ? connectionCopy.sideStarting : connectionCopy.sideOff}</span>
                {state !== "connected" && state !== "connecting" && <button className="button primary" disabled={connection !== "connected"} onClick={() => environment.both?.onConnect(other)} type="button">{connectionCopy.sideConnect}</button>}
              </div>
            </section>;
          })()}
        </div>}

        {section === "phone" && desktop && <div className="settings-dialog-body settings-form"><PhoneAccessPanel /></div>}

        {section === "shortcuts" && desktop && <div className="settings-dialog-body settings-form">
          <p className="settings-explainer">{uiText.settings.shortcutsHelp}</p>
          {shortcutError && <div className="connection-notice error" role="alert">{shortcutError}</div>}
          {/* Grouped, one line each, in the reader's language and with keys as
              a keyboard shows them (reported from use: English
              names and "Mod+Comma" in a Chinese window). */}
          {(["Sessions", "Conversation", "Workbench", "Navigation"] as const).map((group) => <section className="shortcut-group" key={group}>
            <h3>{uiText.settings.shortcutGroups[group]}</h3>
            <div className="shortcut-list">{SHORTCUT_COMMANDS.filter((command) => command.group === group).map((command) => <label className="shortcut-row" key={command.id}>
              <span>{uiText.settings.shortcutNames[command.id]}</span>
              <input aria-label={uiText.settings.shortcutOf(uiText.settings.shortcutNames[command.id])} onKeyDown={(event) => captureShortcut(command.id, event)} readOnly value={displayChord(desktop.shortcuts[command.id])} />
              <button className="button ghost compact" disabled={desktop.shortcuts[command.id] === DEFAULT_SHORTCUTS[command.id]} onClick={() => resetShortcut(command.id)} type="button">{uiText.settings.reset}</button>
            </label>)}</div>
          </section>)}
          <button className="button secondary" onClick={() => updateDesktop({ shortcuts: { ...DEFAULT_SHORTCUTS } })} type="button">{uiText.settings.resetAllShortcuts}</button>
        </div>}
        </div>
        </div>
        {profileCrop && <ImageCropDialog cancelLabel={uiText.common.cancel} horizontalLabel={uiText.settings.horizontal} image={profileCrop} onCancel={() => setProfileCrop(undefined)} onSave={(image) => {
          saveProfile({ name: nameDraft, avatar: image });
          setProfileCrop(undefined);
        }} saveLabel={uiText.settings.useAvatar} title={uiText.settings.cropAvatar} verticalLabel={uiText.settings.vertical} zoomLabel={uiText.settings.zoom} />}
        {avatarCrop && <ImageCropDialog cancelLabel={uiText.common.cancel} horizontalLabel={uiText.settings.horizontal} image={avatarCrop.image} onCancel={() => setAvatarCrop(undefined)} onSave={(image) => {
          const saved = saveAgentAvatar(avatarCrop.agent, image);
          setAssetError(saved ? undefined : copy.avatarRejected);
          if (saved) updatePresentation(avatarCrop.agent, { avatarStyle: "bitmap" });
          setAvatarCrop(undefined);
          refreshAssets();
        }} saveLabel={uiText.settings.useAvatar} title={uiText.settings.cropAvatar} verticalLabel={uiText.settings.vertical} zoomLabel={uiText.settings.zoom} />}
        {backgroundCrop && <ImageCropDialog aspect={backgroundCrop.aspect} cancelLabel={uiText.common.cancel} horizontalLabel={uiText.settings.horizontal} image={backgroundCrop.image} onCancel={() => setBackgroundCrop(undefined)} onSave={(image) => {
          setAssetError(writeLocalBackground(image, undefined, backgroundVisibility) ? undefined : copy.backgroundRejected);
          setBackgroundCrop(undefined);
          refreshAssets();
        }} output={backgroundCropOutput(backgroundCrop.aspect)} previewShape="rect" saveLabel={uiText.settings.useBackground} title={uiText.settings.cropBackground} verticalLabel={uiText.settings.vertical} zoomLabel={uiText.settings.zoom} />}
      </div>
    </div>
  );
}
