import synchordMark from "./assets/synchord-mark.svg";
import { SkillBadge, skillDraft, useSessionSkills } from "./SessionSkills";
import type { SessionSkill } from "./generated/SessionSkill";
import type { TerminalProfile } from "./generated/TerminalProfile";
import { SessionGoalStrip } from "./SessionGoalStrip";
import { permissionModeName, type AgentChoice, type RenderAvatar } from "./SessionTeamPanel";
import type { TeamBlocks } from "./HydraBlock";
import { BackgroundMark, BackgroundPanel } from "./BackgroundPanel";
import { pluginDirName, usePluginDirPicker } from "./GrokPluginDir";
import { ResidentRoster } from "./ResidentRoster";
import { summarizeBackground } from "./backgroundWork";
import { useBackgroundShelf } from "./useBackgroundShelf";
import type { TeamHeadDetail } from "./generated/TeamHeadDetail";
import { DEFAULT_TEAM, canLead, leadOf, teamChangeEffects, teamSettingsProblem } from "./teamPresentation";
import type { SessionTeam } from "./generated/SessionTeam";
import type { TeamSettings } from "./generated/TeamSettings";
import type { TeamChangedNotification } from "./generated/TeamChangedNotification";
import type { TeamResponse } from "./generated/TeamResponse";
import type { StopTeamHeadsResponse } from "./generated/StopTeamHeadsResponse";
import type { MergeTeamHeadParams } from "./generated/MergeTeamHeadParams";
import type { MergeTeamHeadResponse } from "./generated/MergeTeamHeadResponse";
import { WorkbenchMenu } from "./WorkbenchMenu";
import { AgentStatusDialog, type AgentPage } from "./AgentStatusDialog";
import { UsageStatsDialog } from "./UsageStatsDialog";
import { ScheduledTasksDialog } from "./ScheduledTasksDialog";
import { FeedbackContext, useFeedback } from "./feedback";
import { FeedbackTray } from "./FeedbackUi";
import { ScheduledTaskEditor, type ScheduleConversation } from "./ScheduledTaskEditor";
import { ToolsExtensionsDialog } from "./ToolsExtensionsDialog";
import { HistoryDialog, type HistorySource } from "./HistoryDialog";
import { useNativeHistory } from "./useNativeHistory";
import { projectSessionTasks, backgroundableTools, runningCommandTools, toolsInBackground } from "./sessionTasks";
import { ApprovalDetailView } from "./ApprovalDetailView";
import { invokeHost, listenHost } from "./desktopHost";
import { UserInputDialog } from "./UserInputDialog";
import { useUserInputs } from "./useUserInputs";
import { useStartChoices, type StartChoices, type StartChoicesRead } from "./useStartChoices";
import { ConversationFind } from "./ConversationFind";
import { useAgentUpdates } from "./useAgentUpdates";
import { componentUpdateRunning } from "./useAgentUpdate";
import { useGrokUpdate, updateRunning } from "./useGrokUpdate";
import { createPortal, flushSync } from "react-dom";
import {
  Fragment,
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type DragEvent as ReactDragEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";

import type { ApprovalDismissNotification } from "./generated/ApprovalDismissNotification";
import type { AgentAuthAction } from "./generated/AgentAuthAction";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";
import type { AgentHealthNotification } from "./generated/AgentHealthNotification";
import type { AgentKind } from "./generated/AgentKind";
import type { NativeHistoryOffer } from "./generated/NativeHistoryOffer";
import type { CancelTurnParams } from "./generated/CancelTurnParams";
import type { CancelTurnResponse } from "./generated/CancelTurnResponse";
import type { CheckAgentsHealthResponse } from "./generated/CheckAgentsHealthResponse";
import type { CreateManagedWorktreeParams } from "./generated/CreateManagedWorktreeParams";
import type { CreateManagedWorktreeResponse } from "./generated/CreateManagedWorktreeResponse";
import type { CreateSessionParams } from "./generated/CreateSessionParams";
import type { CodexProjectTrustAnswer } from "./generated/CodexProjectTrustAnswer";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { CloseSessionParams } from "./generated/CloseSessionParams";
import type { CloseSessionResponse } from "./generated/CloseSessionResponse";
import type { DeleteSessionParams } from "./generated/DeleteSessionParams";
import type { DeleteSessionResponse } from "./generated/DeleteSessionResponse";
import type { DurableProject } from "./generated/DurableProject";
import type { DurableSession } from "./generated/DurableSession";
import type { ForkSessionParams } from "./generated/ForkSessionParams";
import type { SetSessionGoalParams } from "./generated/SetSessionGoalParams";
import type { SetSessionGoalResponse } from "./generated/SetSessionGoalResponse";
import type { ForkSessionResponse } from "./generated/ForkSessionResponse";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { OpenSessionParams } from "./generated/OpenSessionParams";
import type { FocusSessionParams } from "./generated/FocusSessionParams";
import type { SessionReleasedNotification } from "./generated/SessionReleasedNotification";
import type { ReadSessionEventsParams } from "./generated/ReadSessionEventsParams";
import type { ExportSessionParams } from "./generated/ExportSessionParams";
import type { ExportSessionResponse } from "./generated/ExportSessionResponse";
import type { ReadSessionEventsResponse } from "./generated/ReadSessionEventsResponse";
import type { UpdateDurableSessionParams } from "./generated/UpdateDurableSessionParams";
import type { ListAgentsResponse } from "./generated/ListAgentsResponse";
import type { ListManagedWorktreesResponse } from "./generated/ListManagedWorktreesResponse";
import type { SessionEvent } from "./generated/SessionEvent";
import type { SessionMoveOperation } from "./generated/SessionMoveOperation";
import type { SessionTitleChangedNotification } from "./generated/SessionTitleChangedNotification";
import type { SessionSnapshot } from "./generated/SessionSnapshot";
import type { SnapshotParams } from "./generated/SnapshotParams";
import type { SessionEventKind } from "./generated/SessionEventKind";
import type { SessionConfigValue } from "./generated/SessionConfigValue";
import type { SessionTransport } from "./generated/SessionTransport";
import { catalogModelChoices, defaultSessionTransport, launchModelChoices, launchReasoningEfforts, museContributorNote, museReasoningNotice, museRunsAsContributor, selectedSessionTransport, transportMustBeChosen, namesItsTransport, sessionTransportName, sessionTransportTag } from "./agentTransports";
import { launchSelection, readLaunchChoices, rememberLaunchChoice } from "./launchChoices";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { SessionToolRestrictions } from "./generated/SessionToolRestrictions";
import type { SetSessionConfigOptionParams } from "./generated/SetSessionConfigOptionParams";
import type { SetSessionConfigOptionResponse } from "./generated/SetSessionConfigOptionResponse";
import type { EditQueuedPromptParams } from "./generated/EditQueuedPromptParams";
import type { MoveQueuedPromptParams } from "./generated/MoveQueuedPromptParams";
import type { QueueMove } from "./generated/QueueMove";
import type { SteerQueuedPromptParams } from "./generated/SteerQueuedPromptParams";
import type { CloseWorkspaceTerminalsParams } from "./generated/CloseWorkspaceTerminalsParams";
import type { CloseWorkspaceTerminalsResponse } from "./generated/CloseWorkspaceTerminalsResponse";
import type { EnqueuePromptParams } from "./generated/EnqueuePromptParams";
import type { PromptQueueResponse } from "./generated/PromptQueueResponse";
import type { QueuedPrompt } from "./generated/QueuedPrompt";
import type { StartNextQueuedPromptParams } from "./generated/StartNextQueuedPromptParams";
import type { StartNextQueuedPromptResponse } from "./generated/StartNextQueuedPromptResponse";
import type { UnqueuePromptParams } from "./generated/UnqueuePromptParams";
import type { StartTurnParams } from "./generated/StartTurnParams";
import type { StartTurnResponse } from "./generated/StartTurnResponse";
import type { ReadUsageStatsParams } from "./generated/ReadUsageStatsParams";
import type { ReadUsageTodayResponse } from "./generated/ReadUsageTodayResponse";
import type { SteerTurnParams } from "./generated/SteerTurnParams";
import type { SteerTurnResponse } from "./generated/SteerTurnResponse";
import type { TurnId } from "./generated/TurnId";
import type { TurnAttachment } from "./generated/TurnAttachment";
import type { UpdateUserSettingsParams } from "./generated/UpdateUserSettingsParams";
import type { UpdateUserSettingsResponse } from "./generated/UpdateUserSettingsResponse";
import type { UserInputDismissNotification } from "./generated/UserInputDismissNotification";
import type { SideConversationEventNotification } from "./generated/SideConversationEventNotification";
import { SavedSidesList } from "./SavedSidesList";
import { SideConversationPanel } from "./SideConversationPanel";
import { useSideConversations } from "./useSideConversations";
import { GitDiffReview } from "./GitDiffReview";
import { accentColors, AGENT_PRODUCT_NAMES, AgentAvatar, AgentPicker, installable } from "./AgentIdentity";
import { StartSettingTags, type StartSetting } from "./StartSettings";
import { AgentSettingsDialog, SETTINGS_SECTIONS, type SettingsSection } from "./AgentSettingsDialog";
import { rememberAgentCommands } from "./agentCommandMemory";
import type { AgentPageOpen } from "./agentPageRows";
import { normalizeBuiltinOrder, presentedAgents } from "./agentPresentation";
import { RichMessage } from "./RichMessage";
import { SessionConfigFields } from "./SessionConfigFields";
import { ComposerCommandMenu, composerMenuOptionId } from "./ComposerCommandMenu";
import { PresetEditor, PresetSlotsMenu, presetOptionId } from "./PresetSlots";
import { ClaudeBatchConfirm } from "./ClaudeBatchConfirm";
import { readPromptSlots, slotOfKey, writePromptSlots, type PromptSlot } from "./promptSlots";
import { FileMentionMenu, mentionEntries, mentionOptionId, referenceIcon, type MentionEntry } from "./FileMentionMenu";
import { referenceOf, useContextReferences, type ChosenReference } from "./contextMentions";
import type { ContextMentionCandidate } from "./generated/ContextMentionCandidate";
import { ExperimentalFeaturesDialog } from "./ExperimentalFeaturesDialog";
import { PrivacyDialog } from "./PrivacyDialog";
import { AgentOwnSettingsDialog } from "./AgentOwnSettingsDialog";
import { ClaudeSettingsDialog } from "./ClaudeSettingsDialog";
import { AntigravitySettingsDialog } from "./AntigravitySettingsDialog";
import { GrokSettingsDialog } from "./GrokSettingsDialog";
import type { SessionAgentSettings } from "./generated/SessionAgentSettings";
import { ImportSetupDialog } from "./ImportSetupDialog";
import { insertMention, mentionAt, useFileSuggestions } from "./fileMentions";
import type { FileSuggestion } from "./generated/FileSuggestion";
import { oneTurnModel } from "./oneTurnModel";
import { chooseOrchestrator } from "./orchestratorPair";
import { composerMenuEntries, composerMenuQuery, filterComposerMenu, goalAction, handledByInterface, isShellPrompt, requiresArgument, resolveSlashCommand, resolveTypedCommand, type ComposerAction, type ComposerMenuEntry } from "./composerCommands";
import { WorkspaceFilePreview } from "./WorkspaceFilePreview";
import {
  agentdServices,
  callAgentd,
  connectAgentd,
  connectAgentdService,
  disconnectAgentd,
  listenAgentd,
  listenAgentdServices,
  probeWslHost,
  installEmbeddedAgentd,
  agentEnvironment,
  setAgentEnvironment,
  installWsl,
  listenCompanionClosed,
  listenCompanionOpenSession,
  listenCompanionRequests,
  usageHomes,
  setWindowBehavior,
  systemUserName,
  pickWorkspacePath,
  openClaudeInsightsReport,
  saveTextFile,
  publishMachineStatus,
  respondAgentdRequest,
  setCompanionVisible,
  agentWorkspacePath,
  type AgentdRequestEvent,
} from "./rpc";
import { projectDisplayName, projectExtraFolders, workspaceDisplayName } from "./workspacePaths";
import type { AddProjectResponse } from "./generated/AddProjectResponse";
import type { ListFoldersResponse } from "./generated/ListFoldersResponse";
import { SetupGuide } from "./SetupGuide";
import { setupStep, wslUsable } from "./setupSteps";
import { EnvironmentChoice } from "./EnvironmentChoice";
import { AddProjectButton } from "./AddProjectButton";
import { NewProjectDialog } from "./NewProjectDialog";
import { StartSide, type ProjectSide } from "./ProjectSides";
import { firstUnforkableTurn } from "./forkLimits";
import { rememberSideCounts, sideCounts } from "./environmentCounts";
import { configuredSides, openableSides, otherSideService, pathSide, projectSides, sessionOtherSideService } from "./serviceSides";
import type { AgentPageTarget } from "./settingsSource";
import { behindOther, cardSide, lastPageSide, rememberPageSide, serviceSidesOf, signedOutSomewhere, updateWaiting, useOtherSide } from "./otherSide";
import { bothSidesHistory, storeRoutes } from "./historySides";
import type { AgentdServices } from "./desktopHostContract";
import { WINDOWS_INSTALL } from "./windowsInstall";
import { connectFailureMessage, connectOncePreviousServiceGone, hostStatusSummary, PREVIOUS_SERVICE_WAIT_MS, type WslHostStatus } from "./wslHost";
import { serviceMessage } from "./serviceText";
import { Icon } from "./Icon";
import type { EnvironmentControls } from "./EnvironmentSwitchConfirm";
import { ServiceNotice, serviceNeedsAttention, type NoticeSide } from "./ServiceNotice";
import { WorkspaceBrowser } from "./WorkspaceBrowser";
import { WorkspaceSelector } from "./WorkspaceSelector";
import { StartBranch, newWorktreeBranch, readStartWorktree, writeStartWorktree } from "./StartPlace";
import { AGENT_OPTION, AppendPromptChoices, MuseStartChoices, PROFILE_OPTION, PluginDirChoices, STYLE_OPTION, StartAgentChoices, ToolLimitChoices, WebSearchChoices, chosenAgent } from "./StartAgent";
import { AppendPromptDialog, appendPromptFirstWords, takesAppendPrompt, type AppendPromptAgent } from "./AppendPromptDialog";
import { heldModes, promptPreview, useLaunchOptions } from "./launchOptions";
import { ToolLimitsDialog, claudeToolList, needsSandbox, startsSandboxed, takesToolLimits, toolLimitCount, toolLimitWords, type ToolLimitAgent } from "./ToolLimitsDialog";
import { ArtifactReviewContext, ArtifactReviewTray, wireComments, type ArtifactReview, type PendingArtifactComment } from "./ArtifactReview";
import type { ArtifactReviewDecision } from "./generated/ArtifactReviewDecision";
import type { ListSessionArtifactsResponse } from "./generated/ListSessionArtifactsResponse";
import type { SubmitArtifactReviewParams } from "./generated/SubmitArtifactReviewParams";
import type { SubmitArtifactReviewResponse } from "./generated/SubmitArtifactReviewResponse";
import { NewTabPage, type NewTabTool } from "./NewTabPage";
import { WebAppPane } from "./WebAppPane";
import { WebPagePane } from "./WebPagePane";
import { WebHistoryView } from "./WebHistoryView";
import { ClearBrowsingDataDialog } from "./ClearBrowsingDataDialog";
import { LinkOpener } from "./linkOpener";
import { useWebBrowserSettings } from "./webBrowserSettings";
import { WebDownloadsView } from "./WebDownloadsView";
import { webAppName } from "./webAppCatalog";
import { pageName } from "./webAddress";
import type { AgentEnvironment, AgentEnvironmentSetting, WebAppId, WebAppState, WebDownload, WebPageState } from "./desktopHostContract";
import { WorktreeDialog } from "./WorktreeDialog";
import { useConversationPlace } from "./conversationPlace";
import { ArchivedWorktreeNotice, MoveChoices, SessionMoveDialog, UnfinishedMoveNotice, type MoveDestination } from "./SessionMove";
import { TranscriptViewChoices } from "./TranscriptViewChoices";
import { nextTranscriptView, TranscriptViewContext, useTranscriptViews } from "./transcriptViews";
import { useSessionMoves } from "./useSessionMoves";
import { GitPanel } from "./GitPanel";
import { ConversationLoadingState } from "./ConversationLoadingState";
import { AgentHealthPanel } from "./AgentHealthPanel";
import { AgentErrorNotice } from "./AgentErrorNotice";
import { signInFinished } from "./authTerminal";
import { ComparisonPanel, comparisonSidesFromOutcomes, type ComparisonSide } from "./ComparisonPanel";
import { AGENT_CHOICE_IDS, ComposerConfigPicker, ComposerModePicker, composerConfigOptions, composerModeOptions, nonComposerConfigOptions, versionedModelName } from "./ComposerConfigPicker";
import { ULTRACODE } from "./effortScale";
import { ComposerInput } from "./ComposerInput";
import { TurnNavigator } from "./TurnNavigator";
import { appendWorkspaceReference, attachmentsFromFiles, formatAttachmentSize, mergeAttachments, type PendingAttachment } from "./attachments";
import { classifyAgentError } from "./agentErrors";
import { recoveryNotice as recoveryNoticeFor, replaceableRecoveryDetail } from "./sessionRecovery";
import { acceptDefaultMode, dangerousConfigKey, defaultModeAccepted, requiresDangerousConfigConfirmation } from "./dangerousConfig";
import type { WorkspaceReference } from "./workspaceReferences";
import { followsAfterScroll, isNearConversationBottom } from "./conversationScroll";
import { attachmentAccept } from "./attachmentAccept";
import { useDismissablePopover } from "./useDismissablePopover";
import { needsDerivedTitle, sessionTitleFromPrompt } from "./sessionTitle";
import { groupSessions, SESSION_GROUPINGS, SESSION_ORDERS, type SessionGroup, type SessionGrouping, type SessionOrder } from "./sessionGrouping";
import { findInTranscript, type TranscriptMatch } from "./transcriptSearch";
import { composerSubmit, shouldDrainQueueAfter, withQueue } from "./promptQueue";
import { followUpSubmit, useFollowUp } from "./followUp";
import { usePendingStop } from "./usePendingStop";
import { canSteerTurn } from "./turnSteering";
import { ContextControl } from "./ContextPanel";
import { useSessionContext } from "./sessionContext";
import { useFilesChangedSeq } from "./filesChanged";
import { toolKindIcon } from "./TurnTimeline";
import { latestContextUsage } from "./contextUsage";
import {
  desktopSettingsStored, effectiveTheme, readDesktopSettings, writeDesktopSettings,
  nameForAgent, presentationFor, type AgentPresentationPreference, type AppearancePreferences, type CompanionPet, type CompanionPickerId, type DesktopSettings, type SoundPreference, type ThemePreference,
} from "./desktopSettings";
import { DESKTOP_MIGRATION_COPY, uiTextFor, type Locale } from "./i18n";
import { announcementsOf, dismissedAnnouncements, rememberDismissed } from "./announcements";
import { choiceText, localizedOptions } from "./choiceText";
import { LocaleProvider, useUiText } from "./locale";
import { avatarFor, readAgentAvatars } from "./agentAvatars";
import { displayName, readUserProfile } from "./userProfile";
import type { InspectWorkspacePathsParams } from "./generated/InspectWorkspacePathsParams";
import type { InspectWorkspacePathsResponse } from "./generated/InspectWorkspacePathsResponse";
import { applyLocalBackground, readLocalBackground } from "./localBackground";
import { applySkinPalette, skinById } from "./skinPackages";
import { effectiveUiFont, uiFontStack } from "./uiFonts";
import { followDialogs, reportWindowChrome } from "./windowChrome";
import { SessionRow, type SessionRowState } from "./SessionRow";
import { ConversationTranscript } from "./ConversationTranscript";
import { NewConversation, type StartBlocker } from "./NewConversation";
import { ConversationProjectGroup, type GroupDrag } from "./ConversationProjectGroup";
import { carries, ChosenBar, draggedSessions, dragSessions, FilingChoices, FilingNotice, RemoveSectionDialog, SectionNameDialog, useSidebarOrganize } from "./SidebarOrganize";
import { DRAG_SECTION, DRAG_SESSIONS, listingPath, MAX_SECTIONS, NO_PROJECT, organizes, sectionMembers, splitBySection, type SectionGroup } from "./sidebarSections";
import type { SidebarSection } from "./generated/SidebarSection";
import { autoConnectPaused, connectionEstablished } from "./connectionPreferences";
import { interruptedMigrationHere } from "./desktopMigration";
import { attentionEvents, machineAllowances, machineApproval, phaseFromEvent, projectMachineStatus, type MachineStatus, type SessionPhase } from "./machineStatus";
import { readCompanionBehavior } from "./companionBehavior";
import { playAttentionSound } from "./attentionSound";
import { useReadMarks } from "./useReadMarks";
import { commandForKeyboardEvent, shortcutChordFromEvent, type ShortcutBindings, displayChord } from "./shortcuts";
import { insertLineBreak } from "./composerText";
import { describeAgentRescan } from "./agentRescan";
import { appendDiagnosticLine, diagnosticReport } from "./diagnostics";
import { clearRecentFiles, readRecentFiles, recentPaths, recordRecentFile, removeRecentFile } from "./recentFiles";
import { previewStaleMessage } from "./previewObservation";
import { dismissedApproval, enqueueApproval, removeSessionApprovals, shouldRenderSessionEvent, visibleSavedSessions as savedSessionsFor, type PendingApproval } from "./multiSession";
import { alreadySettled, liveConnectionsOf, onConnection, requestKeys, type RequestKeys } from "./agentdRequests";
import { onPhoneSessionsChanged, onPhoneStatus, onPhoneWorkflowStop, phoneCompleteWorkflowStop, phoneGetPendingRequests, phonePublishWorkflows } from "./phoneHost";
import type { PhoneWorkflowStop } from "./phoneContract";
import { stoppable, workflowSummaries } from "./phoneWorkflows";

import { workflowTurns } from "./workflowPresentation";
import { SequentialWorkflowDialog } from "./SequentialWorkflowDialog";
import { ReviewRequestDialog } from "./ReviewRequestDialog";
import { RewindDialog } from "./RewindDialog";
import { DirectoryProjectDialog } from "./DirectoryProjectDialog";
import { CodexTrustDialog, codexTrustRequest, type CodexTrustRequest } from "./CodexTrustDialog";
import { ConfigImportDialog, importSource, type ConfigImportAgent } from "./ConfigImportDialog";
import { MuseFeedbackDialog } from "./MuseFeedbackDialog";
import { GrokFeedbackDialog } from "./GrokFeedbackDialog";
import { MuseHealthDialog } from "./MuseHealthDialog";
import { DIRECTORY_NOT_A_PROJECT, typedDirectory } from "./conversationDirectory";
import type { ChangeConversationDirectoryParams } from "./generated/ChangeConversationDirectoryParams";
import type { ChangeConversationDirectoryResponse } from "./generated/ChangeConversationDirectoryResponse";
import { MemoriesDialog } from "./MemoriesDialog";
import { SessionMemoryDialog } from "./SessionMemoryDialog";
import { PlanDecision } from "./PlanDecision";
import { ClaudeNameChoice } from "./ClaudeNameChoice";
import type { DecideSessionPlanParams } from "./generated/DecideSessionPlanParams";
import type { DecideSessionPlanResponse } from "./generated/DecideSessionPlanResponse";
import type { SessionPlanDecision } from "./generated/SessionPlanDecision";
import { MemoryFilesDialog } from "./MemoryFilesDialog";
import { PermissionRulesDialog, type PermissionRulesTab } from "./PermissionRulesDialog";
import { ProjectDialog } from "./ProjectDialog";
import { RemoveProjectDialog } from "./RemoveProjectDialog";
import { ClaudePurgeDialog } from "./ClaudePurgeDialog";
import { SubagentsPanel } from "./SubagentsPanel";
import { ReviewLinks, ReviewPanel } from "./ReviewPanel";
import { reviewsOf, rpcFailure } from "./reviewPresentation";
import { reviewTextFor } from "./reviewText";
import { useReviews } from "./useReviews";
import type { ReviewChangedNotification } from "./generated/ReviewChangedNotification";
import type { Review } from "./generated/Review";
import type { ReviewerChoice } from "./generated/ReviewerChoice";
import { CollaborateMenu, configValue } from "./CollaborateMenu";
import { CollaborationPanel, RunChip } from "./CollaborationPanel";
import { chipRuns, isRunActive, runFolders, runKind, runRole, runSessionIds, runsInView, useCollaborationRuns } from "./collaborationRuns";
import { DiscussionView } from "./DiscussionView";
import type { CreateDiscussionParams } from "./generated/CreateDiscussionParams";
import { collaborationTextFor } from "./collaborationText";
import { PullRequestDetailView, PullRequestList } from "./PullRequests";
import { pullRequestTextFor } from "./pullRequestText";
import { relocationTextFor } from "./relocationText";
import type { RunChangedNotification } from "./generated/RunChangedNotification";
import type { RunDeletedNotification } from "./generated/RunDeletedNotification";
import { alignFanoutResults, alignSequentialResults } from "./resultAlignment";
import {
  applySequentialAgentExited,
  applySequentialTurnCompleted,
  bindPreparedPrompt,
  buildSequentialStepPrompt,
  currentSequentialStep,
  readSequentialRuns,
  resumeSequentialRun,
  sequentialPromptSource,
  stopSequentialRun,
  toSessionViews,
  writeSequentialRuns,
  type SequentialRun,
} from "./sequentialWorkflow";
import { terminalTabLabels, useTerminalTabs } from "./useTerminalTabs";
import { agentCommandDescription, agentApprovalTitle, agentNotice, approvalOptionLabel, desktopToolApproval, documentPreviewError, savedSidesBlockingDelete, sideServiceText } from "./agentdText";
import { useWorkspaceChangeCount } from "./useWorkspaceChangeCount";
import { useFullViewComposer } from "./useFullViewComposer";
import { DockTabs, ToolsToggle, dockTabId, type DockTab, type DockView } from "./WorkbenchTools";
import { usePreviewTabs, type PreviewTab } from "./usePreviewTabs";
import { useConnectionSessionRuntime } from "./useConnectionSessionRuntime";
import { usePanelLayout } from "./usePanelLayout";
import { FanoutDialog } from "./FanoutDialog";
import { useModalBehavior } from "./modalBehavior";
import { canOpenFanout } from "./fanoutEligibility";
import {
  DEFAULT_WORKBENCH_LAYOUT,
  TERMINAL_MAX_HEIGHT,
  TERMINAL_MIN_HEIGHT,
  fitRailWidths,
  keyboardRailWidth,
  railWidthBounds,
  resizeFileTree,
  resizeRailWidth,
  resizeTerminal,
  shouldAutoCollapseRightRail,
  legacyWorkbenchLayoutView,
  type WorkbenchRail,
} from "./workbenchLayout";
import {
  adoptStartedTurn,
  adoptTurn,
  appendSessionEvent,
  conversationTurnsFromEvents,
  rewoundTurnIds,
  mergeSessionEvents,
  projectRenderedTurns,
  readAllSessionEvents,
  type RenderedTurn,
  type RenderedTurnCache,
} from "./sessionHydration";

/** The Agent an import dialog brings settings into, by its name. */
const IMPORT_AGENT_NAMES: Record<ConfigImportAgent, string> = { claude: "Claude Code", muse: "Muse Code", grok: "Grok Build" };

const TerminalView = lazy(() => import("./TerminalView").then((module) => ({ default: module.TerminalView })));
const BrowserPane = lazy(async () => ({ default: (await import("./BrowserPane")).BrowserPane }));
const DEFAULT_LAYOUT_VIEW = legacyWorkbenchLayoutView(DEFAULT_WORKBENCH_LAYOUT);

type WorkbenchView = "conversation" | "compare" | "discussion";
const COMPOSER_MENU_ID = "composer-command-menu";
const FILE_MENTION_ID = "composer-file-mentions";
type ActivityView = "session" | "tools" | "logs";
type ToolCallEvent = Extract<SessionEventKind, { type: "tool_call" }>;

function RailSeparator({ rail, width, onKeyboardResize, onPointerResize }: {
  rail: WorkbenchRail;
  width: number;
  onKeyboardResize: (rail: WorkbenchRail, key: string) => void;
  onPointerResize: (rail: WorkbenchRail, clientX: number) => void;
}) {
  const { minimum, maximum } = railWidthBounds(rail);
  const text = useUiText().workbench;
  return (
    <div
      aria-label={text.resizePanel(rail)}
      aria-orientation="vertical"
      aria-valuemax={maximum}
      aria-valuemin={minimum}
      aria-valuenow={width}
      className={`rail-separator ${rail}`}
      onDoubleClick={() => onKeyboardResize(rail, "default")}
      onKeyDown={(event: ReactKeyboardEvent<HTMLDivElement>) => {
        if (["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) {
          event.preventDefault();
          onKeyboardResize(rail, event.key);
        }
      }}
      onPointerDown={(event: ReactPointerEvent<HTMLDivElement>) => {
        event.preventDefault();
        onPointerResize(rail, event.clientX);
      }}
      role="separator"
      tabIndex={0}
      title={text.resizePanelHint}
    />
  );
}

function PreviewTabs({ activeId, onClose, onMove, onSelect, tabs }: {
  activeId?: string;
  onClose: (id: string) => void;
  onMove: (sourceId: string, targetId: string) => void;
  onSelect: (tab: PreviewTab) => void;
  tabs: PreviewTab[];
}) {
  const text = useUiText().workbench;
  return (
    <div className="preview-tabs">
      {tabs.map((tab) => (
        <div className={`preview-tab ${tab.id === activeId ? "active" : ""}`} draggable key={tab.id} onDragOver={(event) => event.preventDefault()} onDragStart={(event) => event.dataTransfer.setData("text/synchord-preview-tab", tab.id)} onDrop={(event) => { event.preventDefault(); const sourceId = event.dataTransfer.getData("text/synchord-preview-tab"); if (sourceId) onMove(sourceId, tab.id); }} title={tab.path}>
          <button className="preview-tab-select" onClick={() => onSelect(tab)} type="button">
            <span className={`preview-kind ${tab.kind}`}>{tab.kind === "diff" ? "Δ" : tab.kind === "image" ? "I" : "F"}</span>
            <span>{tab.path.split("/").at(-1) ?? tab.path}</span>
            {tab.staleReason && <i aria-label={text.previewStale} className="tab-stale" title={previewStaleMessage(tab.staleReason)} />}
            {tab.loading && <i className="tab-loading" />}
          </button>
          <button aria-label={text.closeTab(tab.path)} className="preview-tab-close" onClick={() => onClose(tab.id)} title={text.closePreview} type="button">×</button>
        </div>
      ))}
    </div>
  );
}

const TERMINAL_SHELL_NAMES: Record<Exclude<TerminalProfile, "default_shell">, string> = { bash: "Bash", sh: "sh", zsh: "Zsh", fish: "Fish", powershell: "PowerShell" };

/**
 * A reason a conversation cannot go on that says it whole -- its native
 * record purged or removed, its Synchord record read-only -- shown as said
 * instead of the retired-route sentence.
 */
function readOnlyReasonSaid(reason: string): boolean {
  return reason.includes("Its saved Synchord record is read-only; it cannot be resumed or replaced.");
}

function workspaceName(path: string): string {
  return workspaceDisplayName(path);
}


/** The Agents under the names the person gave them, where they gave one. */
function aliasedAgents(list: readonly AgentDescriptor[], presentation: AgentPresentationPreference[]): AgentDescriptor[] {
  return list.map((agent) => {
    const preference = presentationFor(presentation, agent.id);
    return preference?.alias.trim() ? { ...agent, name: preference.alias.trim() } : agent;
  });
}

/**
 * The Agents whose adapters answer `session.memory.read` (the memory a
 * conversation uses; Codex since 2026-11-17; Claude Code
 * the memory files it loads). Muse Code and
 * the others answer "unsupported", so the menu does not offer them a page
 * that says so.
 */
const READS_SESSION_MEMORY: ReadonlySet<AgentKind> = new Set<AgentKind>(["codex", "claude"]);

/**
 * Fast mode on the start page, said as each Agent's conversations say it
 * (crates/agentd/src/codex_session/speed.rs, claude_session.rs), so the
 * translations are the conversation's. Codex's catalog says how much faster
 * for each model ("2x speed" for GPT-6.2-Sol on 2026-11-23), which a
 * conversation shows once it starts; before, no number is said.
 */
const START_FAST = {
  codex: "Faster responses, increased usage",
  claude: "Faster Opus output. Claude Code decides whether your plan allows it.",
} as const;

function App() {
  const desktopSettings = useRef<DesktopSettings | undefined>(undefined);
  // A desktop that has kept no settings yet: its first start on this computer
  // (read before anything is written).
  const firstStart = useRef<boolean | undefined>(undefined);
  if (firstStart.current === undefined) {
    firstStart.current = !desktopSettingsStored();
  }
  if (!desktopSettings.current) desktopSettings.current = readDesktopSettings();
  const {
    connection,
    setConnection,
    session,
    setSession,
    activeSessionIdRef,
    hydratingSessionEventsRef,
    liveSessionIds,
    setLiveSessionIds,
    liveSessionActivity,
    setLiveSessionActivity,
    turn,
    setTurn,
    conversationTurns,
    setConversationTurns,
    events,
    setEvents,
    recoveryNotice,
    setRecoveryNotice,
    configChanging,
    setConfigChanging,
    resetActive: resetActiveSessionRuntime,
    resetConnection: resetConnectionRuntime,
  } = useConnectionSessionRuntime();
  // Read by work that outlives a render, such as an Agent starting.
  const liveSessionIdsRef = useRef(liveSessionIds);
  liveSessionIdsRef.current = liveSessionIds;
  const [connectionPanelOpen, setConnectionPanelOpen] = useState(true);
  const [rescanningAgents, setRescanningAgents] = useState(false);
  const [agentRescanNotice, setAgentRescanNotice] = useState<string>();
  const [checkingAgentHealth, setCheckingAgentHealth] = useState(false);
  // The Agents whose account reading is on its way, one request each.
  const [checkingAgents, setCheckingAgents] = useState<ReadonlySet<AgentKind>>(() => new Set());
  const [agentHealth, setAgentHealth] = useState<AgentHealth[]>([]);
  const agentUpdates = useAgentUpdates(connection === "connected", (discovered, health) => {
    setAgents(discovered);
    if (health) setAgentHealth(health);
  });
  const componentsUpdating = Object.values(agentUpdates).some((update) => componentUpdateRunning(update.snapshot));
  const grokUpdate = useGrokUpdate(connection === "connected", (discovered, health) => {
    setAgents(discovered);
    if (health) setAgentHealth(health);
  });
  const [theme, setTheme] = useState<ThemePreference>(desktopSettings.current.theme);
  const [systemDark, setSystemDark] = useState(() => globalThis.matchMedia?.("(prefers-color-scheme: dark)").matches ?? true);
  const [appearance, setAppearance] = useState<AppearancePreferences>(desktopSettings.current.appearance);
  // Each conversation's transcript view: its own from its menu, else this default.
  const transcriptViews = useTranscriptViews(appearance.transcriptView);
  const [shortcuts, setShortcuts] = useState<ShortcutBindings>(desktopSettings.current.shortcuts);
  const [agentPresentation, setAgentPresentation] = useState<AgentPresentationPreference[]>(desktopSettings.current.agentPresentation);
  const [locale, setLocale] = useState<Locale>(desktopSettings.current.locale);
  const [companionVisible, setCompanionVisibleState] = useState(desktopSettings.current.companionVisible);
  const [usageToday, setUsageToday] = useState<ReadUsageTodayResponse>();
  const [companionPet, setCompanionPet] = useState<CompanionPet>(desktopSettings.current.companionPet);
  const [companionOrder, setCompanionOrder] = useState<CompanionPickerId[]>(desktopSettings.current.companionOrder);
  const [companionSize, setCompanionSize] = useState(desktopSettings.current.companionSize);
  const [sound, setSound] = useState<SoundPreference>(desktopSettings.current.sound);
  const [activeSkinId, setActiveSkinId] = useState(desktopSettings.current.activeSkinId);
  const [agentAvatars, setAgentAvatars] = useState(() => readAgentAvatars());
  const [liveSessionPhases, setLiveSessionPhases] = useState<Record<string, SessionPhase>>({});
  const machineStatusRef = useRef<MachineStatus | undefined>(undefined);
  const uiText = uiTextFor(locale);
  const reviewText = reviewTextFor(locale);
  const collabText = collaborationTextFor(locale);
  const prText = pullRequestTextFor(locale);
  const relocationText = relocationTextFor(locale);
  const [distro, setDistro] = useState(desktopSettings.current.distro);
  const [agentdPath, setAgentdPath] = useState(desktopSettings.current.agentdPath);
  const startupAttempted = useRef(false);
  const connectInflight = useRef(false);
  // Bumped by every connection: a discovery answering after its connection
  // has gone is not applied to the next one.
  const discoveryGeneration = useRef(0);
  const [wslHost, setWslHost] = useState<WslHostStatus>();
  const [wslHostLoading, setWslHostLoading] = useState(false);
  // Where a Windows desktop runs the Agents.
  const [environmentSetting, setEnvironmentSetting] = useState<AgentEnvironmentSetting>();
  const [switchingEnvironment, setSwitchingEnvironment] = useState(false);
  const switchingEnvironmentRef = useRef(false);
  // A new desktop with both WSL and the Windows service, asked before it connects.
  const [askEnvironment, setAskEnvironment] = useState(false);
  // Both services at once: each project
  // runs on its own side; what has no owner is asked of the one in front.
  const [services, setServices] = useState<AgentdServices>();
  const dualServices = Boolean(services?.dual);
  // The Agents of a side not in front, read when a conversation is about to start there.
  const [otherSideAgents, setOtherSideAgents] = useState<Record<string, AgentDescriptor[]>>({});
  // Setting this computer up for the first time: WSL's distribution is asked
  // for where there are several (a first start, or WSL chosen on one).
  const [setupFirstTime, setSetupFirstTime] = useState(() => firstStart.current === true);
  const {
    layout: panelLayout,
    reset: resetPanelLayout,
    leftRailWidth, setLeftRailWidth,
    rightRailWidth, setRightRailWidth,
    leftRailCollapsed, setLeftRailCollapsed,
    rightRailCollapsed, setRightRailCollapsed,
    fileTreeWidth, setFileTreeWidth,
    fileTreeCollapsed, setFileTreeCollapsed,
    recentFilesCollapsed, setRecentFilesCollapsed,
    terminalHeight, setTerminalHeight,
    terminalCollapsed, setTerminalCollapsed,
    fileFocusMode: fullViewMode, setFileFocusMode: setFullViewMode,
  } = usePanelLayout(desktopSettings.current.layout);
  const [rightRailForcedOpen, setRightRailForcedOpen] = useState(false);
  const [viewportWidth, setViewportWidth] = useState(() => globalThis.innerWidth || 1200);
  // The last project opened, once the service says which; none on a first run.
  const [workspacePath, setWorkspacePath] = useState("");
  // The start page's choice of no project at all: the conversation
  // runs in a folder Synchord makes for it, and names none.
  const [startProjectless, setStartProjectless] = useState(false);
  const chooseStartFolder = (path: string) => { setStartProjectless(false); setWorkspacePath(path); };
  // The start page's project folder when it is not there any more (deleted or
  // moved while still listed), found by listing it: said instead of the error an
  // Agent gives when it cannot start in it.
  const [startFolderGone, setStartFolderGone] = useState<string>();
  // The New project card, open on the side it starts with (NewProjectDialog.tsx).
  const [newProjectSide, setNewProjectSide] = useState<AgentEnvironment>();
  // The start page's side where no project says it: the one last chosen.
  const [startSideChoice, setStartSideChoice] = useState<AgentEnvironment>();
  // A new worktree for the next conversation, as last chosen for its project,
  // and the branch it starts from (the project menu).
  const [startWorktreeOn, setStartWorktreeOn] = useState(false);
  const [startBase, setStartBase] = useState<string>();
  const [startStep, setStartStep] = useState<"worktree">();
  useEffect(() => { setStartWorktreeOn(readStartWorktree(workspacePath)); setStartBase(undefined); }, [workspacePath]);
  /**
   * The start page follows the conversation in view: to its folder, or to no
   * project for one that chose none -- its own folder is Synchord's, never
   * offered as a project to start in.
   */
  const followStartFolder = (path: string, saved?: DurableSession) => {
    const listed = saved?.projectless ? listingPath(saved, durableState?.projects ?? []) : undefined;
    if (listed === NO_PROJECT) setStartProjectless(true);
    else chooseStartFolder(listed ?? path);
  };
  // A terminal needs an owner that supplies both a directory and an end. A
  // session is one; the selected workspace is the other, which is what lets a
  // terminal open before any Agent is running in it.
  const terminalWorkspacePath = workspacePath || undefined;
  const [protocolVersion, setProtocolVersion] = useState<number>();
  const [durableState, setDurableState] = useState<GetDurableStateResponse>();
  // The one-time Claude name question was just answered: say where it can be changed.
  const [claudeNameSaved, setClaudeNameSaved] = useState(false);
  const durableStateRef = useRef(durableState);
  /** Conversations the service spoke of before the list had them, each read for once. */
  const unlistedSessionsRef = useRef(new Set<string>());
  durableStateRef.current = durableState;
  const [agents, setAgents] = useState<AgentDescriptor[]>([]);
  const [nativeHistoryAgents, setNativeHistoryAgents] = useState<AgentKind[]>([]);
  // The service keeps a token ledger it can reset.
  const [usageStatsReset, setUsageStatsReset] = useState(false);
  const [nativeHistoryOffers, setNativeHistoryOffers] = useState<NativeHistoryOffer[]>([]);
  // Agents whose conversations the service lets lead a team, and the
  // teams it has reported, by lead.
  const [teamLeads, setTeamLeads] = useState<AgentKind[]>([]);
  const [teams, setTeams] = useState<Record<string, SessionTeam>>({});
  const [newConversationTeam, setNewConversationTeam] = useState<TeamSettings>(DEFAULT_TEAM);
  // The History window, open on one of its sources.
  const [historyOpen, setHistoryOpen] = useState<HistorySource>();
  const [selectedAgent, setSelectedAgent] = useState<AgentKind>(normalizeBuiltinOrder([])[0]);
  const [selectedTransport, setSelectedTransport] = useState<SessionTransport>("native");
  const [selectedModel, setSelectedModel] = useState("");
  // Antigravity's Orchestrator on 2.34.0+: the models that plan and carry out, chosen as it starts.
  const [orchestratorChoices, setOrchestratorChoices] = useState<Record<string, string>>({});
  const [selectedReasoningEffort, setSelectedReasoningEffort] = useState("");
  // Claude Code's Ultracode for a new conversation: a switch at any effort (2.1.329).
  const [selectedUltracode, setSelectedUltracode] = useState(false);
  // Words added after Claude Code's own system prompt for a new conversation, and their dialog.
  // Each Agent's own words for its next conversation: Claude Code's and Codex's.
  const [selectedAppendPrompts, setSelectedAppendPrompts] = useState<Partial<Record<AppendPromptAgent, string>>>({});
  const [appendPromptOpen, setAppendPromptOpen] = useState<AppendPromptAgent>();
  // The tools each Agent's next conversation is limited to, and the dialog that limits them: kept per
  // Agent while the start page is up, as the service refuses another Agent's fields.
  const [selectedToolLimits, setSelectedToolLimits] = useState<Partial<Record<ToolLimitAgent, SessionToolRestrictions>>>({});
  const [toolLimitsOpen, setToolLimitsOpen] = useState<ToolLimitAgent>();
  // Comments on an Antigravity conversation's documents, by conversation, waiting for its next message.
  const [artifactComments, setArtifactComments] = useState<Record<string, PendingArtifactComment[]>>({});
  const artifactCommentSerial = useRef(0);
  // Fast mode for a new Codex or Claude Code conversation, switched on before its first message.
  const [selectedFast, setSelectedFast] = useState(false);
  // Deliberately not persisted alongside preferredModel/preferredReasoningEffort:
  // a mode that switches the approval boundary off must be chosen on purpose
  // each time, not inherited from a session the user has forgotten about.
  const [selectedPermissionMode, setSelectedPermissionMode] = useState("");
  /** An approval mode a conversation could only take as a new one, carried to the start page. */
  const carriedLaunchModeRef = useRef<{ agent: AgentKind; transport: SessionTransport; mode: string } | undefined>(undefined);
  // Grok Build's web search for a new conversation; on unless turned off.
  const [selectedWebSearch, setSelectedWebSearch] = useState(true);
  /** Muse Code's Contributor switch for the next conversation; unchosen, Muse's own setting decides. */
  const [selectedMuseContributor, setSelectedMuseContributor] = useState<boolean>();
  const [selectedPluginDir, setSelectedPluginDir] = useState<string>();
  const pluginDirPicker = usePluginDirPicker({ onChange: setSelectedPluginDir, distro, agent: selectedAgent === "claude" ? "claude" : "grok" });
  const [acknowledgedLaunchMode, setAcknowledgedLaunchMode] = useState("");
  const [fanoutOpen, setFanoutOpen] = useState(false);
  const [sequentialOpen, setSequentialOpen] = useState(false);
  const [sequentialRun, setSequentialRun] = useState<SequentialRun | undefined>(() => {
    const stored = readSequentialRuns();
    return stored.runs.find((run) => run.id === stored.activeRunId);
  });
  const sequentialRunRef = useRef<SequentialRun | undefined>(sequentialRun);
  const sequentialProtocolErrorRef = useRef(new Set<string>());
  const applySequentialSessionEventRef = useRef<(event: SessionEvent) => void>(() => undefined);
  const applyTeamChangeRef = useRef<(team: SessionTeam) => void>(() => undefined);
  const preparingSequentialPromptRef = useRef<string | undefined>(undefined);
  const [prompt, setPromptState] = useState("");
  /**
   * The composer's text, updated synchronously.
   *
   * `startTurn` cannot read `prompt` from its render closure to decide whether
   * there is anything to send. `setPrompt("")` does not take effect until React
   * commits, and `turn.start` answers as soon as the turn is registered -- tens
   * of milliseconds -- so a second Enter arriving in that gap runs a closure
   * whose `prompt` is still the old text and whose in-flight flag has already
   * been released. Both guards pass and an identical turn starts.
   *
   * That is the third layer of the reported "one message, two turns": the input
   * method was one, the round trip another, and this is the render that had
   * not happened yet. A ref is the only one of the three that closes it, because
   * it is the only state a handler can trust to be current.
   */
  const promptRef = useRef("");
  const setPrompt = useCallback((value: string) => {
    promptRef.current = value;
    setPromptState(value);
  }, []);
  const [submittingSessionId, setSubmittingSessionId] = useState<string>();
  const submittingPrompt = submittingSessionId !== undefined && submittingSessionId === session?.snapshot.sessionId;
  const pendingStop = usePendingStop();
  const [selectedSkill, setSelectedSkillState] = useState<SessionSkill>();
  const selectedSkillRef = useRef<SessionSkill | undefined>(undefined);
  const setSelectedSkill = useCallback((skill: SessionSkill | undefined) => {
    selectedSkillRef.current = skill;
    setSelectedSkillState(skill);
  }, []);
  // The `/` menu: which entry the keys point at, the exact text it was closed
  // for with Escape, and a request for a picker a bare `/model` asks to open.
  const [menuActiveKey, setMenuActiveKey] = useState<string>();
  const [menuDismissedFor, setMenuDismissedFor] = useState<string>();
  // `/presets`: the ten kept prompts in the `/` menu, and the one being written.
  const [promptSlots, setPromptSlots] = useState(() => readPromptSlots());
  const [presetsOpen, setPresetsOpen] = useState(false);
  const [presetActive, setPresetActive] = useState(0);
  const [editingPreset, setEditingPreset] = useState<number>();
  // Claude Code's `/batch`, asked about before it is sent, and the answer.
  const [batchAsked, setBatchAsked] = useState<{ steer: boolean }>();
  const batchAnswered = useRef(false);
  // The caret in the composer, for an `@` mention typed there.
  const [composerCaret, setComposerCaret] = useState(0);
  const composerFieldRef = useRef<HTMLTextAreaElement | null>(null);
  const [mentionDismissedFor, setMentionDismissedFor] = useState<string>();
  const [mentionActive, setMentionActive] = useState(0);
  // Antigravity's references chosen for each conversation's next message (session.mentions.*).
  const [chosenReferences, setChosenReferences] = useState<Record<string, ChosenReference[]>>({});
  const [pickerRequest, setPickerRequest] = useState<{ target: "config" | "mode"; configId: string; serial: number }>();
  // The configuration change under way, so only its own end clears its mark.
  const configOperationRef = useRef<object | undefined>(undefined);
  const [pendingAttachments, setPendingAttachmentsState] = useState<PendingAttachment[]>([]);
  // Current for a handler that finishes after an await, like `promptRef`.
  const pendingAttachmentsRef = useRef<PendingAttachment[]>([]);
  const setPendingAttachments = useCallback((next: PendingAttachment[] | ((current: PendingAttachment[]) => PendingAttachment[])) => {
    const value = typeof next === "function" ? next(pendingAttachmentsRef.current) : next;
    pendingAttachmentsRef.current = value;
    setPendingAttachmentsState(value);
  }, []);
  // Prompts submitted while a turn was running, by session. `agentd` owns the
  // durable copy; this mirrors it so the composer can draw one without a round
  // trip, and every call that changes it returns the new queue.
  const [promptQueues, setPromptQueues] = useState<Record<string, QueuedPrompt[]>>({});
  /** A waiting message being edited in place (window.prompt throws in Electron). */
  const [editingQueued, setEditingQueued] = useState<{ id: string; text: string }>();
  const attachmentInputRef = useRef<HTMLInputElement>(null);
  const [copiedMessage, setCopiedMessage] = useState<string>();
  const userInputs = useUserInputs(connection === "connected");
  const [approvals, setApprovals] = useState<PendingApproval[]>([]);
  // Waiting on the person is said over what the conversation's turn is doing,
  // and goes with the request: an approval asked while no turn runs (an
  // Antigravity subagent's, whose parent has ended its run) leaves the
  // conversation ready once answered, not running for good.
  const interactionActivity = useMemo(() => ({
    ...liveSessionActivity,
    ...Object.fromEntries([...approvals, ...userInputs.queue].map((p) => [p.request.sessionId, "waiting_approval" as const])),
  }), [approvals, liveSessionActivity, userInputs.queue]);
  const approvalsRef = useRef<PendingApproval[]>([]);
  const [respondingApproval, setRespondingApproval] = useState<PendingApproval["rpcId"]>();
  /** The person's words for the shown approval's feedback option. */
  const [approvalFeedback, setApprovalFeedback] = useState("");
  /** An approval or a question from the service: as it arrives, or as the
   *  host still holds it after this window reloaded or reconnected. */
  const receiveRequestRef = useRef<(request: AgentdRequestEvent) => void>(() => undefined);
  receiveRequestRef.current = (request) => {
    if (request.method === "input.request") {
      userInputs.enqueue(request);
      return;
    }
    if (request.method === "approval.request") {
      const pending: PendingApproval = { rpcId: request.id, request: request.params as PendingApproval["request"], ...requestKeys(request) };
      approvalsRef.current = enqueueApproval(approvalsRef.current, pending, liveConnectionsOf(request));
      setApprovals(approvalsRef.current);
    }
  };
  // The requests the host still holds, once this window is connected: after
  // a reload or a reconnect a paired phone may be shown some this window
  // never received, and those of an earlier connection are gone. Declared after `useUserInputs`, whose own effect empties
  // its queue when the connection changes, so this runs after it.
  useEffect(() => {
    if (connection !== "connected") return;
    let current = true;
    void phoneGetPendingRequests().then(({ connectionId, requests }) => {
      if (!current) return;
      const live = onConnection(approvalsRef.current, connectionId);
      if (live !== approvalsRef.current) {
        approvalsRef.current = live;
        setApprovals(live);
      }
      // Each read again as of the whole generation: one side's must not drop the other's.
      for (const request of requests) receiveRequestRef.current(connectionId ? { ...request, liveConnections: connectionId } : request);
    }, () => undefined); // no desktop host, or one that keeps none
    return () => { current = false; };
  }, [connection]);
  const [error, setError] = useState<string>();
  const reportError = useCallback((value: unknown) => {
    setError(value instanceof Error ? value.message : String(value));
  }, []);
  // The side not in front, for the pages that show one side at a time.
  const sidesNow = serviceSidesOf(services);
  const backSide = useOtherSide(services, connection === "connected", Boolean(sidesNow.other?.serviceId && otherSideAgents[sidesNow.other.serviceId]),
    (serviceId, listed) => setOtherSideAgents((known) => ({ ...known, [serviceId]: listed })), reportError);
  // Read by the service's notifications, which are listened to once.
  const cardsRef = useRef({ services, keepOther: backSide.keepHealth });
  cardsRef.current = { services, keepOther: backSide.keepHealth };
  // A component update on either side holds what would restart a service.
  const anyComponentUpdating = componentsUpdating || backSide.updating;
  // What a deletion left behind though it succeeded (`session.delete`'s
  // warnings): said once each, however many deletions a batch made, and
  // never as the deletion's failure.
  const [deletionWarnings, setDeletionWarnings] = useState<string[]>([]);
  const reviews = useReviews(connection === "connected");
  const runs = useCollaborationRuns(connection === "connected");
  // agentd's words about saved side chats, in the reader's language.
  const reportSideError = useCallback((value: unknown) => {
    setError(sideServiceText(locale, value instanceof Error ? value.message : String(value)));
  }, [locale]);
  const sideConversations = useSideConversations({ connected: connection === "connected", onError: reportSideError });
  // The side chats kept with the conversation in view (`session.side.list`),
  // `pending` while a side just put away is not yet in the list read.
  const [savedSides, setSavedSides] = useState<{ parent: string; sides: DurableSession[]; warnings: string[]; failed?: boolean; pending?: boolean }>();
  const [sideBusy, setSideBusy] = useState<{ sideSessionId: string; doing: "open" | "delete" }>();
  const sideParentIdRef = useRef<string | undefined>(undefined);
  const applySideEventRef = useRef(sideConversations.apply);
  applySideEventRef.current = sideConversations.apply;
  const persistSequentialRun = useCallback((next: SequentialRun | undefined) => {
    sequentialRunRef.current = next;
    setSequentialRun(next);
    const stored = readSequentialRuns();
    const runs = next
      ? [next, ...stored.runs.filter((run) => run.id !== next.id)].slice(0, 32)
      : stored.runs;
    writeSequentialRuns(runs, next?.id);
  }, []);
  // What a paired phone is told of the runs kept here: at
  // startup and after each one is saved. Without it the phone says workflows
  // are unavailable rather than that there are none.
  const publishWorkflowsRef = useRef<() => void>(() => undefined);
  publishWorkflowsRef.current = () => {
    void phonePublishWorkflows(workflowSummaries(readSequentialRuns().runs, sequentialRunRef.current?.id)).catch(() => undefined);
  };
  useEffect(() => publishWorkflowsRef.current(), [sequentialRun]);
  /** A step being sent: a stop from a phone waits for it, to stop the turn
   *  it starts rather than miss it. */
  const sequentialSendRef = useRef<Promise<unknown>>(Promise.resolve());
  const phoneSessionsChangedRef = useRef<(event: { sessionId: string; deleted: boolean }) => void>(() => undefined);
  const stopWorkflowForPhoneRef = useRef<(stop: PhoneWorkflowStop) => Promise<void>>(async () => undefined);
  stopWorkflowForPhoneRef.current = async ({ requestId, runId }) => {
    let accepted = false;
    try {
      // A step being sent settles first, and its turn is recorded with the
      // run, before this reads it; none is sent between that and the stop.
      let sent: Promise<unknown>;
      do {
        sent = sequentialSendRef.current;
        await sent.catch(() => undefined);
        await new Promise((settle) => setTimeout(settle, 0));
      } while (sent !== sequentialSendRef.current);
      const run = sequentialRunRef.current;
      if (run?.id === runId && stoppable(run, run.id)) {
        const step = run.steps[run.currentStepIndex];
        const turn = step?.status === "running" && step.turnId ? { sessionId: step.sessionId, turnId: step.turnId } : undefined;
        // Stopped, saved and shown first, so no further step can be sent --
        // not even from a dialog that has not yet drawn the stop.
        flushSync(() => persistSequentialRun(stopSequentialRun(run)));
        // Then only the turn this run started is asked to stop. One that is
        // no longer its conversation's has ended already, which is as good.
        if (turn) await callAgentd<CancelTurnResponse>("turn.cancel", turn satisfies CancelTurnParams);
        accepted = true;
      }
    } catch {
      accepted = false; // saved as stopped, but its turn may still be running
    }
    await phoneCompleteWorkflowStop({ requestId, accepted }).catch(() => undefined);
  };
  useEffect(() => {
    const stops: Array<() => void> = [];
    let disposed = false;
    const keep = (unlisten: () => void) => {
      if (disposed) unlisten();
      else stops.push(unlisten);
    };
    void onPhoneWorkflowStop((event) => void stopWorkflowForPhoneRef.current(event)).then(keep, () => undefined);
    void onPhoneSessionsChanged((event) => phoneSessionsChangedRef.current(event)).then(keep, () => undefined);
    // The host forgets what it was told while phone access is off, and is
    // told again when it comes back on.
    let listening: boolean | undefined;
    void onPhoneStatus((status) => {
      if (status.listening && listening === false) publishWorkflowsRef.current();
      listening = status.listening;
    }).then(keep, () => undefined);
    return () => {
      disposed = true;
      for (const stop of stops) stop();
    };
  }, []);
  applySequentialSessionEventRef.current = (event) => {
    const run = sequentialRunRef.current;
    if (!run) return;
    if (event.event.type === "protocol_error" && event.turnId) {
      sequentialProtocolErrorRef.current.add(`${event.sessionId}:${event.turnId}`);
      return;
    }
    if (event.event.type === "turn_completed" && event.turnId) {
      const next = applySequentialTurnCompleted(
        run,
        event.sessionId,
        event.turnId,
        event.event.status,
        sequentialProtocolErrorRef.current.has(`${event.sessionId}:${event.turnId}`),
      );
      if (next !== run) persistSequentialRun(next);
      return;
    }
    if (event.event.type === "agent_exited") {
      const next = applySequentialAgentExited(run, event.sessionId);
      if (next !== run) persistSequentialRun(next);
    }
  };
  const [stderr, setStderr] = useState<string[]>([]);
  const [recentFileState, setRecentFileState] = useState(() => readRecentFiles());
  const [view, setView] = useState<WorkbenchView>("conversation");
  // The discussion held in the middle while `view` is "discussion".
  const [discussionRunId, setDiscussionRunId] = useState<string>();
  const [dockView, setDockView] = useState<DockView>();
  // The panel's tabs, left to right. Kept across conversations, like a
  // browser's: a tool tab shows the conversation in view.
  // The panel opens on its first page: files and
  // changes are a tile away there, as every other tool is.
  const [openTabs, setOpenTabs] = useState<DockView[]>(["new"]);
  const [activityView, setActivityView] = useState<ActivityView>("session");
  const [comparison, setComparison] = useState<{ sides: ComparisonSide[]; subtitle?: string; title?: string }>();
  const {
    tabs: previewTabs,
    activeId: activePreviewTabId,
    activeTab: activePreviewTab,
    reset: resetPreviewTabs,
    start: startPreviewSession,
    restore: restorePreviewTabs,
    openFile: openWorkspaceFile,
    openDiff: openGitDiff,
    select: selectPreviewTab,
    reload: reloadActivePreview,
    loadWindow: loadPreviewWindow,
    selectSheet: selectPreviewSheet,
    close: closePreviewTab,
    reorder: reorderPreviewTabs,
    markDiffsStale,
  } = usePreviewTabs({
    connected: connection === "connected",
    sessionId: session?.snapshot.sessionId,
    visible: dockView === "files",
    onError: reportError,
    onOpen: () => {
      openDock("files");
      // A narrow dock cannot give both the tree and the file readable widths.
      // Keep the tree available from its button and in the expanded workspace.
      if (!fullViewMode && fittedRailWidths.rightWidth < 640) setFileTreeCollapsed(true);
    },
    onEmpty: () => setFileTreeCollapsed(false),
    onRecordRecent: (sessionId, path) => setRecentFileState((current) => recordRecentFile(current, sessionId, path)),
  });
  const [terminalLaunchChoice, setTerminalLaunchChoice] = useState<TerminalProfile>("default_shell");
  // On Windows itself the service starts PowerShell by default; the Unix
  // shells are not there to start.
  // With both services running, a terminal runs on its conversation's or
  // folder's side, as written; with one, where the Agents run.
  const terminalSide = dualServices ? pathSide(session?.snapshot.workspacePath ?? terminalWorkspacePath) : undefined;
  const terminalOnWindows = terminalSide ? terminalSide === "windows" : Boolean(environmentSetting?.available && environmentSetting.chosen === "windows");
  const terminalShells: TerminalProfile[] = terminalOnWindows
    ? ["default_shell", "powershell"] : ["default_shell", "bash", "sh", "zsh", "fish", "powershell"];
  const { tabs: terminalTabs, activeId: activeTerminalTabId, splitId: splitTerminalTabId, setActiveId: setActiveTerminalTabId, setSplitId: setSplitTerminalTabId, add: addTerminalTab, close: closeTerminalTab, rename: renameTerminalTab, reset: resetTerminalTabs } = useTerminalTabs(session?.snapshot.sessionId ?? terminalWorkspacePath, () => setTerminalCollapsed(true), () => setTerminalCollapsed(false));
  const terminalTitles = terminalTabLabels(terminalTabs, uiText.terminal.untitled);
  const [showConversationJump, setShowConversationJump] = useState(false);
  const [activeVisibleTurnId, setActiveVisibleTurnId] = useState<string>();
  // A review being asked for (stage 5), with the existing reviewer chosen
  // from a conversation's menu, or another round of a review.
  const [reviewRequest, setReviewRequest] = useState<{ reviewerId?: string; nextOf?: Review }>();
  // The message `/rewind` or its button goes back to before, while its dialog is open.
  const [rewindTurnId, setRewindTurnId] = useState<string>();
  /** `/cd` to a folder of no project, until the person says whether to add it as one. */
  const [directoryAsk, setDirectoryAsk] = useState<{ sessionId: string; path: string }>();
  // Codex's question for a folder of undecided trust, with the launch it answers (round 11's F8).
  const [codexTrustAsk, setCodexTrustAsk] = useState<CodexTrustRequest & { prompt: string; acknowledged: string }>();
  /** Another Agent's settings being brought into this conversation's Agent, from the source named or yet to be chosen. */
  const [configImportFor, setConfigImportFor] = useState<{ sessionId: string; agent: ConfigImportAgent; source?: string }>();
  /** Muse Code's health, read only, for this conversation. */
  const [museHealthFor, setMuseHealthFor] = useState<string>();
  /** Muse Code's feedback being written for this conversation, with the words typed after `/feedback`. */
  const [museFeedbackFor, setMuseFeedbackFor] = useState<{ sessionId: string; note: string }>();
  const [grokFeedbackFor, setGrokFeedbackFor] = useState<{ sessionId: string; text: string }>();
  /** How often the Agent said its skills changed (`skills_changed`). */
  const [skillsChanges, setSkillsChanges] = useState(0);
  /** The conversation whose Codex memory settings are open (C7). */
  const [memoriesFor, setMemoriesFor] = useState<string>();
  // A finished plan's decision under way, and one that did not start (with the conversations it may have made).
  const [planDeciding, setPlanDeciding] = useState<{ sessionId: string; decision: SessionPlanDecision }>();
  const [planFailure, setPlanFailure] = useState<{ sessionId: string; message: string; made: string[] }>();
  // The memory a running conversation uses, from its sidebar menu.
  const [memoryFor, setMemoryFor] = useState<{ sessionId: string; agentName: string }>();
  const [experimentalFor, setExperimentalFor] = useState<string>();
  const [privacyFor, setPrivacyFor] = useState<string>();
  const [agentSettingsFor, setAgentSettingsFor] = useState<string>();
  // `/config key=value` opens Claude Code's settings at that key.
  const [agentSettingsQuery, setAgentSettingsQuery] = useState("");
  // Muse's contributor mode, Muse's own setting (`/settings`) or the mode a
  // conversation's host was held to: read when a live Muse conversation is
  // shown, so its model says which version runs. Kept with the conversation
  // it was read for: two of them can differ.
  const [museContributor, setMuseContributor] = useState<{ sessionId: string; on: boolean | undefined }>();
  const museContributorReadAt = useRef<{ sessionId?: string; at: number }>({ at: 0 });
  const [importFor, setImportFor] = useState<string>();
  /** The conversation whose Agent's permission rules are open, on which tab. */
  const [permissionsFor, setPermissionsFor] = useState<string>();
  const [permissionsStart, setPermissionsStart] = useState<{ tab: PermissionRulesTab; folder: string }>({ tab: "rules", folder: "" });
  /** The conversation whose Agent's instruction files are open (`/memory`). */
  const [memoryFilesFor, setMemoryFilesFor] = useState<string>();
  /**
   * Opened from Settings → Agent, with no conversation: an Agent's permission
   * rules for a project, and the other pages its commands open, read for the
   * Agent itself (`agent.*`) in the project chosen there.
   */
  const [rulesFromSettings, setRulesFromSettings] = useState<{ agent: AgentKind; workspacePath: string }>();
  const [fromAgentPage, setFromAgentPage] = useState<{ open: AgentPageOpen; page: AgentPageTarget }>();
  /** A project with conversations whose removal is being confirmed. */
  const [projectRemoval, setProjectRemoval] = useState<string>();
  /** The project whose name and folders are being edited, by its folder. */
  const [projectEditing, setProjectEditing] = useState<string>();
  /** The web pages open in the panel, for their tabs' names. */
  const [pageStates, setPageStates] = useState<Record<string, WebPageState>>({});
  const [clearingBrowsingData, setClearingBrowsingData] = useState(false);
  /** A card of Settings to bring into view as it opens (the browser's, from a page's menu). */
  const [settingsCard, setSettingsCard] = useState<string>();
  const browserSettings = useWebBrowserSettings();
  /** What the pages downloaded, newest first. */
  const [downloads, setDownloads] = useState<WebDownload[]>([]);
  /** Pages of the user's own lent to a conversation's Agent, by page. */
  const [lentPages, setLentPages] = useState<Record<string, { sessionId: string; agentName: string; origin: string; suspended: boolean }>>({});
  useEffect(() => { if (connection !== "connected") setReviewRequest(undefined); }, [connection]);
  const [newConversationOpen, setNewConversationOpen] = useState(false);
  const [newConversationPrompt, setNewConversationPrompt] = useState("");
  const [refreshingModels, setRefreshingModels] = useState(false);
  const creatingSessionRef = useRef(false);
  const firstTurnRef = useRef<string | undefined>(undefined);
  const sessionDraftsRef = useRef(new Map<string, { prompt: string; attachments: PendingAttachment[]; skill?: SessionSkill }>());
  const [agentSettingsOpen, setAgentSettingsOpen] = useState(false);
  // Settings opens on the first entry of its nav wherever it is opened plainly
  // (the menu, the shortcut); a way in that is about one thing opens that.
  const [settingsSection, setSettingsSection] = useState<SettingsSection>(SETTINGS_SECTIONS[0]);
  // The user as they want to be shown, and their computer account's name
  // until they set one of their own.
  const [userProfile, setUserProfile] = useState(() => readUserProfile());
  const [systemName, setSystemName] = useState<string | null>(null);
  useEffect(() => { void systemUserName().then(setSystemName); }, []);
  // The notification area icon's menu and the right-click menu on text, in the reader's language.
  useEffect(() => {
    void setWindowBehavior({ trayLabels: { open: uiText.companion.menuOpen, quit: uiText.customization.trayQuit }, editLabels: uiText.editMenu }).catch(() => undefined);
  }, [uiText]);
  const userName = displayName(userProfile, systemName);
  const [agentPage, setAgentPage] = useState<AgentPage>();
  // With both running, the side those pages show; the other is a click away on the page.
  const [agentPageSide, setAgentPageSide] = useState<AgentEnvironment>();
  const [usageStatsOpen, setUsageStatsOpen] = useState(false);
  // The leads whose heads are unfolded in the sidebar.
  const [expandedLeads, setExpandedLeads] = useState<ReadonlySet<string>>(() => new Set());
  const [toolsExtensionsOpen, setToolsExtensionsOpen] = useState(false);
  // Opened from an Agent's settings page: on that Agent's tab, for the project chosen there.
  const [toolsExtensionsFrom, setToolsExtensionsFrom] = useState<{ agent: AgentKind; workspacePath?: string }>();
  const [creatingSession, setCreatingSession] = useState(false);
  const [sessionStartError, setSessionStartError] = useState<{ message: string; actionable: ReturnType<typeof classifyAgentError> }>();
  const [sessionQuery, setSessionQuery] = useState("");
  const [sessionGrouping, setSessionGrouping] = useState<SessionGrouping>("workspace");
  const [sessionOrder, setSessionOrder] = useState<SessionOrder>("recency");
  const [sessionViewOpen, setSessionViewOpen] = useState(false);
  /**
   * Transcript hits for the current query, by session id.
   *
   * Read lazily and only while a query is present: the transcripts live in the
   * durable store, and loading every session's events to render a sidebar would
   * be a large read for a list nobody is searching most of the time.
   */
  const [transcriptHits, setTranscriptHits] = useState<Record<string, TranscriptMatch[]>>({});
  const sessionViewRef = useRef<HTMLDivElement>(null);
  useDismissablePopover(sessionViewRef, sessionViewOpen, useCallback(() => setSessionViewOpen(false), []));
  const [showArchived, setShowArchived] = useState(false);
  const [sessionMenuId, setSessionMenuId] = useState<string>();
  // The sidebar's own sections and filing: the row menu's place pickers,
  // a section's name being given, one being removed, and where a drag would land.
  const [sessionMenuPanel, setSessionMenuPanel] = useState<"section" | "project" | "place" | "view">();
  useEffect(() => setSessionMenuPanel(undefined), [sessionMenuId]);
  const [sectionDialog, setSectionDialog] = useState<{ section?: SidebarSection; file?: string[] }>();
  const [removingSection, setRemovingSection] = useState<SidebarSection>();
  const [dropAt, setDropAt] = useState<string>();
  // A message sent while the Agent works queues by default; its own "Send now" steers.
  const [followUp] = useFollowUp();
  const organize = useSidebarOrganize(durableState, setDurableState, reportError);
  // Scheduled tasks: the page from the Synchord menu, and the editor from a conversation's menu.
  const [scheduledOpen, setScheduledOpen] = useState(false);
  const [scheduleFor, setScheduleFor] = useState<ScheduleConversation>();
  const [sessionMenuAt, setSessionMenuAt] = useState<{ right: number; top?: number; bottom?: number }>({ right: 0 });
  const [openingSessionId, setOpeningSessionId] = useState<string>();
  const [sessionDialog, setSessionDialog] = useState<{ mode: "rename" | "delete"; session: DurableSession; title: string }>();
  // A session/load failure that the user can answer, held until they do.
  // `detail` is the Agent's own account, kept verbatim so the dialog never has
  // to paraphrase a native diagnostic.
  const [worktreeDialogOpen, setWorktreeDialogOpen] = useState(false);
  // The folder whose Claude Code local data is being purged, from its project's dialog.
  const [claudePurgeFolder, setClaudePurgeFolder] = useState<string>();
  // Where the conversation in view is being moved to, while its review is open,
  // and a count that has its place read again after a move, an archive or a restore.
  const [moveDestination, setMoveDestination] = useState<MoveDestination>();
  const [placeRefresh, setPlaceRefresh] = useState(0);
  // The pull request open in the panel's tab (none: the list), and who gh is signed in as.
  const [pullRequestNumber, setPullRequestNumber] = useState<number>();
  const [pullRequestViewer, setPullRequestViewer] = useState<string>();
  const [recoveryChoice, setRecoveryChoice] = useState<{ session: DurableSession; detail: string }>();
  function dismissRecoveryChoice() {
    // Cancelling leaves the workbench on an empty conversation view, because
    // the open was already rolled back before the dialog appeared. Without a
    // notice that reads as nothing having happened, so say why -- the classifier
    // now names the choice rather than leaving deletion as the only move.
    if (recoveryChoice) setError(recoveryChoice.detail);
    setRecoveryChoice(undefined);
  }
  const [replacingRecovery, setReplacingRecovery] = useState(false);
  // At the start, `launch` holds what was being sent, so confirming starts the
  // conversation with it rather than leaving Send to be pressed again.
  const [dangerousConfig, setDangerousConfig] = useState<{ configId: string; value: SessionConfigValue; launch?: { prompt: string; standing?: boolean } }>();
  const [dangerousConfigAcknowledged, setDangerousConfigAcknowledged] = useState(false);
  // `serviceId`: a sign-in on the side not in front, run by its own service.
  const [authTerminal, setAuthTerminal] = useState<{ agent: AgentKind; action: AgentAuthAction; name: string; exited: boolean; exitCode?: number; signedInBefore: boolean; serviceId?: string }>();
  const approvalDialogRef = useModalBehavior(Boolean(approvals[0]), () => { if (respondingApproval === undefined) void answerApproval(); }, approvals[0]?.request.approvalId);
  const sessionDialogRef = useModalBehavior(Boolean(sessionDialog), () => setSessionDialog(undefined));
  const recoveryChoiceDialogRef = useModalBehavior(Boolean(recoveryChoice), () => { if (!replacingRecovery) dismissRecoveryChoice(); });
  const dangerousConfigDialogRef = useModalBehavior(Boolean(dangerousConfig), () => setDangerousConfig(undefined));
  const authTerminalDialogRef = useModalBehavior(Boolean(authTerminal), closeAgentAuth);
  const conversationScrollRef = useRef<HTMLDivElement>(null);
  const conversationScrollTopRef = useRef(0);
  const followConversationRef = useRef(true);
  const railResizeCleanupRef = useRef<(() => void) | undefined>(undefined);
  const fileTreeResizeCleanupRef = useRef<(() => void) | undefined>(undefined);
  const terminalResizeCleanupRef = useRef<(() => void) | undefined>(undefined);
  const shortcutHandlerRef = useRef<(event: KeyboardEvent) => void>(() => undefined);
  /** The panel's actions, for listeners registered once. */
  const panelRef = useRef({ open: (_view: DockView) => undefined as void, offer: (_view: DockView) => undefined as void, toggleFullView: () => undefined as void });
  /** A `turn.start` is in flight. See `startTurn`. */
  const startingTurnRef = useRef(false);
  // Turns whose end has been heard: one that ends at once (a command
  // Synchord answers, a Claude Code /loop it schedules) can end before its
  // `turn.start` answer arrives, and was then drawn running for good, the
  // composer queuing every message.
  const endedTurnsRef = useRef<string[]>([]);
  /** Agents starting for conversations opened from their record. */
  const startingAgentsRef = useRef(new Map<string, Promise<boolean>>());
  /** Conversations whose Agent failed to start on typing: sending retries. */
  const warmFailedRef = useRef(new Set<string>());
  const [startingAgentSessionId, setStartingAgentSessionId] = useState<string>();
  const showNewConversation = !session || newConversationOpen;
  // Find in the conversation: open from Ctrl+F, asked again by each press.
  const [findOpen, setFindOpen] = useState(false);
  const [findRequest, setFindRequest] = useState(0);
  useEffect(() => { setFindOpen(false); }, [session?.snapshot.sessionId]);
  const conversationInView = connection === "connected" && view === "conversation" && !showNewConversation ? session?.snapshot.sessionId : undefined;
  // The conversation in view keeps its Agent process; the others give theirs
  // up after ten idle minutes, and start again when used.
  useEffect(() => {
    if (connection !== "connected") return;
    const params: FocusSessionParams = conversationInView ? { sessionId: conversationInView } : {};
    void callAgentd("session.focus", params).catch(() => undefined);
  }, [connection, conversationInView]);
  // The full view: the panel over the whole workbench, the conversation
  // its first tab. A panel tab chosen there is chosen for the conversation in
  // view; opening another, or the page for a new one, shows that on its tab.
  // Beside the panel the conversation is always in view and this means nothing.
  const shownConversation = `${view}:${showNewConversation ? "new" : session?.snapshot.sessionId ?? ""}`;
  // The conversation's context card (session.context): pushed as it changes, read when opened.
  const sessionContext = useSessionContext(session && !showNewConversation ? session.snapshot.sessionId : undefined, connection === "connected");
  const [panelTabChosenFor, setPanelTabChosenFor] = useState<string>();
  const conversationTab = panelTabChosenFor !== shownConversation;
  const fullViewActive = fullViewMode && Boolean(dockView);
  const fullViewPanel = fullViewActive && !conversationTab;
  // What of the conversation stays over a panel tab: the composer, or the
  // notice that stands in for it.
  const [bottomOfConversation, setBottomOfConversation] = useState<HTMLElement | null>(null);
  useFullViewComposer(bottomOfConversation, fullViewPanel);
  const compactRightRail = shouldAutoCollapseRightRail(viewportWidth) && !rightRailForcedOpen;
  const effectiveRightRailCollapsed = !fullViewActive && (rightRailCollapsed || compactRightRail || !dockView);
  const resolvedTheme = effectiveTheme(theme, systemDark);
  const fittedRailWidths = fitRailWidths(
    viewportWidth,
    leftRailWidth,
    rightRailWidth,
    !leftRailCollapsed,
    !effectiveRightRailCollapsed,
  );

  const resetActiveSessionPresentation = useCallback(() => {
    setComparison(undefined);
    setShowConversationJump(false);
    setActiveVisibleTurnId(undefined);
    setView("conversation");
    setDockView(undefined);
    resetPreviewTabs();
    resetTerminalTabs();
  }, [resetPreviewTabs, resetTerminalTabs]);

  const resetActiveSessionView = useCallback(() => {
    setSelectedSkill(undefined);
    resetActiveSessionRuntime();
    resetActiveSessionPresentation();
  }, [resetActiveSessionPresentation, resetActiveSessionRuntime, setSelectedSkill]);

  const resetDisconnectedSessionView = useCallback(() => {
    resetConnectionRuntime();
    resetActiveSessionPresentation();
  }, [resetActiveSessionPresentation, resetConnectionRuntime]);

  async function copyMessage(key: string, content: string) {
    if (!content) return;
    try {
      await navigator.clipboard.writeText(content);
      setCopiedMessage(key);
      globalThis.setTimeout(() => setCopiedMessage((current) => current === key ? undefined : current), 1_500);
    } catch (cause) {
      reportError(cause);
    }
  }

  const workbenchStyle = {
    "--left-rail-width": `${fittedRailWidths.leftWidth}px`,
    "--right-rail-width": `${fittedRailWidths.rightWidth}px`,
    "--file-tree-width": `${fileTreeWidth}px`,
    "--terminal-height": `${terminalHeight}px`,
  } as CSSProperties;

  // The page's language follows the setting, Japanese included, so the fonts
  // and the CSS that reads `:lang()` match what is shown.
  useEffect(() => { document.documentElement.lang = locale; }, [locale]);
  // Windows' three buttons dim with the page under a dialog's veil.
  useEffect(() => followDialogs(), []);

  useEffect(() => {
    document.documentElement.dataset.theme = resolvedTheme;
    document.documentElement.dataset.motion = appearance.motion;
    document.documentElement.dataset.pointerCursor = String(appearance.pointerCursor);
    document.documentElement.dataset.diffStyle = appearance.diffStyle;
    document.documentElement.style.setProperty("--ui-font-size", `${appearance.uiFontSize}px`);
    document.documentElement.style.setProperty("--code-font-size", `${appearance.codeFontSize}px`);
    document.documentElement.style.setProperty("--font-ui", uiFontStack(effectiveUiFont(appearance.uiFontFamily, locale), appearance.uiFontCustom, locale));
    document.documentElement.style.setProperty("--font-code", appearance.codeFontFamily === "cascadia" ? '"Cascadia Code", Consolas, monospace' : appearance.codeFontFamily === "consolas" ? 'Consolas, "Liberation Mono", monospace' : '"SFMono-Regular", "Cascadia Code", Consolas, monospace');
    applySkinPalette(skinById(activeSkinId).palettes[resolvedTheme]);
    reportWindowChrome(skinById(activeSkinId).palettes[resolvedTheme]);
    const background = readLocalBackground();
    applyLocalBackground(background);
    document.body.dataset.hasBackground = background ? "true" : "false";
    try {
      writeDesktopSettings({
        schemaVersion: 11,
        theme,
        distro,
        agentdPath,
        layout: panelLayout,
        appearance,
        shortcuts,
        agentPresentation,
        locale,
        companionVisible,
        companionPet,
        companionOrder,
        companionSize,
        sound,
        activeSkinId,
      });
    } catch {
      // Bootstrap persistence is best-effort in restricted WebView environments.
    }
  }, [activeSkinId, agentPresentation, agentdPath, appearance, companionOrder, companionPet, companionSize, companionVisible, distro, locale, panelLayout, resolvedTheme, shortcuts, sound, theme]);

  const hostProbeGeneration = useRef(0);
  const refreshWslHost = useCallback(async (nextDistro?: string, nextAgentdPath?: string): Promise<WslHostStatus | undefined> => {
    const distroValue = (nextDistro ?? distro).trim();
    const pathValue = (nextAgentdPath ?? agentdPath).trim();
    const generation = ++hostProbeGeneration.current;
    setWslHostLoading(true);
    try {
      const status = await probeWslHost({ distro: distroValue || undefined, agentdPath: pathValue });
      if (generation === hostProbeGeneration.current) setWslHost(status);
      return status;
    } catch (cause) {
      if (generation !== hostProbeGeneration.current) return undefined;
      setWslHost({
        hostKind: "wsl", presence: "probeFailed",
        distros: [],
        selectedDistroFound: false,
        agentd: { status: "unprobed" },
        embedded: { available: false, version: "", matchesInstalled: false },
        detail: connectFailureMessage(cause, (text) => serviceMessage(locale, text)),
      });
      return undefined;
    } finally {
      if (generation === hostProbeGeneration.current) setWslHostLoading(false);
    }
  }, [agentdPath, distro]);

  useEffect(() => {
    // One cold-start attempt with the saved settings. The flag is set
    // synchronously so a remount cannot start a second agentd, and neither
    // failure nor a later manual Disconnect re-arms it. Migration protection
    // still wins: a paused import stays manual, and an interrupted import is
    // reported instead of connected over.
    if (startupAttempted.current) return;
    startupAttempted.current = true;
    void startUp();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /**
   * Where the Agents run is settled first: a
   * desktop that ran before the choice existed goes on in WSL, a new one is
   * asked. The host is then probed once with the saved connection defaults
   * (later probes are explicit) and the service started, as before.
   */
  async function startUp() {
    const environment = await settleAgentEnvironment();
    const probed = refreshWslHost();
    if (autoConnectPaused()) return;
    if (interruptedMigrationHere()) {
      setError(DESKTOP_MIGRATION_COPY[locale].interrupted);
      return;
    }
    if (environment.available && environment.chosen === "ask") {
      // Both there: the person chooses. No WSL to work in:
      // the Agents run on Windows; without the Windows service, in WSL as
      // they always did, with WSL's own setup.
      const status = await probed;
      if (environment.windowsService && wslUsable(status)) { setAskEnvironment(true); return; }
      void switchAgentEnvironment(environment.windowsService ? "windows" : "wsl", true);
      return;
    }
    // A first start asks before it connects where there is something to ask
    // (several distributions, or no WSL yet); a desktop that has run before
    // connects as it always has.
    if (firstStart.current && environment.chosen !== "windows") {
      void probed.then((status) => { if (!setupStep(status, distro, true)) void connect(true); });
      return;
    }
    void connect(true);
  }

  /** The saved choice of where the Agents run, settled once for a desktop that has none. */
  async function settleAgentEnvironment(): Promise<AgentEnvironmentSetting> {
    let setting = await agentEnvironment();
    if (setting.available && setting.chosen === undefined) {
      setting = await setAgentEnvironment(firstStart.current ? "ask" : "wsl").catch(() => setting);
    }
    setEnvironmentSetting(setting);
    return setting;
  }

  /**
   * Run the Agents on Windows or in WSL from now on: the running service
   * stops (its live Agents with it, once the person agrees), the choice is
   * saved and the service starts on the other side. `settingUp`: a new
   * desktop's first choice, asked nothing and treated as a first start.
   */
  /** `asked`: the drawer or Settings has already said what switching stops, and the person went on. */
  async function switchAgentEnvironment(next: AgentEnvironment, settingUp = false, asked = false) {
    if (switchingEnvironmentRef.current) return;
    if (updateRunning(grokUpdate.snapshot) || anyComponentUpdating) { setError(uiText.grokUpdate.wait); return; }
    // With both running there is no side to switch to: each runs its own
    // projects, and no side is the default.
    if (dualServices && connection === "connected") return;
    if (!settingUp && !asked && liveSessionIds.size > 0 && !globalThis.confirm(uiText.connection.switchConfirm(liveSessionIds.size))) return;
    switchingEnvironmentRef.current = true;
    setSwitchingEnvironment(true);
    setError(undefined);
    try {
      if (connection !== "disconnected") await disconnect();
      setEnvironmentSetting(await setAgentEnvironment(next));
      setAskEnvironment(false);
      if (settingUp) setSetupFirstTime(true);
      // A folder of the other side means nothing to this one.
      setWorkspacePath("");
      const status = await refreshWslHost();
      if (next === "wsl" && setupStep(status, distro, settingUp || setupFirstTime)) return;
      await connect(settingUp);
    } catch (cause) {
      setError(connectFailureMessage(cause, (text) => serviceMessage(locale, text)));
    } finally {
      switchingEnvironmentRef.current = false;
      setSwitchingEnvironment(false);
    }
  }

  // What the computer needs before its Agents can be reached, while nothing
  // is connected (`setupStep`); the start page shows it with its button.
  const [setupStarted, setSetupStarted] = useState(false);
  const [setupFailure, setSetupFailure] = useState<string>();
  const [setupBusy, setSetupBusy] = useState(false);
  const [connectAfterSetup, setConnectAfterSetup] = useState(false);
  const guideStep = connection === "disconnected" && !askEnvironment && !switchingEnvironment ? setupStep(wslHost, distro, setupFirstTime) : undefined;
  // WSL as the person knows it: its distribution, chosen or last run in.
  const wslName = distro.trim() || environmentSetting?.wslDistro ? `WSL · ${distro.trim() || environmentSetting?.wslDistro}` : "WSL";
  const runningOn: AgentEnvironment = environmentSetting?.chosen === "windows" ? "windows" : "wsl";
  // The sides a folder can be opened on now, with both services running.
  const openSides = openableSides(services, wslName);
  // Both sides while both services are set up, connected or not: one that is
  // not is listed greyed, to be connected.
  const bothSides = configuredSides(services, wslName);
  const [connectingSide, setConnectingSide] = useState<AgentEnvironment>();
  const connectSide = (side: AgentEnvironment) => {
    setConnectingSide(side);
    void connectAgentdService(side).then(setServices)
      .catch((cause: unknown) => setError(connectFailureMessage(cause, (text) => serviceMessage(locale, text))))
      .finally(() => setConnectingSide(undefined));
  };
  // Where projects are and conversations run (after
  // Codex desktop's): with both services, This computer (Windows) and WSL;
  // with one, the side it runs.
  const thisComputer: ProjectSide = { environment: "windows", name: uiText.workspaceHome.newProject.thisComputer, detail: "Windows" };
  const projectSideChoices: ProjectSide[] = bothSides.length > 1
    // This computer first, as Codex desktop lists it; a side not connected says so.
    ? [...bothSides].sort((a, b) => Number(b.environment === "windows") - Number(a.environment === "windows"))
      .map((side) => {
        const state = connectingSide === side.environment ? "connecting" as const : side.state === "connected" ? undefined : side.state;
        return { ...(side.environment === "windows" ? thisComputer : { environment: side.environment, name: side.name }), ...(state ? { state } : {}) };
      })
    : [runningOn === "windows" ? thisComputer : { environment: "wsl", name: environmentSetting?.available ? wslName : uiText.workspaceHome.newProject.thisComputer }];
  const primarySide = services?.services.find((service) => service.primary)?.side as AgentEnvironment | undefined;
  /** The durable service of a side, while both run; none with one (its calls go where any call does). */
  const serviceIdOfSide = (side: AgentEnvironment | undefined) => services?.dual ? services.services.find((service) => service.side === side)?.serviceId : undefined;
  const runningOnWindows = Boolean(environmentSetting?.available) && runningOn === "windows";
  const environmentControls: EnvironmentControls | undefined = environmentSetting?.available && !askEnvironment ? {
    current: runningOn, wslName, windowsService: environmentSetting.windowsService, switching: switchingEnvironment, running: liveSessionIds.size,
    onSwitch: (next) => void switchAgentEnvironment(next, false, true),
    ...(dualServices ? { both: {
      states: Object.fromEntries((services?.services ?? []).filter((entry) => entry.side !== "local").map((entry) => [entry.side, entry.state])),
      onConnect: connectSide,
    } } : {}),
  } : undefined;
  // Each side's service for the corner's line: the one in front first.
  const noticeSides: NoticeSide[] | undefined = dualServices
    ? [...(services?.services ?? [])].filter((entry) => entry.side !== "local").sort((a, b) => Number(b.primary) - Number(a.primary))
      .map((entry) => ({ side: entry.side as AgentEnvironment, name: entry.side === "windows" ? "Windows" : wslName, state: entry.state }))
    : undefined;
  // What this side holds, for the other side's sidebar while it is empty.
  useEffect(() => {
    if (!environmentSetting?.available || connection !== "connected" || !durableState || dualServices) return;
    rememberSideCounts(runningOn, { projects: durableState.projects.length, conversations: durableState.sessions.length });
  }, [connection, durableState, dualServices, environmentSetting?.available, runningOn]);
  // With both running, both sides' projects are listed: nothing is elsewhere.
  const otherSide = environmentSetting?.available && !dualServices && connection === "connected" && durableState?.projects.length === 0
    ? sideCounts(runningOn === "windows" ? "wsl" : "windows") : undefined;
  const otherSideNote = otherSide && (otherSide.projects > 0 || otherSide.conversations > 0)
    ? uiText.connection.otherSide(runningOn === "windows" ? "Windows" : wslName, runningOn === "windows" ? wslName : "Windows", otherSide.projects, otherSide.conversations)
    : undefined;
  async function startSetupInstall(kind: "wsl" | "distribution") {
    setSetupBusy(true);
    setSetupFailure(undefined);
    try {
      const result = await installWsl(kind);
      setSetupStarted(result.started);
      if (!result.started) setSetupFailure(result.detail ?? "");
    } catch (cause) {
      setSetupFailure(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSetupBusy(false);
    }
  }
  /** Checks the computer again, and connects once nothing is left to set up. */
  async function recheckSetup() {
    setSetupFailure(undefined);
    const status = await refreshWslHost();
    if (status && !setupStep(status, distro, setupFirstTime)) void connect();
  }
  // The chosen distribution is state: the connection starts once it is in place.
  useEffect(() => {
    if (!connectAfterSetup) return;
    setConnectAfterSetup(false);
    void connect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connectAfterSetup]);

  async function installEmbedded() {
    if (!wslHost?.embedded.available) return;
    const confirmMessage = wslHost.agentd.status === "found"
      ? uiText.connection.replaceConfirm(wslHost.embedded.version)
      : uiText.connection.installConfirm(wslHost.embedded.version);
    if (!globalThis.confirm(confirmMessage)) return;
    setWslHostLoading(true);
    try {
      setWslHost(await installEmbeddedAgentd({
        distro: distro.trim() || undefined,
        agentdPath: agentdPath.trim() || "agentd",
      }));
    } catch (cause) {
      setError(connectFailureMessage(cause, (text) => serviceMessage(locale, text)));
      void refreshWslHost();
    } finally {
      setWslHostLoading(false);
    }
  }

  useEffect(() => {
    const media = globalThis.matchMedia?.("(prefers-color-scheme: dark)");
    if (!media) return;
    const update = () => setSystemDark(media.matches);
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);

  useEffect(() => {
    const updateViewportWidth = () => {
      setViewportWidth(globalThis.innerWidth || 1200);
      if (!shouldAutoCollapseRightRail(globalThis.innerWidth || 1200)) setRightRailForcedOpen(false);
    };
    globalThis.addEventListener("resize", updateViewportWidth);
    return () => globalThis.removeEventListener("resize", updateViewportWidth);
  }, []);

  useEffect(() => () => {
    railResizeCleanupRef.current?.();
    fileTreeResizeCleanupRef.current?.();
    terminalResizeCleanupRef.current?.();
  }, []);

  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void listenAgentd(
      (request) => receiveRequestRef.current(request),
      (notification) => {
        // The host's own dismissals carry its keys for the request: a paired
        // phone answered it, or the Agent withdrew it (`agentdRequests.ts`).
        if (notification.method === "input.dismiss") {
          userInputs.dismiss((notification.params as UserInputDismissNotification).inputId, requestKeys(notification.params));
          return;
        }
        // An Agent's card its service sent by itself (`agent.health`): a Muse Code conversation kept a newer
        // allowance reading. It takes that Agent's place on the side that sent
        // it, as a check's answer would; nothing checks again, which would
        // read the allowance once more.
        if (notification.method === "agent.health") {
          const { serviceId, health: card } = notification.params as AgentHealthNotification;
          const side = cardSide(cardsRef.current.services, serviceId);
          if (side === "other") cardsRef.current.keepOther(card);
          else if (side === "front") setAgentHealth((current) => [...current.filter((item) => item.id !== card.id), card]);
          return;
        }
        if (notification.method === "approval.dismiss") {
          const payload = notification.params as ApprovalDismissNotification;
          dismissApproval({ approvalId: payload.approvalId, ...requestKeys(payload) });
          return;
        }
        if (notification.method === "team.changed") {
          applyTeamChangeRef.current((notification.params as TeamChangedNotification).team);
          return;
        }
        if (notification.method === "run.changed") {
          const { run } = notification.params as RunChangedNotification;
          runs.apply(run);
          // A member, judge or reviewer the service just started is a
          // conversation the list has not seen.
          if (runSessionIds(run).some((id) => !durableStateRef.current?.sessions.some((saved) => saved.sessionId === id))) {
            void callAgentd<GetDurableStateResponse>("state.snapshot", {}).then(setDurableState).catch(reportError);
          }
          return;
        }
        if (notification.method === "run.deleted") {
          // Deleted with the conversations it started: the list loses them too.
          runs.remove((notification.params as RunDeletedNotification).runId);
          void callAgentd<GetDurableStateResponse>("state.snapshot", {}).then(setDurableState).catch(reportError);
          return;
        }
        if (notification.method === "review.changed") {
          const { review } = notification.params as ReviewChangedNotification;
          reviews.apply(review);
          // A reviewer the service just started is a conversation the list has not seen.
          if (!durableStateRef.current?.sessions.some((saved) => saved.sessionId === review.reviewerSessionId)) {
            void callAgentd<GetDurableStateResponse>("state.snapshot", {}).then(setDurableState).catch(reportError);
          }
          return;
        }
        if (notification.method === "session.released") {
          // Idle out of view, it gave up its Agent process; it starts
          // again when it is used.
          const { sessionId } = notification.params as SessionReleasedNotification;
          liveSessionIdsRef.current = new Set([...liveSessionIdsRef.current].filter((id) => id !== sessionId));
          setLiveSessionIds((current) => { const next = new Set(current); next.delete(sessionId); return next; });
          setLiveSessionActivity((current) => { const next = { ...current }; delete next[sessionId]; return next; });
          return;
        }
        // A title an Agent gave its conversation, or one generated for it; a title the person gave is never replaced.
        if (notification.method === "session.titleChanged") {
          const { sessionId, title, titleSource } = notification.params as SessionTitleChangedNotification;
          setDurableState((current) => current ? { ...current, sessions: current.sessions.map((saved) => saved.sessionId === sessionId ? { ...saved, title, titleSource } : saved) } : current);
          return;
        }
        if (notification.method === "session.sideEvent") {
          applySideEventRef.current(notification.params as SideConversationEventNotification);
          return;
        }
        if (notification.method === "session.event") {
          const payload = notification.params as { event: SessionEvent };
          // A conversation started elsewhere (on a paired phone) is one the list has not seen.
          const eventSession = payload.event.sessionId;
          if (durableStateRef.current && !durableStateRef.current.sessions.some((saved) => saved.sessionId === eventSession) && !unlistedSessionsRef.current.has(eventSession)) {
            unlistedSessionsRef.current.add(eventSession);
            void callAgentd<GetDurableStateResponse>("state.snapshot", {}).then(setDurableState).catch(reportError);
          }
          const phase = phaseFromEvent(payload.event.event);
          if (phase) setLiveSessionPhases((current) => ({ ...current, [payload.event.sessionId]: phase }));
          if (payload.event.event.type === "turn_started") {
            setLiveSessionActivity((current) => ({ ...current, [payload.event.sessionId]: "running" }));
          } else if (payload.event.event.type === "turn_completed") {
            setLiveSessionActivity((current) => ({ ...current, [payload.event.sessionId]: "ready" }));
          } else if (payload.event.event.type === "agent_exited") {
            setLiveSessionActivity((current) => ({ ...current, [payload.event.sessionId]: "exited" }));
            // Nothing more comes from its process: like a released
            // conversation, it starts again when it is used (the service
            // reclaims the exited one when it is opened).
            const exitedId = payload.event.sessionId;
            liveSessionIdsRef.current = new Set([...liveSessionIdsRef.current].filter((id) => id !== exitedId));
            setLiveSessionIds((current) => { const next = new Set(current); next.delete(exitedId); return next; });
          }
          applySequentialSessionEventRef.current(payload.event);
          if (hydratingSessionEventsRef.current?.sessionId === payload.event.sessionId) {
            hydratingSessionEventsRef.current.events = appendSessionEvent(hydratingSessionEventsRef.current.events, payload.event);
            return;
          }
          if (!shouldRenderSessionEvent(activeSessionIdRef.current, payload.event)) return;
          setEvents((current) => appendSessionEvent(current, payload.event));
          if (payload.event.event.type === "turn_started" && payload.event.turnId) {
            // Normally this duplicates the `turn.start` response that is
            // already in flight, and both paths are keyed by turn id. It is
            // load-bearing when that response was abandoned: see
            // `adoptStartedTurn`.
            const startedTurnId = payload.event.turnId;
            setTurn((current) => current ?? { turnId: startedTurnId });
            setConversationTurns((current) => adoptStartedTurn(current, payload.event));
          }
          // An Agent that exits mid-turn never ends it: the turn, its
          // approvals and its questions end with the Agent, or the composer
          // waited on it, queuing every message, until the conversation was
          // opened again.
          if (payload.event.event.type === "turn_completed" || payload.event.event.type === "agent_exited") {
            if (payload.event.turnId) endedTurnsRef.current = [...endedTurnsRef.current.slice(-49), payload.event.turnId];
            setTurn(undefined);
            markDiffsStale();
            if (payload.event.event.type === "turn_completed" && shouldDrainQueueAfter(payload.event.event.status)) void drainPromptQueue(payload.event.sessionId);
            userInputs.clearSession(payload.event.sessionId);
            const { removed: dismissed, remaining } = removeSessionApprovals(approvalsRef.current, payload.event.sessionId);
            approvalsRef.current = remaining;
            setApprovals(approvalsRef.current);
            for (const pending of dismissed) refuseApproval(pending);
          }
          if (payload.event.event.type === "config_options_changed") {
            const configOptions = payload.event.event.config_options;
            setSession((current) => current ? {
              ...current,
              snapshot: { ...current.snapshot, configOptions },
            } : current);
            // Whether pictures reach the model goes with the model chosen
            // (Codex's and Antigravity's): the snapshot says it, the event does
            // not; an unknown replaces a known as well.
            const sessionId = payload.event.sessionId;
            void callAgentd<SessionSnapshot>("session.snapshot", { sessionId } satisfies SnapshotParams).then((snapshot) => {
              setSession((current) => current && current.snapshot.sessionId === sessionId
                ? { ...current, snapshot: { ...current.snapshot, imageInputSupported: snapshot.imageInputSupported } } : current);
            }).catch(() => undefined);
          }
          // Codex's finished plan waiting to be carried out, or no longer.
          if (payload.event.event.type === "plan_decision_changed") {
            const plan = payload.event.event.plan;
            setSession((current) => current && current.snapshot.sessionId === payload.event.sessionId
              ? { ...current, snapshot: { ...current.snapshot, pendingPlan: plan ?? undefined } } : current);
          }
          if (payload.event.event.type === "commands_changed") {
            const commands = payload.event.event.commands;
            setSession((current) => current ? {
              ...current,
              snapshot: { ...current.snapshot, commands },
            } : current);
          }
          if (payload.event.event.type === "resident_sessions") {
            const residentSessions = payload.event.event.sessions;
            setSession((current) => current && current.snapshot.sessionId === payload.event.sessionId ? {
              ...current,
              snapshot: { ...current.snapshot, residentSessions },
            } : current);
          }
          if (payload.event.event.type === "goal_changed") {
            const goal = payload.event.event.goal;
            setSession((current) => current ? {
              ...current,
              snapshot: { ...current.snapshot, goal },
            } : current);
          }
          // The Agent's skills changed: a list read earlier is read again.
          if (payload.event.event.type === "skills_changed") setSkillsChanges((count) => count + 1);
          // A notice may be the one that closes the conversation to messages
          // (Grok Build's, once its own history is deleted): the snapshot
          // says so, and it is not carried by the event.
          if (payload.event.event.type === "notice") {
            const sessionId = payload.event.sessionId;
            void callAgentd<SessionSnapshot>("session.snapshot", { sessionId } satisfies SnapshotParams).then((snapshot) => {
              if (!snapshot.messagesClosed) return;
              setSession((current) => current && current.snapshot.sessionId === sessionId
                ? { ...current, snapshot: { ...current.snapshot, messagesClosed: snapshot.messagesClosed } } : current);
            }).catch(() => undefined);
          }
        }
      },
      () => {
        setConnectionPanelOpen(true);
        setAgents([]);
        setAgentHealth([]);
        setDurableState(undefined);
        setTeams({});
        resetDisconnectedSessionView();
        setOpeningSessionId(undefined);
        approvalsRef.current = [];
        setApprovals([]);
      },
      (line) => setStderr((current) => appendDiagnosticLine(current, line)),
    ).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, [resetDisconnectedSessionView]);

  // The services as the host runs them: a side starting or ending changes
  // the list -- its projects and conversations come and go with it -- and
  // its running conversations are no longer running. The side in front ending is the disconnection handled above.
  const servicesChangedRef = useRef<(next: AgentdServices) => void>(() => undefined);
  // A side that came or went while the workbench was still connecting: its
  // list is read once the connection is up.
  const servicesRefreshPending = useRef(false);
  const rereadAfterServices = () => {
    void callAgentd<GetDurableStateResponse>("state.snapshot", {}).then((state) => {
      setDurableState(state);
      const listed = new Set(state.sessions.map((saved) => saved.sessionId));
      if ([...liveSessionIdsRef.current].some((id) => !listed.has(id))) {
        liveSessionIdsRef.current = new Set([...liveSessionIdsRef.current].filter((id) => listed.has(id)));
        setLiveSessionIds(new Set(liveSessionIdsRef.current));
      }
    }).catch(reportError);
  };
  servicesChangedRef.current = (next) => {
    const before = services;
    setServices(next);
    if (!next.dual) return;
    const connectedBefore = new Set((before?.services ?? []).filter((entry) => entry.state === "connected").map((entry) => entry.serviceId));
    const connectedNow = new Set(next.services.filter((entry) => entry.state === "connected").map((entry) => entry.serviceId));
    if (connectedBefore.size === connectedNow.size && [...connectedNow].every((id) => connectedBefore.has(id))) return;
    setOtherSideAgents((known) => Object.fromEntries(Object.entries(known).filter(([id]) => connectedNow.has(id))));
    if (connection === "connected") rereadAfterServices();
    else servicesRefreshPending.current = true;
  };
  useEffect(() => {
    if (connection !== "connected" || !servicesRefreshPending.current) return;
    servicesRefreshPending.current = false;
    rereadAfterServices();
  // eslint-disable-next-line react-hooks/exhaustive-deps -- once a connection is up
  }, [connection]);
  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void agentdServices().then((value) => { if (!disposed) setServices(value); }).catch(() => undefined);
    void listenAgentdServices((next) => servicesChangedRef.current(next)).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  // Grouped once by turn id inside `projectRenderedTurns`, which has tests.
  // This recomputes on every streamed chunk, so its cost is paid per chunk.
  const renderedTurnCache = useRef<RenderedTurnCache>(new Map());
  const renderedTurns = useMemo(
    () => projectRenderedTurns(conversationTurns, events, renderedTurnCache.current),
    [conversationTurns, events],
  );
  // A message sent on another model shows it, by its name in the menu; the
  // same object for a turn whose name is unchanged, as the transcript memoizes.
  const modelOption = session?.snapshot.configOptions.find((option) => option.id === "model");
  const modelNames = useMemo(() => new Map((modelOption?.choices ?? []).map((choice) => [choice.value, versionedModelName(choice.name, choice.description)] as const)), [modelOption]);
  const namedTurnCache = useRef(new WeakMap<RenderedTurn, RenderedTurn>());
  const transcriptTurns = useMemo(() => renderedTurns.map((rendered) => {
    const name = rendered.modelForTurn ? modelNames.get(rendered.modelForTurn) : undefined;
    if (!name) return rendered;
    const cached = namedTurnCache.current.get(rendered);
    if (cached?.modelForTurnName === name) return cached;
    const named = { ...rendered, modelForTurnName: name };
    namedTurnCache.current.set(rendered, named);
    return named;
  }), [renderedTurns, modelNames]);
  const toolCalls = useMemo(() => {
    const latest = new Map<string, ToolCallEvent>();
    for (const sessionEvent of events) {
      if (sessionEvent.event.type === "tool_call") latest.set(sessionEvent.event.tool_call_id, sessionEvent.event);
    }
    return [...latest.values()];
  }, [events]);
  // Grok Build's running command, moved to the background from its own row (its Ctrl+B).
  const grokRunningCommands = useMemo(() => session?.agent.id === "grok" ? runningCommandTools(events, turn?.turnId) : [],
    [events, session?.agent.id, turn?.turnId]);
  const latestPrompt = conversationTurns.at(-1)?.prompt ?? "";
  const activeTerminalTab = terminalTabs.find((tab) => tab.id === activeTerminalTabId);
  const activeWorkspacePath = session?.snapshot.workspacePath ?? workspacePath;
  const terminalHost = Boolean(session) || Boolean(terminalWorkspacePath);

  // Leaving a workspace is a workspace terminal's end, the way closing a
  // session is a session terminal's. Without this the shells would sit in
  // `agentd` until their own process exited or the connection did, which is a
  // longer life than the thing that owned them.
  const closedWorkspaceRef = useRef(terminalWorkspacePath);
  useEffect(() => {
    const previous = closedWorkspaceRef.current;
    closedWorkspaceRef.current = terminalWorkspacePath;
    if (!previous || previous === terminalWorkspacePath) return;
    const params: CloseWorkspaceTerminalsParams = { workspacePath: previous as never };
    void callAgentd<CloseWorkspaceTerminalsResponse>("terminal.closeWorkspace", params).catch(() => undefined);
  }, [terminalWorkspacePath]);
  // Seeded from `agentd`'s durable copy, so a queue survives closing the window
  // mid-turn -- the case the whole feature exists for, since a turn at high
  // reasoning effort can run for tens of minutes.
  useEffect(() => {
    if (!durableState) return;
    setPromptQueues(Object.fromEntries(
      durableState.sessions
        .filter((saved) => (saved.queuedPrompts?.length ?? 0) > 0)
        .map((saved) => [saved.sessionId, saved.queuedPrompts ?? []]),
    ));
  }, [durableState]);
  const sharedWorkspacePeers = (durableState?.sessions ?? []).filter((saved) => saved.sessionId !== session?.snapshot.sessionId && saved.workspacePath === activeWorkspacePath && liveSessionIds.has(saved.sessionId));
  const nextWorkspaceLivePeers = (durableState?.sessions ?? []).filter((saved) => saved.workspacePath === workspacePath && liveSessionIds.has(saved.sessionId));
  const connectionLabel = rescanningAgents ? uiText.connection.rescan : connection === "connected" ? uiText.companion.connected : connection === "connecting" ? uiText.companion.connecting : uiText.companion.disconnected;
  const fanoutAvailable = canOpenFanout(durableState?.sessions ?? [], liveSessionIds, interactionActivity);
  // The start page's side, with both services: the chosen project's, else
  // the one last chosen, else the one in front. Its project list holds that
  // side's projects alone, as Codex desktop's does.
  const dualStart = projectSideChoices.length > 1;
  const sideOpen = (side: AgentEnvironment | undefined) => openSides.some((each) => each.environment === side);
  const projectSideOf = (project: DurableProject): AgentEnvironment | undefined =>
    project.environment?.kind === "windows" || project.environment?.kind === "wsl" ? project.environment.kind : pathSide(project.workspacePath);
  const startProject = durableState?.projects.find((project) => project.workspacePath === workspacePath);
  const startSide: AgentEnvironment | undefined = dualStart
    // A side chosen earlier whose service is not connected now gives way, as no project of it is chosen.
    ? (!startProjectless && workspacePath ? (startProject ? projectSideOf(startProject) : pathSide(workspacePath)) : undefined)
      ?? [startSideChoice, primarySide].find(sideOpen) ?? openSides[0]?.environment ?? startSideChoice ?? primarySide
    : undefined;
  const startProjects = dualStart && startSide ? (durableState?.projects ?? []).filter((project) => projectSideOf(project) === startSide) : durableState?.projects ?? [];
  // A conversation about to start on the side not in front starts with that
  // side's Agents: Windows has its own
  // installs, WSL its own. One without a project starts on the side chosen.
  const startServiceId = !showNewConversation ? undefined
    : !startProjectless ? otherSideService(startProject, services)
    : startSide && startSide !== primarySide ? serviceIdOfSide(startSide) : undefined;
  const launchAgents = startServiceId ? otherSideAgents[startServiceId] ?? agents : agents;
  const displayAgents = useMemo(() => aliasedAgents(launchAgents, agentPresentation), [agentPresentation, launchAgents]);
  // Claude Code's built-in tools as the version installed on the side the conversation starts on reports them
  // (Windows and WSL each have their own): the menu's count and the dialog read one list.
  // Until that side's list is read, Synchord's own, not the side in front's.
  const claudeBuiltins = (startServiceId ? otherSideAgents[startServiceId] : agents)?.find((each) => each.id === "claude")?.builtinTools;
  const claudeTools = useMemo(() => claudeToolList(claudeBuiltins), [claudeBuiltins]);
  const selectedAgentDescriptor = displayAgents.find((agent) => agent.id === selectedAgent);
  /**
   * The start page turns to an Agent with that Agent's own route and the model
   * and effort its last new conversation began with (`launchChoices.ts`):
   * never the previous Agent's.
   */
  /** The route a new conversation of this Agent would start on, as choosing it sets it; none where it lists none to choose. */
  function launchTransportOf(agent: AgentKind): SessionTransport | undefined {
    const descriptor = displayAgents.find((candidate) => candidate.id === agent);
    if (!transportMustBeChosen(descriptor)) return undefined;
    return descriptor ? launchSelection(descriptor, readLaunchChoices()[agent]).transport : defaultSessionTransport(undefined);
  }
  function chooseLaunchAgent(agent: AgentKind) {
    const descriptor = displayAgents.find((candidate) => candidate.id === agent);
    const choice = descriptor ? launchSelection(descriptor, readLaunchChoices()[agent]) : { transport: defaultSessionTransport(undefined), model: "", reasoningEffort: "" };
    setSelectedAgent(agent);
    setSelectedTransport(choice.transport);
    setSelectedModel(choice.model);
    setSelectedReasoningEffort(choice.reasoningEffort);
    // A folder was trusted for one Agent's plugins, not another's; the Orchestrator's choices are Antigravity's.
    if (agent !== selectedAgent) { setSelectedPluginDir(undefined); setOrchestratorChoices({}); }
  }
  /**
   * What an Agent is also chosen with as a conversation starts: its rows in
   * the panel beside it in the Agent menu, each row's options beside that, and the changed ones as tags under the box.
   * Claude Code's agent, plugin directory, appended prompt and tools; Grok Build's agent profile, web
   * search, plugin directory and tools; Muse Code's
   * Contributor and tools; Codex's appended prompt and tools; Antigravity's
   * custom agents, where the folder has some, its appended prompt
   * and tools. Settled with the
   * Agent, the folder and the branch. Beside an
   * Agent not yet chosen, a choice picks it first: a plugin directory trusted
   * for one Agent is not another's, so none is carried over.
   */
  function startSettingsOf(agent: AgentKind): StartSetting[] | undefined {
    const own = agent === selectedAgent;
    const choices: StartChoices | undefined = own ? startChoices
      : agent === "claude" ? claudeBeside : agent === "antigravity" ? antigravityBeside : agent === "grok" ? grokBeside : undefined;
    const name = displayAgents.find((candidate) => candidate.id === agent)?.name ?? AGENT_PRODUCT_NAMES[agent];
    const failed = choices?.error === undefined ? undefined : uiText.workbench.startChoicesFailed(name, serviceMessage(locale, choices.error));
    const option = (id: string) => choices?.options.find((candidate) => candidate.id === id);
    const pick = () => { if (!own) { chooseLaunchAgent(agent); setSessionStartError(undefined); } };
    const w = uiText.workbench;
    // The folder's agents: read as the menu opens, said in the row while they are, and where they could not be.
    const agentRow = (id: string): StartSetting[] => {
      const loading = Boolean(choices?.loading);
      const shown = option(id);
      if (!(loading || failed !== undefined || shown)) return [];
      const named = shown && chosenAgent([shown])?.name;
      const fallback = shown?.choices.find((choice) => choice.value === "" || choice.value === "default")?.value ?? "";
      return [{ id, name: w.agent, value: loading ? w.readingAgentChoices : failed !== undefined ? w.startSettingUnread : named ?? w.startSettingDefault,
        tag: own ? named : undefined, reset: () => startChoices.choose(id, String(fallback)),
        render: (_done, chosen) => <StartAgentChoices agentName={name} error={failed} loading={loading} option={shown} onRetry={() => choices?.retry()}
          onChoose={(value) => { if (own) startChoices.choose(id, value); else { startChoices.preset({ [id]: value }); pick(); } chosen(); }} /> }];
    };
    // A folder trusted for its plugins: the system's folder dialog, then the trust dialog, for which the menu closes.
    const pluginDir = own ? selectedPluginDir : undefined;
    const pluginRow = (): StartSetting => ({ id: "plugin_dir", name: w.pluginDir, value: pluginDir ? pluginDirName(pluginDir) : w.noPluginDir,
      tag: pluginDir && pluginDirName(pluginDir), reset: () => setSelectedPluginDir(undefined),
      render: (done, chosen) => <PluginDirChoices failure={own ? pluginDirPicker.failure : undefined} picking={own && pluginDirPicker.picking}
        pluginDir={pluginDir} pluginDirName={pluginDir && pluginDirName(pluginDir)}
        onChoose={() => { done(); pick(); pluginDirPicker.pick(); }} onRemove={() => { setSelectedPluginDir(undefined); chosen(); }} /> });
    // Words added after its own system prompt, written in a dialog.
    const appendAgent = takesAppendPrompt(agent) ? agent : undefined;
    const appendPrompt = appendAgent ? selectedAppendPrompts[appendAgent] : undefined;
    const appendRow = (): StartSetting[] => appendAgent ? [{ id: "append_prompt", name: w.appendPrompt, value: appendPrompt ? appendPromptFirstWords(appendPrompt) : w.noAppendPrompt,
      tag: own && appendPrompt ? w.appendPrompt : undefined, reset: () => setSelectedAppendPrompts((current) => ({ ...current, [appendAgent]: undefined })),
      render: (done, chosen) => <AppendPromptChoices agentName={name} prompt={appendPrompt}
        onRemove={() => { pick(); setSelectedAppendPrompts((current) => ({ ...current, [appendAgent]: undefined })); chosen(); }}
        onWrite={() => { done(); pick(); setAppendPromptOpen(appendAgent); }} /> }] : [];
    // Which tools it may use: all, or the ones limited in a dialog.
    const limitAgent = takesToolLimits(agent) ? agent : undefined;
    const limitCount = limitAgent ? toolLimitCount(limitAgent, selectedToolLimits[limitAgent], claudeTools) : 0;
    const toolRow = (): StartSetting[] => limitAgent ? [{ id: "tool_limits", name: uiText.toolLimits.heading,
      value: limitCount > 0 ? uiText.toolLimits.chosen(limitCount) : uiText.toolLimits.all,
      tag: own && limitCount > 0 ? uiText.toolLimits.chosen(limitCount) : undefined, reset: () => setSelectedToolLimits((current) => ({ ...current, [limitAgent]: undefined })),
      render: (done, chosen) => <ToolLimitChoices agent={limitAgent} claudeTools={claudeTools} limits={selectedToolLimits[limitAgent]}
        onAll={() => { pick(); setSelectedToolLimits((current) => ({ ...current, [limitAgent]: undefined })); chosen(); }}
        onLimit={() => { done(); pick(); setToolLimitsOpen(limitAgent); }} /> }] : [];
    if (agent === "grok") return [...agentRow(PROFILE_OPTION),
      { id: "web_search", name: w.webSearch, value: selectedWebSearch ? w.webSearchOn : w.webSearchOff,
        tag: own && !selectedWebSearch ? w.webSearchOffChosen : undefined, reset: () => setSelectedWebSearch(true),
        render: (_done, chosen) => <WebSearchChoices on={selectedWebSearch} onChoose={(on) => { pick(); setSelectedWebSearch(on); chosen(); }} /> },
      // Its web search is the row above: the tools' dialog limits its subagents.
      pluginRow(), ...toolRow()];
    // Its custom agents first, where the folder has some or they could not be read: not while they are
    // read, which most folders end with none, so the rows below do not move.
    if (agent === "antigravity") return [...(failed !== undefined || option(AGENT_OPTION) ? agentRow(AGENT_OPTION) : []), ...appendRow()];
    // Muse Code's Contributor switch, fixed as the conversation starts (its round of 2026-11-23).
    if (agent === "muse") return [{ id: "contributor", name: w.contributor,
      value: selectedMuseContributor === undefined ? w.contributorDefault : selectedMuseContributor ? w.contributorOn : w.contributorOff,
      tag: own && selectedMuseContributor !== undefined ? (selectedMuseContributor ? w.contributorOnChosen : w.contributorOffChosen) : undefined,
      reset: () => setSelectedMuseContributor(undefined),
      render: (_done, chosen) => <MuseStartChoices contributor={selectedMuseContributor} onChoose={(value) => { pick(); setSelectedMuseContributor(value); chosen(); }} /> },
      ...toolRow()];
    if (agent === "claude") return [...agentRow(AGENT_OPTION), pluginRow(), ...appendRow(), ...toolRow()];
    if (agent === "codex") return [...appendRow(), ...toolRow()];
    return undefined;
  }
  const selectableAgents = useMemo(() => presentedAgents(displayAgents, durableState?.settings), [displayAgents, durableState?.settings]);
  // Each project's side, where the list holds both.
  const projectPlaces = useMemo(() => projectSides(durableState?.projects ?? [], dualServices), [durableState?.projects, dualServices]);
  // The other side's Agents, read once it is chosen to start on: its saved
  // discovery, as the side in front's is read on connecting.
  useEffect(() => {
    if (!startServiceId || connection !== "connected" || otherSideAgents[startServiceId]) return;
    let current = true;
    void callAgentd<ListAgentsResponse>("agent.list", { cached: true }, startServiceId).then((listed) => {
      if (current) setOtherSideAgents((known) => ({ ...known, [startServiceId]: listed.agents }));
    }).catch(reportError);
    return () => { current = false; };
  }, [connection, otherSideAgents, reportError, startServiceId]);
  // Turning to the other side, an Agent not installed there gives way to one that is.
  const startSideRef = useRef(startServiceId);
  useEffect(() => {
    if (startSideRef.current === startServiceId) return;
    if (startServiceId && !otherSideAgents[startServiceId]) return;
    startSideRef.current = startServiceId;
    if (selectableAgents.some((agent) => agent.id === selectedAgent && agent.available)) return;
    const fallback = selectableAgents.find((agent) => agent.available);
    if (fallback) chooseLaunchAgent(fallback.id);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- follows the side, not every choice
  }, [startServiceId, otherSideAgents, selectableAgents]);
  // Antigravity's CLI history is read from its own files, whether or not
  // the desktop server its conversations now run on is installed.
  // Both sides' own histories in one History: the other side's
  // stores beside the side in front's, each read from its own service.
  const otherHistory = dualServices ? services?.services.find((entry) => !entry.primary && entry.state === "connected" && entry.serviceId && entry.nativeHistoryAgents && (entry.side === "wsl" || entry.side === "windows")) : undefined;
  const otherListed = backSide.serviceId ? otherSideAgents[backSide.serviceId] ?? [] : [];
  // Each side lists the Agents installed there: one only Windows has is Windows' store alone (WSL's Grok, not installed, said its reader could not start).
  const installed = (listed: readonly AgentDescriptor[], id: AgentKind) => id === "antigravity" || listed.some((agent) => agent.id === id && agent.available);
  const frontHistoryAgents = useMemo(() => nativeHistoryAgents.filter((id) => installed(agents, id)), [nativeHistoryAgents, agents]);
  const history = useMemo(() => bothSidesHistory(
    { agents: frontHistoryAgents, offers: nativeHistoryOffers, name: sidesNow.front === "windows" ? thisComputer.name : wslName },
    otherHistory?.serviceId ? { agents: (otherHistory.nativeHistoryAgents ?? []).filter((id) => installed(otherListed, id)), offers: otherHistory.nativeHistory ?? [],
      name: otherHistory.side === "windows" ? thisComputer.name : wslName, side: otherHistory.side as AgentEnvironment, serviceId: otherHistory.serviceId } : undefined,
  ), [frontHistoryAgents, nativeHistoryOffers, otherHistory, otherListed, sidesNow.front, wslName]);
  const historyRoutes = useMemo(() => storeRoutes(history.offers), [history.offers]);
  const historyAgents = selectableAgents.filter((agent) => history.agents.includes(agent.id));
  // The side in front reads only its own Agents' catalogs.
  const nativeHistory = useNativeHistory(connection === "connected", historyAgents.filter((agent) => frontHistoryAgents.includes(agent.id)).map((agent) => agent.id), durableState?.sessions, historyRoutes);
  const sessionDisplayName = session ? presentationFor(agentPresentation, session.agent.id)?.alias.trim() || session.agent.name : undefined;
  // Agent-led delegation: the team of the conversation in view, the
  // lead of a head, and the Agents a lead may hand work to.
  const activeSessionId = session?.snapshot.sessionId;
  // Another conversation's pull requests start from their list.
  useEffect(() => { setPullRequestNumber(undefined); }, [activeSessionId]);
  const activeSaved = activeSessionId ? durableState?.sessions.find((saved) => saved.sessionId === activeSessionId) : undefined;
  // What the conversation in view was started with and keeps: its appended prompt and its tool limits.
  const launchOptions = useLaunchOptions(activeSessionId, connection === "connected");
  // Its limits are said against the tools of the Claude Code on the side it runs on, as the start page's
  // are against the side a conversation starts on: Synchord's own list until that side's is read.
  const sessionServiceId = session ? sessionOtherSideService(session.snapshot.workspacePath, durableState?.projects, services) : undefined;
  const sessionClaudeBuiltins = (sessionServiceId ? otherSideAgents[sessionServiceId] : agents)?.find((each) => each.id === "claude")?.builtinTools;
  const sessionClaudeTools = useMemo(() => claudeToolList(sessionClaudeBuiltins), [sessionClaudeBuiltins]);
  const sessionLimitWords = session ? toolLimitWords(session.agent.id, launchOptions?.toolRestrictions, uiText.toolLimits, sessionClaudeTools) : [];
  const sessionLimitCount = session ? toolLimitCount(session.agent.id, launchOptions?.toolRestrictions, sessionClaudeTools) : 0;
  const sessionHeldModes = useMemo(() => session ? heldModes(session.agent.id, launchOptions?.toolRestrictions, uiText.toolLimits) : {}, [session?.agent.id, launchOptions, uiText.toolLimits]);
  const activeLead = activeSaved ? leadOf(activeSaved, durableState?.sessions ?? []) : undefined;
  const activeLeadAgent = session && canLead(session.agent.id, teamLeads) ? session.agent.id : undefined;
  const teamAgentChoices = useMemo<AgentChoice[]>(() => selectableAgents.filter((agent) => agent.available).map((agent) => {
    // A head starts on its Agent's primary route, so its catalog is that route's.
    const transport = defaultSessionTransport(agent);
    const route = agent.transports?.find((candidate) => candidate.id === transport);
    const models = launchModelChoices(agent, route).map(({ value, name, description, aliases }) => ({ id: value, name, description, aliases }));
    return { id: agent.id, name: agent.name, models, efforts: (model: string) => launchReasoningEfforts(agent, model, transport), permissionModes: agent.permissionModes };
  }), [selectableAgents]);
  const agentDisplayName = (agent: AgentKind) => displayAgents.find((candidate) => candidate.id === agent)?.name ?? agent;
  // The members a lead's replies started from their hydra blocks, shown in
  // those blocks as the replies stream.
  const openMemberRef = useRef<(sessionId: string) => void>(() => undefined);
  openMemberRef.current = openTeamConversation;
  const blockTeam = activeLeadAgent && activeSessionId ? teams[activeSessionId] : undefined;
  const activeTurnId = turn?.turnId;
  const teamBlocks = useMemo<TeamBlocks | undefined>(() => blockTeam?.heads.some((head) => head.leadTurnId)
    ? { heads: blockTeam.heads, activeTurnId, onOpen: (sessionId) => openMemberRef.current(sessionId) }
    : undefined, [blockTeam, activeTurnId]);
  const renderTeamAvatar: RenderAvatar = (agent, size) => <AgentAvatar agent={agent} bitmapSrc={avatarFor(agentAvatars, agent)?.dataUrl} label={agentDisplayName(agent)} presentation={presentationFor(agentPresentation, agent)} size={size} />;
  const teamLeadLabel = (saved: DurableSession) => {
    const lead = leadOf(saved, durableState?.sessions ?? []);
    const reviewed = reviewsOf(reviews.reviews, saved.sessionId).reviewer[0];
    const implementer = reviewed ? durableState?.sessions.find((candidate) => candidate.sessionId === reviewed.implementerSessionId) : undefined;
    const role = runRole(saved.sessionId, runs.runs);
    return (lead ? ` · ${uiText.team.headOf(lead.title || workspaceName(lead.workspacePath))}` : "")
      + (implementer ? reviewText.reviewsLabel(implementer.title || workspaceName(implementer.workspacePath)) : "")
      + (role === "member" ? collabText.roleMember : role === "judge" ? collabText.roleJudge : role === "implementer" ? collabText.roleImplementer : role === "reviewer" ? collabText.roleReviewer
        : role === "discussant" ? collabText.roleDiscussant : role === "gatherer" ? collabText.roleGatherer : "");
  };
  // A team's heads run in worktrees of a project: a conversation with no
  // project leads none (the service refuses one).
  const newConversationLeads = canLead(selectedAgent, teamLeads) && !startProjectless;
  const newConversationTeamProblem = newConversationLeads ? teamSettingsProblem(newConversationTeam) : undefined;
  applyTeamChangeRef.current = (team) => {
    setTeams((current) => ({ ...current, [team.leadSessionId]: team }));
    const { live, closed, unlisted } = teamChangeEffects(team, durableState?.sessions ?? []);
    setLiveSessionIds((current) => {
      const next = new Set(current);
      for (const id of live) next.add(id);
      for (const id of closed) next.delete(id);
      return next;
    });
    // A head the lead just started is a conversation the list has not seen.
    if (unlisted) void callAgentd<GetDurableStateResponse>("state.snapshot", {}).then(setDurableState).catch(reportError);
  };
  // A lead's team is read when its conversation comes into view; later
  // changes arrive as team.changed.
  useEffect(() => {
    if (!activeSessionId || !activeLeadAgent || connection !== "connected") return;
    let current = true;
    void callAgentd<TeamResponse>("team.get", { sessionId: activeSessionId })
      .then((response) => { if (current) setTeams((known) => ({ ...known, [activeSessionId]: response.team })); })
      .catch((cause: unknown) => { if (current) reportError(cause); });
    return () => { current = false; };
  }, [activeSessionId, activeLeadAgent, connection]);
  const visibleAgentHealth = agentHealth.filter((health) => !durableState?.settings.hiddenBuiltinAgents.includes(health.id));
  const selectedTransportDescriptor = selectedSessionTransport(selectedAgentDescriptor, selectedTransport);
  const selectedTransportAvailable = selectedTransportDescriptor?.available ?? selectedAgentDescriptor?.available ?? false;
  const selectedLaunchCapabilities = selectedTransportDescriptor?.capabilities ?? selectedAgentDescriptor?.capabilities ?? [];
  // Every Agent can start in a chosen approval mode, and the first listed is
  // the one it starts in otherwise. Grok and Antigravity take it as a process
  // flag, so for them this is the only point at which it can be chosen; their
  // composer then shows it as New-session-only.
  const selectedLaunchPermissionModes = selectedAgentDescriptor?.permissionModes ?? [];
  const launchModesShown = selectedLaunchCapabilities.includes("launch_permission_mode") && selectedLaunchPermissionModes.length > 0;
  // The mode a new conversation starts in: the one picked, else the first the Agent lists, its own default.
  const launchModeStarting = launchModesShown ? selectedPermissionMode || selectedLaunchPermissionModes[0].value : selectedPermissionMode;
  // Codex's cached search and Muse Code's sandbox network need a sandboxed mode, which the service
  // hears only when one is picked (none named is the Agent's default, full access). Limited in such
  // a mode that has since given way to full access, the conversation would be refused: the start page
  // says why, with the way back to the limits (or another mode under the box).
  const startToolLimits = takesToolLimits(selectedAgent) ? selectedToolLimits[selectedAgent] : undefined;
  const launchModeSent = selectedLaunchCapabilities.includes("launch_permission_mode") && selectedLaunchPermissionModes.some((mode) => mode.value === selectedPermissionMode) ? selectedPermissionMode : undefined;
  const startSandboxed = startsSandboxed(selectedAgent, launchModeSent);
  const launchModeName = choiceText(locale, selectedLaunchPermissionModes.find((mode) => mode.value === launchModeStarting)?.name ?? launchModeStarting);
  const toolLimitsRefused = startSandboxed || !needsSandbox(startToolLimits) ? undefined
    : startToolLimits?.webSearchMode === "cached" ? uiText.toolLimits.cachedNeedsSandbox(launchModeName) : uiText.toolLimits.networkNeedsSandbox(launchModeName);
  // What keeps a new conversation from starting, said on the start page
  // rather than leaving Send, New session and Ctrl+N to do nothing.
  const startBlocker: StartBlocker | undefined = connection !== "connected" ? undefined
    // A listed project whose folder was deleted or moved: said plainly, with the way to take it off.
    // The project's side whose service is not connected: said, with the way to connect it, not swapped for the other side.
    : dualStart && startSide && !sideOpen(startSide)
      ? { message: uiText.workspaceHome.sideNotConnected(projectSideChoices.find((side) => side.environment === startSide)?.name ?? startSide),
        ...(connectingSide === startSide ? {} : { action: { label: uiText.connection.sideConnect, run: () => connectSide(startSide) } }) }
    : !startProjectless && startFolderGone && startFolderGone === workspacePath
      ? { message: uiText.workspaceHome.folderGone(startFolderGone), action: { label: uiText.workspaceHome.takeGoneProjectOff, run: () => removeProject(startFolderGone) } }
    : !workspacePath.trim() && !startProjectless ? ((durableState?.projects.length ?? 0) === 0
      // No way of its own beside it: the folder chip above is the way.
      ? { message: uiText.workspaceHome.needProject }
      : { message: uiText.workspaceHome.needWorkspace })
    : selectedAgent === "antigravity" && selectedTransport === "antigravity_server" && !selectedTransportAvailable
      ? { message: uiText.workspaceHome.needAntigravityServer, action: { label: uiText.agentUpdate.installComponent, run: () => openAgentPage("updates") } }
    // A missing Agent is installed from Agent updates, on Windows
    // itself too since the service installs them there (Claude Code from its manifest, Codex through npm, Muse
    // Code's own); the vendor's PowerShell way is said there when refused.
    : selectedAgentDescriptor && installable(selectedAgentDescriptor)
      ? { message: uiText.workspaceHome.needAgentInstall(selectedAgentDescriptor.name), action: { label: uiText.agentUpdate.installComponent, run: () => openAgentPage("updates") } }
    : runningOnWindows && selectedAgentDescriptor && !selectedAgentDescriptor.available && WINDOWS_INSTALL[selectedAgent]
      ? { message: uiText.workspaceHome.needAgentOnWindows(selectedAgentDescriptor.name, WINDOWS_INSTALL[selectedAgent]!), action: { label: uiText.connection.rescan, run: () => void rescanAgents() } }
    : !selectedAgentDescriptor?.available || !selectedTransportAvailable
      ? { message: uiText.workspaceHome.needAgent(selectedAgentDescriptor?.name ?? selectedAgent), action: { label: uiText.workspaceHome.checkAgents, run: () => showAgentHealth() } }
    : newConversationTeamProblem ? { message: uiText.workspaceHome.needTeam }
    : toolLimitsRefused ? { message: toolLimitsRefused, action: { label: uiText.toolLimits.change, run: () => { if (takesToolLimits(selectedAgent)) setToolLimitsOpen(selectedAgent); } } }
    : undefined;
  useEffect(() => {
    if (!showNewConversation || startProjectless || !workspacePath.trim() || connection !== "connected") {
      setStartFolderGone(undefined);
      return;
    }
    let current = true;
    const path = workspacePath;
    // "No such file" (2) or "path not found" (3), on Linux or Windows; any other
    // refusal leaves the folder to the Agents, which say their own.
    callAgentd<ListFoldersResponse>("folder.list", { path })
      .then(() => { if (current) setStartFolderGone(undefined); })
      .catch((cause) => { if (current) setStartFolderGone(/\(os error [23]\)/.test(cause instanceof Error ? cause.message : String(cause)) ? path : undefined); });
    return () => { current = false; };
  }, [showNewConversation, startProjectless, workspacePath, connection]);
  const [startNudge, setStartNudge] = useState(0);
  /**
   * The start page, from New session, Ctrl+N or a project's +: the composer
   * takes the keyboard, and whatever is missing draws the eye once more.
   */
  function openNewConversation(options: { nudge?: boolean } = {}) {
    setNewConversationOpen(true);
    setView("conversation");
    requestAnimationFrame(() => document.querySelector<HTMLTextAreaElement>(".new-conversation textarea")?.focus());
    if (options.nudge !== false && startBlocker) setStartNudge((count) => count + 1);
  }
  const selectedLaunchModels = selectedTransportDescriptor?.models ?? selectedAgentDescriptor?.models ?? [];
  const approval = approvals[0];
  const approvalParentId = approval ? sideConversations.parentOf(approval.request.sessionId) : undefined;
  // The desktop tools' approvals, worded in English by the host, in the reader's language.
  const approvalShown = approval ? desktopToolApproval(locale, approval.request) : undefined;
  const approvalSession = approval ? durableState?.sessions.find((saved) => saved.sessionId === (approvalParentId ?? approval.request.sessionId)) : undefined;
  const approvalAgent = approvalSession ? displayAgents.find((agent) => agent.id === approvalSession.agent) : undefined;
  const approvalAgentName = approvalAgent?.name ?? approvalSession?.agent ?? "Agent";
  const selectedReasoningEfforts = launchReasoningEfforts(selectedAgentDescriptor, selectedModel, selectedTransport);
  // Claude Code's own agent and output style for this folder, asked while the
  // start page is up.
  // An Agent that lists no route to choose (Grok Build) is asked with none, as it is created (asked as `native`, Grok Build's agent profiles were refused).
  // What the Agent menu read beside a row is there at once when that Agent is chosen.
  const startChoicesRead = useMemo<StartChoicesRead>(() => new Map(), []);
  const startChoices = useStartChoices({ agent: selectedAgent, transport: transportMustBeChosen(selectedAgentDescriptor) ? selectedTransport : undefined, workspacePath: startProjectless ? "" : workspacePath,
    // Not read in a folder that is not there: Claude Code could not start in it.
    enabled: showNewConversation && connection === "connected" && (startProjectless || startFolderGone !== workspacePath), known: startChoicesRead });
  // The other Agents' own choices, read while the Agent menu is open: it shows
  // them beside each Agent's row, not only the chosen one's (picking an Agent closed the menu, so its choices showed only
  // once it was opened again).
  const [agentMenuOpen, setAgentMenuOpen] = useState(false);
  const besideRead = (agent: AgentKind) => ({ agent, transport: launchTransportOf(agent), workspacePath: startProjectless ? "" : workspacePath,
    enabled: agentMenuOpen && agent !== selectedAgent && showNewConversation && connection === "connected" && (startProjectless || startFolderGone !== workspacePath), known: startChoicesRead });
  const claudeBeside = useStartChoices(besideRead("claude"));
  const antigravityBeside = useStartChoices(besideRead("antigravity"));
  const grokBeside = useStartChoices(besideRead("grok"));
  // The panel beside the Agent says why the folder's agents could not be read
  // (startSettingsOf); the style is offered once they are.
  const startStyleOption = startChoices.options.find((option) => option.id === STYLE_OPTION);
  const activeComposerConfigOptions = composerConfigOptions(session?.snapshot.configOptions ?? []);
  const activeSessionOtherOptions = nonComposerConfigOptions(session?.snapshot.configOptions ?? []);
  // What the conversation runs as: the mode its host was held to when it
  // started, where Synchord held it, else Muse's own setting (a
  // plain model held off showed Contributor from the setting alone).
  const readMuseSettings = useCallback((sessionId: string, settings: SessionAgentSettings) => {
    museContributorReadAt.current = { sessionId, at: Date.now() };
    setMuseContributor({ sessionId, on: museRunsAsContributor(settings) });
  }, []);
  // Muse's contributor mode is Muse's own and can change in its terminal: a
  // live Muse conversation shown reads it again, a minute apart at most.
  const museLiveId = session?.agent.id === "muse" && session.snapshot.transport === "msp" && liveSessionIds.has(session.snapshot.sessionId) ? session.snapshot.sessionId : undefined;
  useEffect(() => {
    const last = museContributorReadAt.current;
    if (!museLiveId || (last.sessionId === museLiveId && Date.now() - last.at < 60_000)) return;
    museContributorReadAt.current = { sessionId: museLiveId, at: Date.now() };
    callAgentd<SessionAgentSettings>("session.agentSettings.read", { sessionId: museLiveId }).then((settings) => readMuseSettings(museLiveId, settings)).catch(() => undefined);
  }, [museLiveId, readMuseSettings]);
  const activePermissionMode = session?.snapshot.configOptions.find((option) => option.id === "permission_mode")?.currentValue;
  // Not Claude-only: Codex ACP advertises agent-full-access and Antigravity ACP
  // advertises yolo, and both switch off the same boundary. See dangerousConfig.
  // Ask about every option rather than guessing which id carries the mode.
  // Claude ACP normalises to permission_mode, but Codex advertises
  // mode/collaboration_mode and Antigravity advertises mode, so reading only
  // permission_mode left agent-full-access and yolo with a confirmation on
  // selection and no warning at all while they were active.
  // Only three of the five Agents report both numbers; for the other two this
  // is `undefined` and the control is absent rather than empty or estimated.
  const contextReading = latestContextUsage(session?.snapshot.contextUsage, events);
  // An Agent's announcements (Grok Build's) open no turn: they sit above the
  // composer until put away.
  const [dismissedIds, setDismissedIds] = useState<string[]>(() => dismissedAnnouncements());
  const announcements = useMemo(() => announcementsOf(events).filter((announcement) => !dismissedIds.includes(announcement.id)), [events, dismissedIds]);
  const dangerousModeKey = dangerousConfigKey(session?.agent.id, session?.snapshot.configOptions ?? []);
  const dangerousModeActive = dangerousModeKey.length > 0;
  // Antigravity's documents take a review: the comments on them wait here.
  const reviewComments = session ? artifactComments[session.snapshot.sessionId] ?? [] : [];
  const artifactReview: ArtifactReview | undefined = session?.agent.id === "antigravity" && session.snapshot.transport === "antigravity_server" ? {
    pending: reviewComments,
    add: (comment) => {
      const sessionId = session.snapshot.sessionId;
      artifactCommentSerial.current += 1;
      const id = `comment-${artifactCommentSerial.current}`;
      setArtifactComments((all) => ({ ...all, [sessionId]: [...(all[sessionId] ?? []), { ...comment, id }] }));
    },
    approve: (name) => void submitArtifactReview("approve", name),
  } : undefined;
  const launchConfigOptions: SessionConfigOption[] = [];
  if (selectedLaunchCapabilities.includes("model_selection")) launchConfigOptions.push({
    id: "model", name: uiText.workbench.model, currentValue: selectedModel, changeBehavior: "live",
    choices: selectedLaunchModels.length ? [{ value: "", name: uiText.workbench.agentDefault }, ...launchModelChoices(selectedAgentDescriptor, selectedTransportDescriptor, selectedModel)] : [],
  });
  // Claude Code lists Ultracode among a model's efforts where the model can
  // run it; from 2.1.329 it is a switch beside them, at any effort.
  const launchUltracode = selectedAgent === "claude" && selectedReasoningEfforts.includes(ULTRACODE);
  const launchEfforts = launchUltracode ? selectedReasoningEfforts.filter((effort) => effort !== ULTRACODE) : selectedReasoningEfforts;
  // Remembered from before the switch, `ultracode` as an effort is xhigh with it on.
  const launchEffort = launchUltracode && selectedReasoningEffort === ULTRACODE ? "xhigh" : selectedReasoningEffort;
  const launchUltracodeOn = launchUltracode && (selectedUltracode || selectedReasoningEffort === ULTRACODE);
  if (selectedLaunchCapabilities.includes("reasoning_effort") && launchEfforts.length) launchConfigOptions.push({
    id: "reasoning_effort", name: uiText.workbench.reasoningEffort, currentValue: launchEffort, changeBehavior: "live",
    choices: [{ value: "", name: uiText.workbench.agentDefault }, ...launchEfforts.map((effort) => ({ value: effort, name: effort }))],
  });
  if (launchUltracode) launchConfigOptions.push({
    id: "ultracode", name: "Ultracode", currentValue: launchUltracodeOn ? "on" : "off", changeBehavior: "live",
    choices: [{ value: "off", name: "Off" }, { value: "on", name: "On" }],
  });
  // Claude Code's output style, chosen here and changed in the conversation too.
  if (startStyleOption) launchConfigOptions.push({ ...startStyleOption, changeBehavior: "live" });
  // Fast mode, which a conversation's model menu has and the start page did not: Codex's and Claude Code's, in the words their conversations give it. Which
  // models and plans have it is known once the conversation starts (START_FAST).
  const launchFast = selectedAgent === "codex" || selectedAgent === "claude";
  if (selectedAgent === "codex" || selectedAgent === "claude") launchConfigOptions.push({
    id: "fast_mode", name: "Fast mode", description: START_FAST[selectedAgent], category: "model", currentValue: selectedFast ? "on" : "off", changeBehavior: "live",
    choices: [{ value: "off", name: "Off" }, { value: "on", name: "On" }],
  });
  // The Orchestrator's plan and execution models, each with its effort, from the Agent's
  // other models: two of them, or one at two efforts (`orchestratorPair.ts`).
  const orchestratorFamilies = selectedAgent === "antigravity" && selectedModel === "Orchestrator"
    ? selectedLaunchModels.filter((model) => model !== "Orchestrator" && !model.startsWith("Orchestrator (")) : [];
  if (orchestratorFamilies.length >= 2) {
    const source = selectedTransportDescriptor ?? selectedAgentDescriptor;
    const families = catalogModelChoices(source ? { ...source, models: orchestratorFamilies } : undefined);
    const efforts = (model?: string) => model ? launchReasoningEfforts(selectedAgentDescriptor, model, selectedTransport) : [];
    const stage = (model: string, name: string, description: string, effortId: string, effortName: string, effortDescription: string) => {
      launchConfigOptions.push({ id: model, name, description, category: "model", currentValue: orchestratorChoices[model] ?? "", changeBehavior: "live",
        choices: [{ value: "", name: uiText.workbench.agentDefault }, ...families] });
      const tiers = efforts(orchestratorChoices[model]);
      if (tiers.length > 1) launchConfigOptions.push({ id: effortId, name: effortName, description: effortDescription, category: "model", currentValue: orchestratorChoices[effortId] ?? "", changeBehavior: "live",
        choices: [{ value: "", name: uiText.workbench.agentDefault }, ...tiers.map((tier) => ({ value: tier, name: tier }))] });
    };
    stage("orchestrator_plan_model", "Plan model", "Choose the Antigravity model that plans and reviews each Orchestrator turn",
      "orchestrator_plan_effort", "Plan reasoning effort", "Choose the reasoning effort for the Orchestrator's plan model");
    stage("orchestrator_execution_model", "Execution model", "Choose the Antigravity model that carries out each Orchestrator plan",
      "orchestrator_execution_effort", "Execution reasoning effort", "Choose the reasoning effort for the Orchestrator's execution model");
  }
  const skills = useSessionSkills(connection === "connected" && session && liveSessionIds.has(session.snapshot.sessionId) ? session.snapshot.sessionId : undefined,
    toolsExtensionsOpen || Boolean(selectedSkill) || prompt.startsWith("/") || prompt.startsWith("$") || Boolean(session && promptQueues[session.snapshot.sessionId]?.some((q) => q.skill)), skillsChanges);
  const skillCanSteer = skills.data?.supportsSteering === true;
  const draftSkill = skillDraft(prompt, selectedSkill, skills.data).skill;
  // A reply the Agent began after a background task is not a turn of the
  // user's to steer into: what they type while it runs queues behind it. A step Codex takes toward its goal is its own native turn, and
  // steering reaches it as in Codex.
  const turnRefusesSteering = Boolean(turn && conversationTurns.find((item) => item.turnId === turn.turnId)?.origin?.type === "background_task");
  const steerableTurn = turnRefusesSteering ? undefined : turn;
  const canSteer = canSteerTurn(session?.snapshot, steerableTurn) && (!draftSkill || skillCanSteer);
  // Grok Build takes words alone into a running turn; pictures with them wait
  // for the next turn instead.
  const picturesWait = Boolean(turn) && pendingAttachments.length > 0 && session?.snapshot.transport === "acp";
  const submitMode = (draftSkill && turn && !canSteer) || turnRefusesSteering || picturesWait ? "queue" : followUpSubmit(composerSubmit(session?.snapshot, turn), followUp);
  function selectSkill(skill: SessionSkill, fromSlash = false) {
    if ((startingTurnRef.current && submittingSessionId === activeSessionIdRef.current) || skill.invocation.reference.sessionId !== activeSessionIdRef.current) return;
    setSelectedSkill(skill);
    if (fromSlash) setPrompt("");
    setToolsExtensionsOpen(false);
  }

  // One list for commands, Synchord's own equivalents and skills, filtered by
  // the leading token. Nothing here reads a catalog: the skills are the ones
  // this conversation already read when the token started.
  const historyAvailable = Boolean(session && historyAgents.some((agent) => agent.id === session.agent.id));
  // The commands the interface carries out: one whose page is not drawn yet
  // is neither listed nor resolved (handledByInterface).
  const interfaceCommands = useMemo(() => session ? session.snapshot.commands.filter((command) => handledByInterface(session.agent.id, command.action)) : [],
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the commands and the Agent are what it reads
    [session?.snapshot.commands, session?.agent.id]);
  // What an Agent's conversations list, kept for its page in Settings when none is open (agentCommandMemory).
  const sessionAgentId = session?.agent.id;
  const sessionCommands = session?.snapshot.commands;
  useEffect(() => { if (sessionAgentId && sessionCommands) rememberAgentCommands(sessionAgentId, sessionCommands); }, [sessionAgentId, sessionCommands]);
  const menuEntries = useMemo(() => session ? composerMenuEntries({
    agentId: session.agent.id,
    commands: interfaceCommands,
    configOptions: session.snapshot.configOptions,
    skills: skills.data?.entries,
    historyAvailable,
    copy: uiText.commandMenu.desktop,
    describe: (description) => agentCommandDescription(locale, description),
  }) : [], [session, interfaceCommands, skills.data, historyAvailable, uiText, locale]);
  const menuQuery = session && !selectedSkill && !submittingPrompt && menuDismissedFor !== prompt ? composerMenuQuery(prompt) : undefined;
  const shellDraft = Boolean(session) && !selectedSkill && isShellPrompt(prompt);
  const oneTurnDraft = useMemo(() => session && !selectedSkill && prompt.trimStart().startsWith("/")
    ? oneTurnModel(prompt.trim(), session.snapshot.commands, session.snapshot.configOptions) : undefined,
  [prompt, selectedSkill, session?.snapshot.commands, session?.snapshot.configOptions]);
  const menuItems = menuQuery ? filterComposerMenu(menuEntries, menuQuery) : [];
  const menuActive = menuItems.find((entry) => entry.key === menuActiveKey) ?? menuItems[0];
  const menuSkills = menuQuery && !skills.data && (skills.loading || skills.error) ? { loading: skills.loading, error: skills.error, refresh: skills.refresh } : undefined;
  const menuOpen = Boolean(menuQuery && (menuItems.length > 0 || menuSkills || menuQuery.text));
  // The slots stay while the box holds the command that opened them.
  const presetsShown = Boolean(session && presetsOpen && /^\/(presets|prompts)$/i.test(prompt.trim()));
  useEffect(() => { if (presetsOpen && !presetsShown) setPresetsOpen(false); }, [presetsOpen, presetsShown]);
  useEffect(() => { setMenuActiveKey(undefined); }, [menuQuery?.marker, menuQuery?.text]);
  // An `@` mention at the caret: the workspace's files and folders for it.
  const mention = session && !selectedSkill && !submittingPrompt && !menuOpen && mentionDismissedFor !== prompt
    ? mentionAt(prompt, Math.min(composerCaret, prompt.length)) : undefined;
  const fileSuggestions = useFileSuggestions(mention ? session?.snapshot.sessionId : undefined, mention?.query);
  // Antigravity's own references beside the files, in the same menu: its past conversations, terminals and rules.
  const offersReferences = session?.agent.id === "antigravity";
  const contextReferences = useContextReferences(mention && offersReferences ? session?.snapshot.sessionId : undefined, mention?.query);
  const mentionList = mentionEntries(fileSuggestions.suggestions, offersReferences ? contextReferences.candidates : undefined);
  const mentionOpen = Boolean(mention);
  const mentionIndex = Math.min(mentionActive, Math.max(0, mentionList.length - 1));
  const references = session ? chosenReferences[session.snapshot.sessionId] ?? [] : [];
  useEffect(() => { setMentionActive(0); }, [mention?.start, mention?.query]);
  useEffect(() => {
    if (mentionDismissedFor !== undefined && prompt !== mentionDismissedFor) setMentionDismissedFor(undefined);
  }, [prompt, mentionDismissedFor]);
  /** The chosen file in place of the mention, the caret after it. */
  function chooseMention(suggestion: FileSuggestion) {
    if (!mention) return;
    const { text, caret } = insertMention(prompt, mention, suggestion);
    setPrompt(text);
    setComposerCaret(caret);
    const field = composerFieldRef.current;
    if (field) requestAnimationFrame(() => { field.focus(); field.setSelectionRange(caret, caret); });
  }
  /**
   * One of Antigravity's references for the next message: the `@` and what
   * was typed after it give way to it, and it waits beside the attachments
   * until the message goes, an item of its own as Antigravity takes it. A
   * past conversation too large to attach is not taken; its row says why.
   */
  function chooseReference(candidate: ContextMentionCandidate) {
    if (!mention || !session || (candidate.kind === "conversation" && candidate.oversized)) return;
    const reference = referenceOf(candidate);
    if (!reference) return;
    const sessionId = session.snapshot.sessionId;
    const at = mention.start;
    setReferences(sessionId, [...references.filter((each) => each.key !== reference.key), reference]);
    setPrompt(prompt.slice(0, at) + prompt.slice(at + 1 + mention.query.length));
    setComposerCaret(at);
    const field = composerFieldRef.current;
    if (field) requestAnimationFrame(() => { field.focus(); field.setSelectionRange(at, at); });
  }
  function chooseMentionEntry(entry: MentionEntry | undefined) {
    if (entry?.type === "file") chooseMention(entry.suggestion);
    else if (entry?.type === "reference") chooseReference(entry.candidate);
  }
  function setReferences(sessionId: string, next: ChosenReference[]) {
    setChosenReferences((current) => {
      const kept = { ...current };
      if (next.length > 0) kept[sessionId] = next; else delete kept[sessionId];
      return kept;
    });
  }
  // Escape closes the menu for the text it was pressed on; any edit after
  // that, including deleting the slash and typing it again, reopens it.
  useEffect(() => {
    if (menuDismissedFor !== undefined && prompt !== menuDismissedFor) setMenuDismissedFor(undefined);
  }, [prompt, menuDismissedFor]);

  /**
   * A bare configuration command: an off/on setting (Codex and Claude Code's
   * fast mode) is toggled as the TUIs do, anything else opens its control.
   */
  function configureFromCommand(configId: string) {
    setPrompt("");
    const option = session?.snapshot.configOptions.find((candidate) => candidate.id === configId);
    if (!option) { setError(uiText.toolsExtensions.configUnavailable); return; }
    const values = option.choices.map((choice) => choice.value).sort().join(",");
    if (values === "off,on") { void setSessionConfigOption(configId, option.currentValue === "on" ? "off" : "on"); return; }
    openConfigPicker(configId);
  }

  function openConfigPicker(configId: string) {
    const target = composerModeOptions(session?.snapshot.configOptions ?? []).some((option) => option.id === configId) ? "mode" : "config";
    setPickerRequest((current) => ({ target, configId, serial: (current?.serial ?? 0) + 1 }));
  }

  /**
   * Run a command Synchord answers itself. These open or change what the
   * desktop already has; none of them reaches the Agent.
   */
  function runComposerAction(action: ComposerAction, argument: string, name: string) {
    if (!session) return;
    const copy = uiText.commandMenu;
    const sessionId = session.snapshot.sessionId;
    if (action.type === "rename") {
      if (!argument) { setPrompt(`/${name} `); return; }
      void updateSavedSession({ sessionId, title: argument });
    } else if (action.type === "set_config") {
      if (turn) { setError(copy.waitForTurn); return; }
      void setSessionConfigOption(action.configId, action.value);
    } else if (action.type === "copy_reply") {
      const reply = [...renderedTurns].reverse().find((item) => item.assistantText.trim())?.assistantText;
      if (!reply) { setError(copy.noReply); return; }
      void navigator.clipboard.writeText(reply).then(() => setRecoveryNotice(copy.copied), reportError);
    } else if (action.type === "export") {
      const saved = durableState?.sessions.find((item) => item.sessionId === sessionId);
      if (saved) void exportSavedSession(saved, "file");
    } else if (action.type === "import_config") {
      void openConfigImport("muse", argument);
    } else if (action.type === "memory_files") {
      void openMemoryFiles();
    } else if (action.type === "muse_health") {
      setPrompt("");
      openMuseHealth();
    } else if (action.type === "muse_feedback") {
      // Sent through the running Muse Code: one opened from its record starts first.
      setPrompt("");
      void ensureLive(sessionId).then((live) => { if (live && activeSessionIdRef.current === sessionId) setMuseFeedbackFor({ sessionId, note: argument }); });
    } else if (action.type === "grok_feedback") {
      // Grok Build sends at once what it is given: written and previewed here first, sent through the running one.
      setPrompt("");
      void ensureLive(sessionId).then((live) => { if (live && activeSessionIdRef.current === sessionId) setGrokFeedbackFor({ sessionId, text: argument }); });
    } else if (action.type === "command_rules") {
      openPermissions(false, "rules");
    } else if (action.type === "folders") {
      openPermissions(false, "folders", argument);
    } else if (action.type === "new_conversation") configureNewSessionFromActive();
    else if (action.type === "show_changes") openDock("changes");
    else if (action.type === "open_extensions") setToolsExtensionsOpen(true);
    else if (action.type === "open_status") openAgentPage("usage");
    // `/resume` is about this conversation's Agent: its own history first.
    else if (action.type === "open_history") setHistoryOpen(session ? { kind: "agent", agent: session.agent.id } : { kind: "saved", show: "all" });
    // The ten slots in place of the commands; the box keeps `/presets` until one is chosen.
    else if (action.type === "presets") { setPrompt(`/${name}`); setPresetsOpen(true); setPresetActive(0); return; }
    setPrompt("");
  }
  /** A kept prompt fills the box, to send or change; an empty slot opens its editor. */
  function choosePreset(index: number) {
    const slot = promptSlots[index];
    if (!slot) { setPresetActive(index); setEditingPreset(index); return; }
    setPresetsOpen(false);
    setPrompt(slot.text);
    setComposerCaret(slot.text.length);
  }
  function keepPreset(index: number, slot: PromptSlot | null) {
    const next = promptSlots.map((each, at) => at === index ? slot : each);
    if (!writePromptSlots(next)) { setError(uiText.presets.notKept); return; }
    setPromptSlots(next);
    setEditingPreset(undefined);
  }

  /**
   * Enter or a click runs an entry that needs nothing more; Tab, or an entry
   * that needs a value, completes the text and leaves the caret after it. A
   * skill becomes the composer's token either way, as it always has.
   */
  function chooseMenuEntry(entry: ComposerMenuEntry, mode: "run" | "complete") {
    if (!session) return;
    setMenuActiveKey(undefined);
    if (entry.skill && entry.group === "skills") { selectSkill(entry.skill, true); return; }
    if (entry.unavailable) { setError(entry.unavailable); return; }
    if (mode === "complete") { setPrompt(`/${entry.name} `); return; }
    if (entry.command?.action.type === "set_config_option") {
      if (turn) { setError(uiText.commandMenu.waitForTurn); return; }
      configureFromCommand(entry.command.action.config_id);
      return;
    }
    if (entry.command?.action.type === "fork_session") { void forkConversation(); return; }
    if (entry.command?.action.type === "rewind_files" || entry.command?.action.type === "rewind_conversation") { void openRewind(); return; }
    if (entry.command?.action.type === "manage_memories") { void openMemories(); return; }
    if (entry.command?.action.type === "manage_experimental_features") { void openExperimental(); return; }
    if (entry.command?.action.type === "manage_privacy") { void openPrivacy(); return; }
    if (entry.command?.action.type === "manage_agent_settings" || entry.command?.action.type === "manage_grok_settings") { void openAgentSettings(); return; }
    if (entry.command?.action.type === "import_setup") { void openImport(); return; }
    if (entry.command?.action.type === "manage_permissions") { openPermissions(); return; }
    if (entry.command?.action.type === "manage_memory_files") { void openMemoryFiles(); return; }
    if (entry.command?.action.type === "add_directory") { openPermissions(false, "folders"); return; }
    if (entry.command?.action.type === "show_subagents") { void openSubagents(); return; }
    if (entry.command?.action.type === "open_side_conversation") { void openSide(""); return; }
    if (entry.command?.action.type === "show_working_directory") { setPrompt(""); showWorkingDirectory(); return; }
    if (entry.command?.action.type === "import_claude_setup") { void openConfigImport("claude", ""); return; }
    if (entry.command?.action.type === "import_grok_claude") { void openConfigImport("grok", ""); return; }
    if (entry.command?.action.type === "manage_goal" || requiresArgument(entry.inputHint)) { setPrompt(`/${entry.name} `); return; }
    if (entry.action) { runComposerAction(entry.action, "", entry.name); return; }
    setPrompt(`/${entry.name}`);
    void submitComposer(false);
  }

  /**
   * `/side` and `/btw`: a question on the side of this conversation, in the
   * panel, while the conversation itself may keep running. With one open
   * already the question goes to it, as a follow-up in Codex does.
   */
  async function openSide(question: string) {
    if (!session) return;
    const parent = session.snapshot.sessionId;
    const prompt = question.trim();
    // A side this window lost -- from before a reload -- is still the
    // service's, which refuses a second one; take it up instead.
    const existing = sideConversations.sides[parent]
      ?? (await sideConversations.discover(parent) ? sideConversations.viewOf(parent) : undefined);
    if (existing && !existing.ended) {
      openDock("side");
      if (!prompt) { setPrompt(""); return; }
      if (existing.runningTurnId) { setError(uiText.commandMenu.waitForTurn); return; }
      if (await sideConversations.ask(parent, prompt)) setPrompt("");
      return;
    }
    if (existing) sideConversations.forget(parent);
    if (await sideConversations.open(parent, prompt || undefined)) {
      setPrompt("");
      openDock("side");
    }
  }

  /**
   * Copy this conversation into a new one -- everything so far, or the
   * history through one finished turn -- and open it. The Agent branches its
   * own conversation too, so the fork continues from that point in both; the
   * original stays as it is.
   */
  /**
   * Codex's finished plan, as its terminal asks "Implement this plan?": one press, never resent; the service switches the mode
   * and begins the turn itself. A fresh conversation is opened once it is
   * made; one a failed start may have left is offered to look at.
   */
  async function decidePlan(decision: SessionPlanDecision) {
    const plan = session?.snapshot.pendingPlan;
    if (!session || !plan || planDeciding) return;
    const sessionId = session.snapshot.sessionId;
    const before = new Set((durableState?.sessions ?? []).map((saved) => saved.sessionId));
    setPlanDeciding({ sessionId, decision });
    setPlanFailure(undefined);
    try {
      const reply = await callAgentd<DecideSessionPlanResponse>("session.plan.decide", { sessionId, planId: plan.planId, decision } satisfies DecideSessionPlanParams);
      if (reply.snapshot.sessionId === sessionId) {
        setSession((current) => current && current.snapshot.sessionId === sessionId ? { ...current, snapshot: reply.snapshot } : current);
      } else {
        const state = await callAgentd<GetDurableStateResponse>("state.snapshot", {});
        setDurableState(state);
        const fresh = state.sessions.find((saved) => saved.sessionId === reply.snapshot.sessionId);
        if (fresh) await openSavedSession(fresh);
      }
    } catch (cause) {
      const state = await callAgentd<GetDurableStateResponse>("state.snapshot", {}).catch(() => undefined);
      if (state) setDurableState(state);
      const made = decision === "implement_fresh" ? (state?.sessions ?? []).filter((saved) => !before.has(saved.sessionId)).map((saved) => saved.sessionId) : [];
      setPlanFailure({ sessionId, message: cause instanceof Error ? cause.message : String(cause), made });
    } finally {
      setPlanDeciding(undefined);
    }
  }

  /**
   * Fork through a turn, or the latest. The rewind dialog's continuing is
   * told of a refusal (`throws`) and says it there, instead of closing as if
   * the new conversation had opened.
   */
  async function forkConversation(turnId?: string, draft?: string, throws = false) {
    if (!session) return;
    const refuse = (message: string) => { if (throws) throw new Error(message); setError(message); };
    if (turn) { refuse(uiText.fork.waitForTurn); return; }
    // Antigravity refuses a fork through its first subagent: said at once,
    // in the reader's words, not after the service's refusal.
    const rendered = renderedTurns;
    const unforkable = firstUnforkableTurn(session.agent.id, rendered);
    if (unforkable !== undefined) {
      const at = turnId ? rendered.findIndex((item) => item.turnId === turnId) : rendered.length - 1;
      if (at >= unforkable) { refuse(unforkable > 0 ? uiText.fork.afterSubagent : uiText.fork.subagentEver); return; }
    }
    // The Agent branches its own conversation, so it has to be running.
    if (!(await ensureLive(session.snapshot.sessionId))) return;
    try {
      const params: ForkSessionParams = { sessionId: session.snapshot.sessionId, ...(turnId ? { turnId: turnId as never } : {}) };
      const forked = (await callAgentd<ForkSessionResponse>("session.fork", params)).session;
      setPrompt("");
      setDurableState((current) => current ? { ...current, sessions: [...current.sessions.filter((item) => item.sessionId !== forked.sessionId), forked] } : current);
      if (await openSavedSession(forked)) {
        setRecoveryNotice(uiText.fork.opened);
        if (draft) setPrompt(draft);
      }
    } catch (cause) {
      if (throws) throw cause;
      reportError(cause);
    }
  }
  /**
   * `/rewind`, or Rewind on one of the user's messages: its dialog restores
   * the files to before that message and can continue from there. Typed, it
   * goes back to before the latest message the user sent to the Agent: not
   * a command, nor a `!` command Synchord ran, which no Agent holds (Codex
   * runs its own, and rewinds across them). The
   * checkpoints and the rewind are the running Agent's, so a conversation
   * opened from its record, or idle long enough to give its Agent up,
   * starts first.
   */
  async function openRewind(turnId?: string) {
    if (!session) return;
    if (turn) { setError(uiText.rewind.waitForTurn); return; }
    const sessionId = session.snapshot.sessionId;
    const rewound = rewoundTurnIds(events);
    const codex = session.agent.id === "codex";
    const target = turnId ?? [...renderedTurns].reverse().find((item) => !item.origin && !item.prompt.startsWith("/")
      && !item.synchordShell && (codex || !isShellPrompt(item.prompt)) && !rewound.has(item.turnId))?.turnId;
    if (!target) { setError(uiText.rewind.nothing); return; }
    setPrompt("");
    if (await ensureLive(sessionId) && activeSessionIdRef.current === sessionId) setRewindTurnId(target);
  }
  /**
   * `/cd <folder>`: the conversation goes on in another folder, its Agent's
   * own conversation kept (session.changeDirectory, which resumes one not
   * running itself). The folder is written as the conversation's side names
   * it (`typedDirectory`); one of no project is added as one once the person
   * says so (its -32055).
   */
  async function changeDirectory(argument: string): Promise<boolean> {
    if (!session) return false;
    const sessionId = session.snapshot.sessionId;
    const typed = typedDirectory(argument, pathSide(session.snapshot.workspacePath));
    if (!typed) { setError(uiText.workbench.commandUsage("/cd <path>")); return false; }
    if (typed.kind === "refused") { setError(uiText.directory[typed.reason]); return false; }
    let path = typed.path;
    if (typed.kind === "windows") {
      // The host names a Windows folder as WSL does; one it cannot name is said.
      const mapped = await agentWorkspacePath(path, "wsl");
      if (mapped.ok) path = mapped.path;
      else if (mapped.message) { setError(mapped.message); return false; }
    }
    try {
      await moveConversation(sessionId, path, false);
      return true;
    } catch (cause) {
      if (rpcFailure(cause instanceof Error ? cause.message : String(cause)).code === DIRECTORY_NOT_A_PROJECT) {
        setDirectoryAsk({ sessionId, path });
        return true;
      }
      reportError(cause);
      return false;
    }
  }
  /** The move, then the folder in view, the sidebar's grouping, and a line saying where. A refusal is thrown. */
  async function moveConversation(sessionId: string, path: string, addProject: boolean) {
    const params: ChangeConversationDirectoryParams = { sessionId, path, ...(addProject ? { addProject: true } : {}) };
    const moved = await callAgentd<ChangeConversationDirectoryResponse>("session.changeDirectory", params);
    setSession((current) => current && current.snapshot.sessionId === moved.sessionId
      ? { ...current, snapshot: { ...current.snapshot, workspacePath: moved.workspacePath, workspaceRoot: moved.workspaceRoot } } : current);
    setDurableState(await callAgentd<GetDurableStateResponse>("state.snapshot", {}));
    if (activeSessionIdRef.current === moved.sessionId) {
      setRecoveryNotice(moved.projectAdded ? uiText.directory.movedNewProject(moved.workspacePath) : uiText.directory.moved(moved.workspacePath));
    }
  }
  /**
   * `/import`: Claude Code's own, or Muse Code's through Synchord, and Grok
   * Build's `/import-claude` through Synchord: a preview first and nothing
   * written until confirmed. Each reads the running Agent's folder and
   * settings, so one opened from its record starts first.
   */
  async function openConfigImport(agent: ConfigImportAgent, argument: string, keepPrompt = false) {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    if (!keepPrompt) setPrompt("");
    if (await ensureLive(sessionId) && activeSessionIdRef.current === sessionId) {
      setConfigImportFor({ sessionId, agent, source: importSource(agent, argument) });
    }
  }
  /** `/pwd`: where the conversation works now. */
  function showWorkingDirectory() {
    if (session) setRecoveryNotice(uiText.directory.workingIn(session.snapshot.workspacePath));
  }
  /**
   * `/memories`: Codex's memory settings, in a dialog, never a prompt (C7).
   * They are read from the conversation's live Codex, so one opened from its
   * record starts first. Asked for from elsewhere than the composer, the
   * composer keeps what is in it.
   */
  /** `/experimental`: Codex's features in beta, switched in its config.toml. */
  async function openExperimental(keepPrompt = false) {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    if (!keepPrompt) setPrompt("");
    if (await ensureLive(sessionId)) setExperimentalFor(sessionId);
  }
  /** `/privacy`: whether xAI keeps and trains on the person's Grok Build coding data. */
  async function openPrivacy(keepPrompt = false) {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    if (!keepPrompt) setPrompt("");
    if (await ensureLive(sessionId)) setPrivacyFor(sessionId);
  }
  /** `/settings` or `/config`: the Agent's own settings window (Claude Code's, Muse Code's, Antigravity's, Grok Build's config.toml). */
  async function openAgentSettings(keepPrompt = false, argument = "") {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    if (!keepPrompt) setPrompt("");
    setAgentSettingsQuery(argument.split("=")[0]?.trim() ?? "");
    if (await ensureLive(sessionId)) setAgentSettingsFor(sessionId);
  }
  /** `/import`: Claude Code's setup, imported into Codex as chosen. */
  async function openImport(keepPrompt = false) {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    if (!keepPrompt) setPrompt("");
    if (await ensureLive(sessionId)) setImportFor(sessionId);
  }
  async function openMemories(keepPrompt = false) {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    if (!keepPrompt) setPrompt("");
    if (await ensureLive(sessionId)) setMemoriesFor(sessionId);
  }
  /**
   * `/permissions`: an Agent's own permission rules -- Claude Code's settings
   * files, Antigravity's global list, Grok Build's config.toml, and Codex's
   * .rules files through `/rules` -- edited where that Agent keeps them;
   * nothing starts, and nothing is a prompt.
   */
  function openPermissions(keepPrompt = false, tab: PermissionRulesTab = "rules", folder = "") {
    if (!session) return;
    if (!keepPrompt) setPrompt("");
    setPermissionsStart({ tab, folder });
    setPermissionsFor(session.snapshot.sessionId);
  }
  /**
   * `/memory`: the instruction files and memory of Claude Code or Grok
   * Build, as it lists them; read from the conversation's live Agent, so one
   * opened from its record starts first.
   */
  async function openMemoryFiles(keepPrompt = false) {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    if (!keepPrompt) setPrompt("");
    if (await ensureLive(sessionId)) setMemoryFilesFor(sessionId);
  }
  /**
   * `/agents`, `/agent` or `/subagents`: the conversation's Codex subagents in
   * a panel tab, never a prompt (C8). Read from the live Codex, so one opened
   * from its record starts first.
   */
  async function openSubagents(keepPrompt = false) {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    if (!keepPrompt) setPrompt("");
    if (await ensureLive(sessionId)) openDock("subagents");
  }
  /** `/doctor` for Muse Code: its health, read from the running Muse Code; one opened from its record starts first. */
  function openMuseHealth() {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    void ensureLive(sessionId).then((live) => { if (live && activeSessionIdRef.current === sessionId) setMuseHealthFor(sessionId); });
  }
  /**
   * A row of Settings → Agent opened: the page its command opens in a
   * conversation, read for the Agent itself with none open (`agent.*`), in
   * the project chosen there, over the settings window; the composer's words
   * are kept. A method that takes the folder goes to the side it is written
   * for; one that does not, to the chosen project's side, where that is not
   * the one in front. The commands in a conversation are as they were.
   */
  function openFromAgentSettings(agent: AgentKind, open: AgentPageOpen, folder?: string) {
    if (open === "open_extensions") { setToolsExtensionsFrom({ agent, workspacePath: folder }); setToolsExtensionsOpen(true); }
    else if (open === "claude_purge") { if (folder) setClaudePurgeFolder(folder); }
    else if (open === "manage_permissions" || open === "command_rules") { if (folder) setRulesFromSettings({ agent, workspacePath: folder }); }
    else setFromAgentPage({ open, page: { agent, workspacePath: folder, serviceId: folder ? sessionOtherSideService(folder, durableState?.projects, services) : undefined } });
  }
  /** The page an Agent page's row opened, as its command opens it in a conversation. */
  function agentPageDialog() {
    if (!fromAgentPage) return null;
    const { open, page } = fromAgentPage;
    const close = () => setFromAgentPage(undefined);
    const name = displayAgents.find((each) => each.id === page.agent)?.name ?? AGENT_PRODUCT_NAMES[page.agent];
    const key = `${open}:${page.agent}:${page.workspacePath ?? ""}`;
    switch (open) {
      case "manage_agent_settings":
      case "manage_grok_settings":
        return page.agent === "claude" ? <ClaudeSettingsDialog key={key} onClose={close} page={page} />
          : page.agent === "antigravity" ? <AntigravitySettingsDialog agentName={name} key={key} onClose={close} serviceId={page.serviceId} />
          : page.agent === "grok" ? <GrokSettingsDialog key={key} onClose={close} page={page} />
          : <AgentOwnSettingsDialog agentName={name} key={key} onClose={close} page={page} />;
      case "manage_experimental_features": return <ExperimentalFeaturesDialog key={key} onClose={close} page={page} />;
      case "manage_privacy": return <PrivacyDialog key={key} onClose={close} page={page} />;
      case "manage_memory_files":
      case "memory_files": return <MemoryFilesDialog agentId={page.agent} agentName={name} key={key} onClose={close} page={page} />;
      case "manage_memories": return <MemoriesDialog key={key} onClose={close} page={page} />;
      case "import_setup": return <ImportSetupDialog key={key} onClose={close} page={page} />;
      case "import_claude_setup": return <ConfigImportDialog agent="claude" agentName={IMPORT_AGENT_NAMES.claude} key={key} onClose={close} page={page} />;
      case "import_grok_claude": return <ConfigImportDialog agent="grok" agentName={IMPORT_AGENT_NAMES.grok} key={key} onClose={close} page={page} />;
      case "import_config": return <ConfigImportDialog agent="muse" agentName={IMPORT_AGENT_NAMES.muse} key={key} onClose={close} page={page} />;
      case "muse_health": return <MuseHealthDialog key={key} onClose={close} page={page} />;
      default: return null;
    }
  }
  function rewindDialog() {
    if (!session || !rewindTurnId) return null;
    const index = conversationTurns.findIndex((item) => item.turnId === rewindTurnId);
    const message = conversationTurns[index]?.prompt ?? "";
    // Continuing is a fork through the last turn before it that the Agent
    // still holds (one a rewind took out is refused): the first message has none.
    const rewound = rewoundTurnIds(events);
    const before = conversationTurns.slice(0, Math.max(index, 0)).reverse().find((item) => !rewound.has(item.turnId))?.turnId;
    return <RewindDialog canContinue={Boolean(before && canFork)} message={message} onClose={() => setRewindTurnId(undefined)}
      onContinue={() => forkConversation(before, message, true)} onRewound={(prefill) => setPrompt(prefill)}
      rewindsInPlace={Boolean(session.snapshot.rewindsConversation)} sessionId={session.snapshot.sessionId} turnId={rewindTurnId}
      // Antigravity restores its files with the conversation (rewindsFilesWithConversation), not by a command of its own.
      keepsFiles={session.snapshot.rewindsFilesWithConversation || session.snapshot.commands.some((command) => command.action.type === "rewind_files") ? undefined : session.agent.name} />;
  }
  /**
   * `/goal`: give the Agent a goal it keeps working toward on its own, or
   * pause, resume or clear it. A session action, never a prompt; it runs at
   * once, mid-turn included, because pausing is how a running goal stops.
   */
  async function manageGoal(argument: string): Promise<boolean> {
    if (!session) return false;
    const action = goalAction(argument);
    if (!action) { setError(uiText.goal.usage); return false; }
    if (!(await ensureLive(session.snapshot.sessionId))) return false;
    try {
      const params: SetSessionGoalParams = { sessionId: session.snapshot.sessionId, action };
      await callAgentd<SetSessionGoalResponse>("session.setGoal", params);
      setError(undefined);
      return true;
    } catch (cause) {
      reportError(cause);
      return false;
    }
  }
  const canFork = Boolean(session && !turn && connection === "connected" && !session.unavailableReason
    && session.snapshot.commands.some((command) => command.action.type === "fork_session"));
  const canRewind = Boolean(session && !turn && connection === "connected" && !session.unavailableReason
    && session.snapshot.commands.some((command) => command.action.type === "rewind_files" || command.action.type === "rewind_conversation"));

  function handleComposerKeyDown(event: ReactKeyboardEvent<HTMLTextAreaElement>) {
    // An input method's Enter confirms its own candidate, not a menu entry.
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    composerFieldRef.current = event.currentTarget;
    if (mentionOpen) {
      const count = mentionList.length;
      const bare = !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey;
      if ((event.key === "ArrowDown" || event.key === "ArrowUp") && count > 0) {
        setMentionActive((mentionIndex + (event.key === "ArrowDown" ? 1 : -1) + count) % count);
      } else if (event.key === "Escape") setMentionDismissedFor(prompt);
      else if ((event.key === "Enter" || event.key === "Tab") && bare && count > 0) chooseMentionEntry(mentionList[mentionIndex]);
      else return;
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (presetsShown) {
      const bare = !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey;
      const digit = bare ? slotOfKey(event.key) : undefined;
      if (digit !== undefined) choosePreset(digit);
      else if (event.key === "ArrowDown" || event.key === "ArrowUp") setPresetActive((presetActive + (event.key === "ArrowDown" ? 1 : -1) + promptSlots.length) % promptSlots.length);
      else if (event.key === "Enter" && bare) choosePreset(presetActive);
      else if (event.key === "Escape") setPresetsOpen(false);
      else return;
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (!menuOpen) return;
    const plain = !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey;
    const index = menuActive ? menuItems.indexOf(menuActive) : -1;
    if ((event.key === "ArrowDown" || event.key === "ArrowUp") && menuItems.length > 0) {
      const step = event.key === "ArrowDown" ? 1 : -1;
      setMenuActiveKey(menuItems[(index + step + menuItems.length) % menuItems.length].key);
    } else if (event.key === "Escape") setMenuDismissedFor(prompt);
    else if ((event.key === "Enter" || event.key === "Tab") && plain && menuActive) chooseMenuEntry(menuActive, event.key === "Tab" ? "complete" : "run");
    else return;
    event.preventDefault();
    event.stopPropagation();
  }
  const sessionQueue = session ? promptQueues[session.snapshot.sessionId] ?? [] : [];
  const visibleSavedSessions = useMemo(
    // A session whose transcript matches is kept even when its name does not.
    // Filtering on the title alone is what made the box able to find only how a
    // conversation opened.
    () => {
      const byName = savedSessionsFor(durableState?.sessions ?? [], sessionQuery, showArchived);
      const hitIds = Object.keys(transcriptHits);
      if (hitIds.length === 0) return byName;
      const seen = new Set(byName.map((entry) => entry.sessionId));
      const extra = (durableState?.sessions ?? []).filter(
        (entry) => !seen.has(entry.sessionId) && !entry.attachedToSessionId && transcriptHits[entry.sessionId] && (showArchived || !entry.archived),
      );
      return [...byName, ...extra];
    },
    [durableState?.sessions, sessionQuery, showArchived, transcriptHits],
  );
  // The person's sections lead the list, each in the order they gave
  // it; the rest go under the project each is listed in, as before.
  const sectionsOn = organizes(durableState);
  const filedSessions = useMemo<{ sections: SectionGroup[]; rest: DurableSession[] }>(
    () => sectionsOn ? splitBySection(visibleSavedSessions, durableState?.sections ?? []) : { sections: [], rest: visibleSavedSessions },
    [sectionsOn, visibleSavedSessions, durableState?.sections],
  );
  const groupedSavedSessions = useMemo(
    () => {
      const projects = durableState?.projects ?? [];
      const names = new Map([...projects.map((project) => [project.workspacePath, projectDisplayName(project)] as const), [NO_PROJECT, uiText.sidebar.noProject] as const]);
      const groups = groupSessions(filedSessions.rest, sessionGrouping, sessionOrder, liveSessionIds, names, (saved) => listingPath(saved, projects));
      if (sessionGrouping === "workspace" && !sessionQuery.trim()) {
        for (const project of durableState?.projects ?? []) {
          if (!groups.some((group) => group.key === project.workspacePath)) groups.push({ key: project.workspacePath, label: projectDisplayName(project), sessions: [] });
        }
      }
      return groups;
    },
    [filedSessions.rest, sessionGrouping, sessionOrder, liveSessionIds, durableState?.projects, sessionQuery, uiText.sidebar.noProject],
  );

  const scrollConversationToLatest = useCallback(() => {
    followConversationRef.current = true;
    setShowConversationJump(false);
    const container = conversationScrollRef.current;
    if (container) container.scrollTop = container.scrollHeight;
  }, []);

  const updateActiveVisibleTurn = useCallback((container: HTMLDivElement) => {
    const nodes = Array.from(container.querySelectorAll<HTMLElement>("[data-turn-index]"));
    if (nodes.length === 0) {
      setActiveVisibleTurnId(undefined);
      return;
    }
    const anchor = container.scrollTop + Math.min(180, container.clientHeight * 0.3);
    let selected = nodes[0];
    for (const node of nodes) {
      if (node.offsetTop > anchor) break;
      selected = node;
    }
    setActiveVisibleTurnId(selected.dataset.turnId);
  }, []);

  const navigateToTurn = useCallback((turnId: string, index: number) => {
    const container = conversationScrollRef.current;
    const target = container?.querySelector<HTMLElement>(`[data-turn-index="${index}"]`);
    if (!container || !target) return;
    followConversationRef.current = false;
    setActiveVisibleTurnId(turnId);
    // The transcript alone moves. `scrollIntoView` also scrolls every box
    // around it that can be scrolled, and what it moved there the person
    // could not scroll back (the blank band under the composer).
    const edge = Number.parseFloat(getComputedStyle(container).scrollPaddingTop) || 0;
    container.scrollTo({ top: container.scrollTop + target.getBoundingClientRect().top - container.getBoundingClientRect().top - edge, behavior: "smooth" });
    requestAnimationFrame(() => setShowConversationJump(!isNearConversationBottom(container)));
  }, []);

  useEffect(() => {
    if (renderedTurns.length === 0) {
      setActiveVisibleTurnId(undefined);
    } else if (!renderedTurns.some((item) => item.turnId === activeVisibleTurnId)) {
      setActiveVisibleTurnId(renderedTurns.at(-1)?.turnId);
    }
  }, [activeVisibleTurnId, renderedTurns]);

  useEffect(() => {
    if (view !== "conversation") return;
    const frame = requestAnimationFrame(() => {
      const container = conversationScrollRef.current;
      if (!container) return;
      if (followConversationRef.current) {
        container.scrollTop = container.scrollHeight;
        setShowConversationJump(false);
      } else if (!isNearConversationBottom(container)) {
        setShowConversationJump(true);
      }
      updateActiveVisibleTurn(container);
    });
    return () => cancelAnimationFrame(frame);
  }, [events, conversationTurns, updateActiveVisibleTurn, view]);

  // While a turn runs they join the follow-up, queued or steered.
  async function addAttachmentFiles(files: Iterable<File>) {
    if (!session) return;
    // Files are read in the background. By the time they are, the user may
    // be in another conversation, or have added others: what was read joins
    // the draft of the conversation it was added to, never whichever one is
    // shown.
    const sessionId = session.snapshot.sessionId;
    try {
      setError(undefined);
      const before = pendingAttachmentsRef.current;
      // Images wherever the conversation's Agent says it takes them, whatever
      // its transport; it once allowed them on ACP alone.
      const read = await attachmentsFromFiles(files, before, Boolean(session.snapshot.acceptsImagePrompts), {
        agentName: sessionDisplayName ?? session.agent.name,
        native: session.snapshot.fileInputMediaTypes ?? [],
      });
      const added = read.filter((item) => !before.some((existing) => existing.id === item.id));
      if (activeSessionIdRef.current === sessionId) {
        setPendingAttachments(mergeAttachments(pendingAttachmentsRef.current, added));
      } else {
        const draft = sessionDraftsRef.current.get(sessionId);
        if (draft) sessionDraftsRef.current.set(sessionId, { ...draft, attachments: mergeAttachments(draft.attachments, added) });
      }
    } catch (cause) {
      reportError(cause);
    }
  }

  function addActiveWorkspaceReference() {
    if (!activePreviewTab) return;
    try {
      const next = activePreviewTab.image
        ? appendWorkspaceReference(pendingAttachments, activePreviewTab.path, activePreviewTab.image.mimeType, activePreviewTab.image.byteLen)
        : activePreviewTab.file
          ? appendWorkspaceReference(pendingAttachments, activePreviewTab.path, "text/plain", activePreviewTab.file.byteLen)
          : undefined;
      if (!next) return;
      setPendingAttachments(next);
      setError(undefined);
    } catch (cause) {
      reportError(cause);
    }
  }

  function setRailWidth(rail: WorkbenchRail, width: number) {
    if (rail === "left") setLeftRailWidth(width);
    else setRightRailWidth(width);
  }

  function resizeRailFromKeyboard(rail: WorkbenchRail, key: string) {
    const currentWidth = rail === "left" ? leftRailWidth : rightRailWidth;
    const width = key === "default"
      ? rail === "left" ? DEFAULT_LAYOUT_VIEW.leftWidth : DEFAULT_LAYOUT_VIEW.rightWidth
      : keyboardRailWidth(rail, currentWidth, key);
    if (width !== undefined) setRailWidth(rail, width);
  }

  function beginRailResize(rail: WorkbenchRail, clientX: number) {
    railResizeCleanupRef.current?.();
    const startingWidth = rail === "left" ? leftRailWidth : rightRailWidth;
    const onPointerMove = (event: PointerEvent) => {
      setRailWidth(rail, resizeRailWidth(rail, startingWidth, event.clientX - clientX));
    };
    const cleanup = () => {
      globalThis.removeEventListener("pointermove", onPointerMove);
      globalThis.removeEventListener("pointerup", cleanup);
      globalThis.removeEventListener("pointercancel", cleanup);
      document.body.classList.remove("rail-resizing");
      railResizeCleanupRef.current = undefined;
    };
    railResizeCleanupRef.current = cleanup;
    document.body.classList.add("rail-resizing");
    globalThis.addEventListener("pointermove", onPointerMove);
    globalThis.addEventListener("pointerup", cleanup);
    globalThis.addEventListener("pointercancel", cleanup);
  }

  function toggleRightRail() {
    if (fullViewActive) {
      setFullViewMode(false);
      setRightRailCollapsed(true);
      setRightRailForcedOpen(false);
      return;
    }
    if (effectiveRightRailCollapsed) {
      setPanelTabChosenFor(shownConversation);
      if (!dockView || !openTabs.includes(dockView)) {
        const first = openTabs[0] ?? "new";
        if (openTabs.length === 0) setOpenTabs(["new"]);
        setDockView(first);
        if (first === "files" && !activePreviewTab) setFileTreeCollapsed(false);
      }
      setRightRailCollapsed(false);
      setRightRailForcedOpen(true);
    } else {
      setRightRailCollapsed(true);
      setRightRailForcedOpen(false);
    }
  }

  function resetWorkbenchLayout() {
    resetPanelLayout(DEFAULT_WORKBENCH_LAYOUT);
    setRightRailForcedOpen(false);
  }

  /** Shows a panel view, opening its tab beside the one in view if it is not open. */
  function openDock(next: DockView) {
    setPanelTabChosenFor(shownConversation);
    if (next === "files" && !activePreviewTab) setFileTreeCollapsed(false);
    setOpenTabs((tabs) => {
      if (tabs.includes(next)) return tabs;
      // ＋ opens at the end, as a browser's does; a view opened from elsewhere
      // opens beside the tab in view.
      const at = next === "new" || !dockView ? -1 : tabs.indexOf(dockView);
      return at < 0 ? [...tabs, next] : [...tabs.slice(0, at + 1), next, ...tabs.slice(at + 1)];
    });
    setDockView(next);
    setRightRailCollapsed(false);
    if (compactRightRail) setRightRailForcedOpen(true);
  }

  /**
   * The panel over the whole workbench, or beside the conversation again. The
   * panel opens on its tab in view, or its first; the full view shows that
   * tab, not the conversation it was entered from.
   */
  function toggleFullView() {
    if (fullViewActive) {
      setFullViewMode(false);
      return;
    }
    if (!dockView || !openTabs.includes(dockView)) {
      const first = openTabs[0] ?? "new";
      if (openTabs.length === 0) setOpenTabs(["new"]);
      setDockView(first);
      if (first === "files" && !activePreviewTab) setFileTreeCollapsed(false);
    }
    setPanelTabChosenFor(shownConversation);
    setFullViewMode(true);
    setRightRailCollapsed(false);
    // Side by side again is the panel beside the conversation, at any width.
    if (compactRightRail) setRightRailForcedOpen(true);
  }

  /** Opens a tab beside the one in view without leaving it. */
  function offerTab(next: DockView) {
    setOpenTabs((tabs) => {
      if (tabs.includes(next)) return tabs;
      const at = dockView ? tabs.indexOf(dockView) : -1;
      return at < 0 ? [...tabs, next] : [...tabs.slice(0, at + 1), next, ...tabs.slice(at + 1)];
    });
  }

  panelRef.current = { open: openDock, offer: offerTab, toggleFullView };

  /** A new tab's choice takes its place, as a browser's address does. */
  function chooseFromNewTab(next: DockView) {
    setOpenTabs((tabs) => {
      if (tabs.includes(next)) return tabs.filter((tab) => tab !== "new");
      const at = tabs.indexOf("new");
      return at < 0 ? [...tabs, next] : [...tabs.slice(0, at), next, ...tabs.slice(at + 1)];
    });
    if (next === "files" && !activePreviewTab) setFileTreeCollapsed(false);
    setDockView(next);
  }

  /**
   * An address as a page of its own: typed into a new tab, in its
   * place; from the history, beside the tab in view.
   */
  async function openWebAddress(url: string, fromNewTab = true) {
    try {
      const page = await invokeHost("webPageOpen", { url });
      setPageStates((current) => ({ ...current, [page.page]: page }));
      if (fromNewTab) chooseFromNewTab(`page:${page.page}`);
      else openDock(`page:${page.page}`);
    } catch (cause) {
      reportError(cause);
    }
  }
  /** A link followed in a conversation, as a page beside it where the browser's setting says so (linkOpener.ts). */
  const followLink = useRef<(url: string) => boolean>(() => false);
  followLink.current = (url) => {
    if (!browserSettings?.linksInPanel || !/^https?:\/\//i.test(url)) return false;
    void openWebAddress(url, false);
    return true;
  };
  const openLink = useCallback((url: string) => followLink.current(url), []);

  /**
   * Lends a page to the conversation in view, as the user asked on its tab:
   * the conversation's Agent may then act on it, on its site only, each action
   * still asked for. A conversation has one page at a time.
   */
  async function lendPage(page: string) {
    if (!session || !hasConversation) return;
    const sessionId = session.snapshot.sessionId;
    const agentName = sessionDisplayName ?? session.agent.name;
    try {
      const lent = await invokeHost("webPageShare", { page, sessionId });
      if (!lent.shared) return;
      const { origin, suspended } = lent.shared;
      setLentPages((current) => ({
        ...Object.fromEntries(Object.entries(current).filter(([, entry]) => entry.sessionId !== sessionId)),
        [page]: { sessionId, agentName, origin, suspended },
      }));
    } catch (cause) {
      reportError(cause);
    }
  }

  /**
   * Text the panel hands to the composer -- an element the user pointed out on
   * a page, with their note -- after what is already there.
   */
  function appendToComposer(text: string) {
    const join = (current: string) => current.trim() ? `${current.trimEnd()}\n${text}` : text;
    if (showNewConversation) {
      setNewConversationPrompt((current) => join(current));
      return;
    }
    setPrompt(join(promptRef.current));
    requestAnimationFrame(() => document.querySelector<HTMLTextAreaElement>(".composer-wrap textarea")?.focus());
  }

  function takePageBack(page: string) {
    void invokeHost("webPageUnshare", { page }).catch(reportError);
    setLentPages((current) => { const next = { ...current }; delete next[page]; return next; });
  }

  /** The start page's project selector, as the sentence's link or the strip's chip. */
  /**
   * The start page's folder and branch, chips above the composer beside the
   * Agent (the row under the composer is the
   * conversation's).
   */
  /** The start page's side, chosen: its most recent project with it, or none yet. */
  function chooseStartSide(side: AgentEnvironment) {
    setStartSideChoice(side);
    if (startProjectless || (startProject && projectSideOf(startProject) === side)) return;
    const latest = (durableState?.projects ?? []).filter((project) => projectSideOf(project) === side)
      .sort((a, b) => b.lastOpenedAtUnixMs - a.lastOpenedAtUnixMs)[0];
    chooseStartFolder(latest?.workspacePath ?? "");
  }

  function startChips() {
    // Where the start page is one of a project's worktrees, the project's name, not its folder's.
    const place = !startProjectless && (startPlace?.kind === "primary" || startPlace?.kind === "worktree") ? startPlace : undefined;
    // A folder opened or typed in the chip is listed as a project at once, as
    // the hint's own way to add one did before the chip was the way.
    const choose = (path: string) => { if (projectAt(path)) chooseStartFolder(path); else void addProjectAt(path).catch(reportError); };
    const sideShown = projectSideChoices.find((side) => side.environment === startSide);
    return <>
      {dualStart && startSide && <StartSide disabled={creatingSession} onChoose={chooseStartSide} onConnect={connectSide} side={startSide} sides={projectSideChoices} />}
      <WorkspaceSelector disabled={creatingSession} distro={distro} look="chip" onSelect={choose} projects={startProjects} selectedPath={workspacePath}
        onManageWorktrees={place ? undefined : () => setWorktreeDialogOpen(true)}
        triggerName={place?.kind === "worktree" ? projectName(place.listing.repositoryPath) : undefined}
        withoutProject={{ chosen: startProjectless, onChoose: () => setStartProjectless(true) }}
        onNewProject={() => setNewProjectSide(startSide ?? projectSideChoices[0].environment)}
        emptyNote={sideShown ? uiText.workspacePicker.noProjectsOn(sideShown.name) : undefined} />
      {place && <StartBranch base={startBase} disabled={creatingSession} place={place} worktreeOn={startWorktreeOn}
        onBase={setStartBase} onLeaveWorktree={() => chooseStartFolder(place.listing.repositoryPath)} onManageWorktrees={() => setWorktreeDialogOpen(true)}
        onSwitched={() => { setStartBase(undefined); setPlaceRefresh((count) => count + 1); }}
        onWorktree={(on) => { setStartWorktreeOn(on); writeStartWorktree(workspacePath, on); }} />}
    </>;
  }

  /**
   * Closes a tab; the one beside it takes its place. Closing the last one
   * closes the panel (it had put a new tab in its place,
   * so only the panel button could close it); the button opens it again on a
   * new tab.
   */
  function closeDockTab(view: DockView) {
    if (view.startsWith("web:")) void invokeHost("webAppClose", { app: view.slice(4) as WebAppId }).catch(() => undefined);
    if (view.startsWith("page:")) {
      const page = view.slice(5);
      void invokeHost("webPageClose", { page }).catch(() => undefined);
      setPageStates((current) => { const next = { ...current }; delete next[page]; return next; });
      // The host takes a closed page back from whoever had it.
      setLentPages((current) => { const next = { ...current }; delete next[page]; return next; });
    }
    const at = openTabs.indexOf(view);
    const rest = openTabs.filter((tab) => tab !== view);
    setOpenTabs(rest);
    if (rest.length === 0) {
      setDockView(undefined);
      if (fullViewActive) setFullViewMode(false);
      setRightRailCollapsed(true);
      setRightRailForcedOpen(false);
      return;
    }
    if (dockView === view) setDockView(rest[Math.min(Math.max(at, 0), rest.length - 1)]);
  }

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listenHost("browser-requested", (event) => {
      if (disposed || event.sessionId !== session?.snapshot.sessionId) return;
      panelRef.current.open("browser");
    }).then((stop) => { if (disposed) stop(); else unlisten = stop; }).catch(() => undefined);
    return () => { disposed = true; unlisten?.(); };
  }, [session?.snapshot.sessionId]);

  function beginFileTreeResize(clientX: number) {
    fileTreeResizeCleanupRef.current?.();
    const startingWidth = fileTreeWidth;
    const onPointerMove = (event: PointerEvent) => {
      const result = resizeFileTree(startingWidth, event.clientX - clientX);
      setFileTreeWidth(result.width);
      setFileTreeCollapsed(result.collapsed);
    };
    const cleanup = () => {
      globalThis.removeEventListener("pointermove", onPointerMove);
      globalThis.removeEventListener("pointerup", cleanup);
      globalThis.removeEventListener("pointercancel", cleanup);
      document.body.classList.remove("rail-resizing");
      fileTreeResizeCleanupRef.current = undefined;
    };
    fileTreeResizeCleanupRef.current = cleanup;
    document.body.classList.add("rail-resizing");
    globalThis.addEventListener("pointermove", onPointerMove);
    globalThis.addEventListener("pointerup", cleanup);
    globalThis.addEventListener("pointercancel", cleanup);
  }

  function beginTerminalResize(clientY: number) {
    terminalResizeCleanupRef.current?.();
    const startingHeight = terminalHeight;
    const onPointerMove = (event: PointerEvent) => {
      const result = resizeTerminal(startingHeight, event.clientY - clientY);
      setTerminalHeight(result.height);
      setTerminalCollapsed(result.collapsed);
    };
    const cleanup = () => {
      globalThis.removeEventListener("pointermove", onPointerMove);
      globalThis.removeEventListener("pointerup", cleanup);
      globalThis.removeEventListener("pointercancel", cleanup);
      document.body.classList.remove("terminal-resizing");
      terminalResizeCleanupRef.current = undefined;
    };
    terminalResizeCleanupRef.current = cleanup;
    document.body.classList.add("terminal-resizing");
    globalThis.addEventListener("pointermove", onPointerMove);
    globalThis.addEventListener("pointerup", cleanup);
    globalThis.addEventListener("pointercancel", cleanup);
  }

  useEffect(() => {
    if (connection !== "connected" || !durableState) return;
    const current = durableState.settings;
    const preferredModel = selectedModel || undefined;
    const preferredReasoningEffort = selectedReasoningEffort || undefined;
    if (current.preferredAgent === selectedAgent
      && current.preferredModel === preferredModel
      && current.preferredReasoningEffort === preferredReasoningEffort) return;
    const params: UpdateUserSettingsParams = {
      settings: {
        preferredAgent: selectedAgent,
        preferredModel,
        preferredReasoningEffort,
        hiddenBuiltinAgents: durableState.settings.hiddenBuiltinAgents,
        builtinAgentOrder: durableState.settings.builtinAgentOrder,
      },
    };
    void callAgentd<UpdateUserSettingsResponse>("settings.update", params)
      .then((response) => setDurableState((current) => current ? {
        ...current,
        settings: response.settings,
      } : current))
      .catch(reportError);
  }, [connection, durableState?.settings, reportError, selectedAgent, selectedModel, selectedReasoningEffort]);

  useEffect(() => {
    if (!newConversationOpen) setSessionStartError(undefined);
  }, [newConversationOpen]);

  /**
   * Search what was said, not only what a session is called.
   *
   * Debounced and cancellable: every keystroke would otherwise replay every
   * session's events from the durable store. `cancelled` guards the late
   * arrival of a query the user has already typed past.
   */
  useEffect(() => {
    const needle = sessionQuery.trim();
    if (connection !== "connected" || needle.length < 2) {
      setTranscriptHits({});
      return;
    }
    let cancelled = false;
    const timer = setTimeout(() => {
      void (async () => {
        const found: Record<string, TranscriptMatch[]> = {};
        for (const saved of durableState?.sessions ?? []) {
          if (cancelled) return;
          try {
            const events = await readAllSessionEvents(saved.sessionId, (afterSeq) =>
              callAgentd<ReadSessionEventsResponse>("session.events", { sessionId: saved.sessionId, afterSeq } satisfies ReadSessionEventsParams));
            const matches = findInTranscript(events, needle);
            if (matches.length > 0) found[saved.sessionId] = matches;
          } catch {
            // A session whose events cannot be read is simply not searched.
            // Reporting it would turn typing in a filter box into an error.
          }
        }
        if (!cancelled) setTranscriptHits(found);
      })();
    }, 250);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [connection, durableState?.sessions, sessionQuery]);

  // Another Agent or route starts on its own default approval, unless the mode
  // was carried from a conversation of that same Agent and route.
  useEffect(() => {
    const carried = carriedLaunchModeRef.current;
    carriedLaunchModeRef.current = undefined;
    setSelectedPermissionMode(carried && carried.agent === selectedAgent && carried.transport === selectedTransport ? carried.mode : "");
    setAcknowledgedLaunchMode("");
  }, [selectedAgent, selectedTransport]);

  useEffect(() => {
    if (!sequentialRun) return;
    const current = currentSequentialStep(sequentialRun);
    if (!current || current.status !== "pending") return;
    const key = `${sequentialRun.id}:${current.id}`;
    if (preparingSequentialPromptRef.current === key) return;
    preparingSequentialPromptRef.current = key;
    void (async () => {
      try {
        const source = sequentialPromptSource(sequentialRun);
        const sourceEvents = source ? await readSavedSessionEvents(source.sessionId) : [];
        const agentName = source
          ? agents.find((agent) => durableState?.sessions.find((saved) => saved.sessionId === source.sessionId)?.agent === agent.id)?.name
            ?? source.sessionId
          : "";
        const prompt = buildSequentialStepPrompt(
          sequentialRun,
          source ? { agentName, sessionId: source.sessionId, events: sourceEvents } : undefined,
        );
        if (sequentialRunRef.current?.id === sequentialRun.id && !sequentialRunRef.current.preparedPrompt) {
          persistSequentialRun(bindPreparedPrompt(sequentialRunRef.current, prompt));
        }
      } catch (cause) {
        reportError(cause);
      }
    })();
  }, [agents, durableState?.sessions, persistSequentialRun, reportError, sequentialRun]);

  const observedTasks = useMemo(() => projectSessionTasks(session?.snapshot, events), [session?.snapshot, events]);
  // Conversations with an approval or a question open: a member among them
  // waits for the user.
  const waitingSessions = useMemo(() => new Set([
    ...approvals.map((pending) => pending.request.sessionId),
    ...userInputs.queue.map((pending) => pending.request.sessionId),
  ]), [approvals, userInputs.queue]);
  const activeTeam = session && activeLeadAgent ? teams[session.snapshot.sessionId] : undefined;
  const backgroundViewOpen = dockView === "background" && !effectiveRightRailCollapsed;
  // What the user looked at and cleared in the background view, by conversation.
  const backgroundShelf = useBackgroundShelf(session?.snapshot.sessionId, observedTasks, activeTeam, backgroundViewOpen);
  const backgroundSummary = summarizeBackground(observedTasks, activeTeam, waitingSessions, backgroundShelf.seen, backgroundShelf.cleared);
  const memberOf = activeLead ? { title: activeLead.title || workspaceName(activeLead.workspacePath), onOpen: () => void openSavedSession(activeLead) } : undefined;
  const lastCompletedTurn = useMemo(() => events.filter((event) => event.event.type === "turn_completed").at(-1), [events]);
  // A Codex conversation seen here is marked read where Codex Desktop reads it.
  useReadMarks(fullViewPanel ? undefined : conversationInView, session?.agent.id, lastCompletedTurn?.seq ?? 0, connection === "connected");
  // Comments on answers and diffs, kept by the service until sent as one turn; a dormant conversation opens first.
  const ensureLiveRef = useRef(ensureLive);
  ensureLiveRef.current = ensureLive;
  const feedbackState = useFeedback(session?.snapshot.sessionId, connection === "connected");
  const feedbackDrafts = useMemo(() => ({ ...feedbackState, send: async (prompt: string) => {
    const sessionId = session?.snapshot.sessionId;
    if (sessionId && await ensureLiveRef.current(sessionId)) await feedbackState.send(prompt);
  } }), [feedbackState, session?.snapshot.sessionId]);
  // Grok Build reports its writes as it makes them: the Changes panel follows them within the turn.
  const filesChangedSeq = useFilesChangedSeq(session?.snapshot.sessionId);
  // Where the conversation in view runs, the move it has not finished.
  const sessionMoves = useSessionMoves(connection === "connected");
  const activeListing = activeSaved ? listingPath(activeSaved, durableState?.projects ?? []) : undefined;
  const conversationPlace = useConversationPlace(session && !showNewConversation ? session.snapshot.workspacePath : undefined,
    activeListing && activeListing !== NO_PROJECT ? activeListing : undefined,
    connection === "connected" && !activeSaved?.projectless, placeRefresh + (lastCompletedTurn?.seq ?? 0));
  const unfinishedMove = sessionMoves.unfinished(session && !showNewConversation ? session.snapshot.sessionId : undefined);
  // Where a new conversation would run, for the start page's strip: the
  // project's main checkout or one of its Synchord worktrees.
  const startPlace = useConversationPlace(showNewConversation && !startProjectless && workspacePath ? workspacePath : undefined, undefined,
    connection === "connected", placeRefresh);
  const changeCount = useWorkspaceChangeCount(session && !showNewConversation ? session.snapshot.sessionId : undefined, lastCompletedTurn?.seq ?? 0, connection === "connected");
  const backgroundAttention = backgroundSummary.waiting.length > 0 ? uiText.workbench.panelWaiting : backgroundSummary.failed.length > 0 ? uiText.workbench.panelFailed : undefined;
  const reviewCount = reviewsOf(reviews.reviews, session?.snapshot.sessionId).implementer.length;
  // The runs of the project in view and those its conversation takes part in, or every run where no conversation is.
  const projectRuns = session && !showNewConversation
    ? runsInView(runs.runs, session.snapshot.sessionId, runFolders(session.snapshot, durableState?.sessions.find((saved) => saved.sessionId === session.snapshot.sessionId), durableState?.projects ?? []))
    : runs.runs;
  // Runs at work elsewhere follow them, and the tab counts every run at work.
  const runsElsewhere = runs.runs.filter((run) => isRunActive(run) && !projectRuns.includes(run));
  const discussionRun = view === "discussion" && discussionRunId ? runs.runs.find((run) => run.runId === discussionRunId && run.discussion) : undefined;
  // Where the conversation in view can move, offered in its row menu.
  const movablePlace = session && !showNewConversation && !discussionRun && !unfinishedMove && connection === "connected"
    && (conversationPlace?.kind === "primary" || conversationPlace?.kind === "worktree") ? conversationPlace : undefined;
  const activeRuns = runs.runs.filter(isRunActive).length;
  const activeSide = session && !showNewConversation ? sideConversations.sides[session.snapshot.sessionId] : undefined;
  const hasConversation = Boolean(session && !showNewConversation);
  // The conversation in view, where it offers side chats (`/side`, `/btw`):
  // those kept with it are listed in the side chat tab while none is open.
  const sideParentId = session && !showNewConversation && session.snapshot.commands.some((command) => command.action.type === "open_side_conversation") ? session.snapshot.sessionId : undefined;
  const savedHere = savedSides?.parent === sideParentId ? savedSides : undefined;
  const hasSavedSides = Boolean(savedHere && (savedHere.sides.length > 0 || savedHere.warnings.length > 0 || savedHere.pending));
  function dockTab(view: DockView): DockTab {
    switch (view) {
      case "files": return { view, label: uiText.workbench.files, icon: "files" };
      case "changes": return { view, label: uiText.workbench.changes, icon: "diff", count: hasConversation ? changeCount.count || undefined : undefined };
      case "browser": return { view, label: uiText.workbench.agentPage(session?.agent.name ?? "Agent"), icon: "globe" };
      case "background": return { view, label: uiText.background.title, icon: "hourglass", count: hasConversation ? backgroundSummary.running || undefined : undefined, attention: hasConversation ? backgroundAttention : undefined };
      case "review": return { view, label: reviewText.view, icon: "review", count: reviewCount || undefined };
      case "collaboration": return { view, label: collabText.tab, icon: "nodes", count: activeRuns || undefined };
      case "side": return { view, label: uiText.side.tab, icon: "sideChat", keep: Boolean(activeSide), count: !activeSide && savedHere?.sides.length ? savedHere.sides.length : undefined };
      case "activity": return { view, label: uiText.workbench.activity, icon: "activity" };
      case "new": return { view, label: uiText.tabs.newTab, icon: "plus" };
      case "history": return { view, label: uiText.tabs.history, icon: "history" };
      case "subagents": return { view, label: uiText.subagents.tab, icon: "agent" };
      case "pulls": return { view, label: prText.title, icon: "pullRequest" };
      case "downloads": {
        const coming = downloads.filter((download) => download.state === "progressing").length;
        return { view, label: uiText.tabs.downloads, icon: "file", count: coming || undefined, keep: coming > 0 };
      }
      default:
        if (view.startsWith("page:")) {
          const page = pageStates[view.slice(5)];
          return { view, label: page ? pageName(page.url, page.title) : uiText.tabs.newPage, icon: "globe" };
        }
        return { view, label: webAppName(view.slice(4) as WebAppId), icon: "globe" };
    }
  }
  const dockTabs = openTabs.map(dockTab);
  // What the header says while the panel is closed, whether or not its tab is open.
  // A conversation's saved side chats are said there too: the way back to them once put away.
  const panelSummary: DockTab[] = hasConversation ? [dockTab("changes"), dockTab("background"), ...(activeSide || hasSavedSides ? [dockTab("side")] : [])] : [];
  const chord = displayChord;
  // The panel's button: in the header while the panel is closed, at the end
  // of the panel's own row while it stands beside the conversation, its right
  // edge on the cards' (Codex's arrangement).
  const panelBesideTitle = !effectiveRightRailCollapsed && !fullViewActive && !shouldAutoCollapseRightRail(viewportWidth);
  const panelToggle = <ToolsToggle hideLabel={uiText.workbench.hideTools} label={uiText.workbench.panel} onOpen={openDock} onToggle={toggleRightRail} open={!effectiveRightRailCollapsed} showLabel={uiText.workbench.showTools} tabs={panelSummary} />;
  const newTabTools: NewTabTool[] = [
    { view: "files", label: uiText.workbench.files, icon: "files", shortcut: chord(shortcuts.show_files) },
    { view: "changes", label: uiText.workbench.changes, icon: "diff" },
    { view: "background", label: uiText.background.title, icon: "hourglass" },
    { view: "activity", label: uiText.workbench.activity, icon: "activity", shortcut: chord(shortcuts.show_activity) },
    // The browser's history and downloads are under the new tab's address,
    // beside clearing its data, not among the workbench's tools.
    ...(session?.snapshot.commands.some((command) => command.action.type === "show_subagents") ? [{ view: "subagents", label: uiText.subagents.tab, icon: "agent" } satisfies NewTabTool] : []),
    ...(reviewCount > 0 ? [{ view: "review", label: reviewText.view, icon: "review" } satisfies NewTabTool] : []),
    { view: "collaboration", label: collabText.tab, icon: "nodes" },
    ...(hasConversation ? [{ view: "pulls", label: prText.title, icon: "pullRequest" } satisfies NewTabTool] : []),
    ...(activeSide || hasSavedSides ? [{ view: "side", label: uiText.side.tab, icon: "sideChat" } satisfies NewTabTool] : []),
  ];
  // A conversation's side, from before this window was reloaded, is found
  // when the conversation is opened and when the service is back (C6):
  // Codex's, and that of every other Agent offering side chats, since the
  // service holds each one's side (Claude Code's and Antigravity's alike).
  const sideDiscoveryId = session && !showNewConversation && (session.agent.id === "codex" || sideParentId) ? session.snapshot.sessionId : undefined;
  const discoverSide = sideConversations.discover;
  useEffect(() => {
    if (sideDiscoveryId && connection === "connected") void discoverSide(sideDiscoveryId);
  }, [sideDiscoveryId, connection, discoverSide]);
  // The side chats kept with the conversation in view: read when it is
  // opened, when the service is back, and when its side closes (a saved one
  // is put away into the list).
  const listSides = sideConversations.list;
  const refreshSavedSides = useCallback(async (parent: string) => {
    // An answer for a conversation no longer in view is not news.
    try {
      const { sides, warnings } = await listSides(parent);
      if (sideParentIdRef.current === parent) setSavedSides({ parent, sides, warnings });
    } catch {
      if (sideParentIdRef.current === parent) setSavedSides({ parent, sides: [], warnings: [], failed: true });
    }
  }, [listSides]);
  sideParentIdRef.current = sideParentId;
  useEffect(() => {
    if (sideParentId && connection === "connected") void refreshSavedSides(sideParentId);
  }, [sideParentId, connection, refreshSavedSides]);
  const activeSideId = activeSide?.sideSessionId;
  const sideOpenBefore = useRef<string | undefined>(undefined);
  useEffect(() => {
    const closed = sideOpenBefore.current && !activeSideId;
    sideOpenBefore.current = activeSideId;
    if (closed && sideParentId && connection === "connected") void refreshSavedSides(sideParentId);
  }, [activeSideId, sideParentId, connection, refreshSavedSides]);
  /** Opens a saved side chat again; one is open beside a conversation at a time. */
  async function reopenSide(sideSessionId: string) {
    if (!sideParentId) return;
    if (activeSide) { setError(uiText.side.closeFirst); return; }
    const parent = sideParentId;
    setSideBusy({ sideSessionId, doing: "open" });
    try {
      if (await sideConversations.reopen(parent, sideSessionId)) openDock("side");
      // Refused or out of time: what the service has open is taken up, never
      // asked for again (a timeout is not proof it did not open).
      else if (await sideConversations.discover(parent)) openDock("side");
    } finally {
      setSideBusy(undefined);
    }
  }
  /**
   * Deletes a saved side chat for good, open or put away; what the service
   * left of the Agent's own history is said once, as a deletion's warnings are.
   */
  async function deleteSide(sideSessionId: string): Promise<boolean> {
    if (!sideParentId) return false;
    const parent = sideParentId;
    setSideBusy({ sideSessionId, doing: "delete" });
    try {
      const answer = await sideConversations.remove(parent, sideSessionId);
      // Refused or out of time, the list says what is there now; nothing is resent.
      if (!answer) { await refreshSavedSides(parent); return false; }
      const notes = [...(answer.retained ?? []), ...(answer.warnings ?? [])].map((note) => sideServiceText(locale, note));
      if (notes.length > 0) setDeletionWarnings((current) => [...new Set([...current, ...notes])]);
      await refreshSavedSides(parent);
      return true;
    } finally {
      setSideBusy(undefined);
    }
  }
  // A side ends, or belongs to another conversation: its tab has nothing to
  // show unless the conversation keeps side chats to open again.
  useEffect(() => {
    if (activeSide || hasSavedSides || !openTabs.includes("side")) return;
    const at = openTabs.indexOf("side");
    const rest = openTabs.filter((tab) => tab !== "side");
    setOpenTabs(rest.length > 0 ? rest : ["new"]);
    if (dockView === "side") setDockView(rest.length > 0 ? rest[Math.min(at, rest.length - 1)] : "new");
  }, [activeSide, hasSavedSides, dockView, openTabs]);
  // A page's state names its tab; a link a page opens in a new tab becomes one,
  // beside the tab in view.
  useEffect(() => {
    let live = true;
    const stops: (() => void)[] = [];
    const keep = (stop: () => void) => { if (live) stops.push(stop); else stop(); };
    void listenHost("web-page-state", (page) => {
      if (live) setPageStates((current) => page.page in current ? { ...current, [page.page]: page } : current);
    }).then(keep).catch(() => undefined);
    void listenHost("web-page-opened", ({ page }) => {
      if (!live) return;
      setPageStates((current) => ({ ...current, [page.page]: page }));
      panelRef.current.open(`page:${page.page}`);
    }).then(keep).catch(() => undefined);
    // A download starting brings its tab beside the page, without taking the
    // page away; its count says how many are still coming.
    void listenHost("web-download", (download) => {
      if (!live) return;
      setDownloads((current) => current.some((item) => item.id === download.id)
        ? current.map((item) => item.id === download.id ? download : item)
        : [download, ...current]);
      if (download.state === "progressing") panelRef.current.offer("downloads");
    }).then(keep).catch(() => undefined);
    void invokeHost("webDownloadList", undefined)
      .then((held) => { if (live && Array.isArray(held) && held.length > 0) setDownloads(held); })
      .catch(() => undefined);
    // A lent page that leaves its site is paused until lent again.
    void listenHost("browser-state", (state) => {
      const shared = state.shared;
      if (!live || !shared) return;
      setLentPages((current) => current[shared.page] ? { ...current, [shared.page]: { ...current[shared.page], origin: shared.origin, suspended: shared.suspended } } : current);
    }).then(keep).catch(() => undefined);
    // Pages the host still holds from before this window reloaded come back
    // as tabs rather than staying open where nothing can show them.
    void Promise.all([
      invokeHost("webAppList", undefined).catch(() => []),
      invokeHost("webPageList", undefined).catch(() => []),
    ]).then(([apps, pages]) => {
      const heldApps = Array.isArray(apps) ? apps as WebAppState[] : [];
      const heldPages = Array.isArray(pages) ? pages as WebPageState[] : [];
      if (!live || heldApps.length + heldPages.length === 0) return;
      setPageStates((current) => ({ ...current, ...Object.fromEntries(heldPages.map((page) => [page.page, page])) }));
      const held: DockView[] = [...heldApps.map((app) => `web:${app.app}` as DockView), ...heldPages.map((page) => `page:${page.page}` as DockView)];
      setOpenTabs((tabs) => [...tabs, ...held.filter((view) => !tabs.includes(view))]);
    });
    return () => { live = false; for (const stop of stops) stop(); };
  }, []);
  // A panel shortcut pressed while a page drawn in the panel had the keyboard.
  useEffect(() => {
    let live = true;
    let stop: (() => void) | undefined;
    void listenHost("panel-shortcut", (action) => {
      if (!live) return;
      if (action === "new-tab") panelRef.current.open("new");
      else panelRef.current.toggleFullView();
    })
      .then((unlisten) => { if (live) stop = unlisten; else unlisten(); })
      .catch(() => undefined);
    return () => { live = false; stop?.(); };
  }, []);
  /** The mark opens the background view, and closes the dock showing it. */
  function toggleBackgroundView() {
    if (backgroundViewOpen) toggleRightRail();
    else openDock("background");
  }
  // The same object while what it says is the same: every turn of the
  // transcript takes it, and a new one on each streamed chunk redrew them all.
  const inBackgroundNow = toolsInBackground(observedTasks);
  const taskControlsFor = session && connection === "connected" && liveSessionIds.has(session.snapshot.sessionId)
    ? { sessionId: session.snapshot.sessionId,
      backgroundable: new Set([...backgroundableTools(observedTasks, turn?.turnId), ...grokRunningCommands.filter((id) => !inBackgroundNow.has(id))]),
      inBackground: inBackgroundNow,
      // Muse Code keeps a tool's whole output when its row shows less.
      readsWholeOutput: session.agent.id === "muse" } : undefined;
  const taskControlsKey = taskControlsFor
    ? JSON.stringify([taskControlsFor.sessionId, [...taskControlsFor.backgroundable], [...(taskControlsFor.inBackground ?? [])], taskControlsFor.readsWholeOutput]) : "";
  // eslint-disable-next-line react-hooks/exhaustive-deps -- keyed by what the controls say
  const taskControls = useMemo(() => taskControlsFor, [taskControlsKey]);

  async function establishAgentdConnection(closePanel: boolean, fresh = false): Promise<AgentDescriptor[]> {
    const initialized = await connectAgentd({ distro: distro.trim() || undefined, agentdPath: agentdPath.trim() });
    const generation = ++discoveryGeneration.current;
    // Asking every Agent takes seconds -- Antigravity lists its models over
    // the network -- so the last discovery answers now and a new one runs
    // behind it. A rescan asks for a new one outright.
    const [discovered, restored] = await Promise.all([
      callAgentd<ListAgentsResponse>("agent.list", fresh ? {} : { cached: true }),
      callAgentd<GetDurableStateResponse>("state.snapshot", {}),
    ]);
    setProtocolVersion(initialized.protocolVersion);
    setNativeHistoryAgents(initialized.capabilities?.nativeHistoryAgents ?? []);
    setUsageStatsReset(initialized.capabilities?.usageStatsReset === true);
    setNativeHistoryOffers(initialized.capabilities?.nativeHistory ?? []);
    setTeamLeads(initialized.capabilities?.teamLeads ?? []);
    setConnection("connected");
    connectionEstablished();
    setConnectionPanelOpen(!closePanel);
    // The host now knows the distribution WSL ran in: the drawer names WSL by it.
    void agentEnvironment().then(setEnvironmentSetting);
    setAgents(discovered.agents);
    setDurableState(restored);
    if (restored.projects[0]) chooseStartFolder(restored.projects[0].workspacePath);
    const availablePresented = presentedAgents(discovered.agents, restored.settings);
    const preferredAgent = restored.settings.preferredAgent ?? selectedAgent;
    const selected = availablePresented.find((agent) => agent.id === preferredAgent && agent.available)
      ?? availablePresented.find((agent) => agent.available);
    const storedRun = readSequentialRuns();
    const activeRun = storedRun.runs.find((run) => run.id === storedRun.activeRunId)
      ?? storedRun.runs.find((run) => run.status !== "completed" && run.status !== "stopped");
    if (activeRun) {
      const resumed = resumeSequentialRun(activeRun, toSessionViews(restored.sessions), new Set(), {});
      persistSequentialRun(resumed);
      if (resumed.status !== "completed" && resumed.status !== "stopped") {
        setRecoveryNotice(uiText.sequential.resumeNotice);
      }
    }
    if (selected) {
      setSelectedAgent(selected.id);
      const transport = defaultSessionTransport(selected);
      setSelectedTransport(transport);
      if (selected.id === restored.settings.preferredAgent) {
        const restoredModel = restored.settings.preferredModel ?? "";
        const availableModels = launchModelChoices(selected, selected.transports?.find((candidate) => candidate.id === transport), restoredModel);
        const model = selected.id === "muse" || availableModels.length === 0 || !restoredModel || availableModels.some((choice) => choice.value === restoredModel)
          ? restoredModel
          : "";
        const restoredEffort = restored.settings.preferredReasoningEffort ?? "";
        const effort = !restoredEffort || launchReasoningEfforts(selected, model, transport).includes(restoredEffort)
          ? restoredEffort
          : "";
        setSelectedModel(model);
        setSelectedReasoningEffort(effort);
      } else {
        setSelectedModel("");
        setSelectedReasoningEffort("");
      }
    }
    if (discovered.cachedAtUnixMs !== undefined) void rediscoverAgents(generation);
    return discovered.agents;
  }

  /** The discovery behind a saved one, applied while its connection lasts. */
  async function rediscoverAgents(generation: number) {
    try {
      const listed = await callAgentd<ListAgentsResponse>("agent.list", {});
      if (generation === discoveryGeneration.current) setAgents(listed.agents);
    } catch (cause) {
      if (generation === discoveryGeneration.current) reportError(cause);
    }
  }

  /** `patient`: the cold start, which waits out a previous window's service still closing (`connectOncePreviousServiceGone`). */
  async function connect(patient = false) {
    // A manual Connect arriving while the opening attempt is in flight, or a
    // double activation before state commits, must not start a second agentd.
    if (connectInflight.current) return;
    connectInflight.current = true;
    setConnection("connecting");
    setError(undefined);
    setAgentRescanNotice(undefined);
    try {
      if (patient) await connectOncePreviousServiceGone(() => establishAgentdConnection(true), () => disconnectAgentd().catch(() => undefined), PREVIOUS_SERVICE_WAIT_MS);
      else await establishAgentdConnection(true);
    } catch (cause) {
      await disconnectAgentd().catch(() => undefined);
      setConnection("disconnected");
      setError(connectFailureMessage(cause, (text) => serviceMessage(locale, text)));
      void refreshWslHost();
    } finally {
      connectInflight.current = false;
    }
  }

  async function refreshLaunchModels() {
    if (connection !== "connected" || refreshingModels) return;
    setRefreshingModels(true);
    try {
      const discovered = await callAgentd<ListAgentsResponse>("agent.list", {});
      setAgents(discovered.agents);
    } catch (cause) {
      reportError(cause);
    } finally {
      setRefreshingModels(false);
    }
  }

  async function rescanAgents() {
    if (updateRunning(grokUpdate.snapshot) || anyComponentUpdating) { setError(uiText.grokUpdate.wait); return; }
    if (connection !== "connected" || rescanningAgents || openingSessionId) return;
    if (liveSessionIds.size > 0 && !globalThis.confirm(uiText.connection.rescanConfirm(liveSessionIds.size))) return;

    const previous = agents;
    setRescanningAgents(true);
    setConnection("connecting");
    setConnectionPanelOpen(true);
    setError(undefined);
    setAgentRescanNotice(undefined);
    setAgentHealth([]);
    try {
      await disconnectAgentd();
      resetActiveSessionView();
      setLiveSessionIds(new Set());
      setLiveSessionActivity({});
      setLiveSessionPhases({});
      approvalsRef.current = [];
      setApprovals([]);
      const discovered = await establishAgentdConnection(false, true);
      const discoverySummary = describeAgentRescan(previous, discovered);
      setCheckingAgentHealth(true);
      try {
        const health = await callAgentd<CheckAgentsHealthResponse>("agent.health", {});
        setAgentHealth(health.agents);
        setAgentRescanNotice(`${discoverySummary} Account and quota health refreshed without model usage.`);
      } catch (cause) {
        setAgentRescanNotice(`${discoverySummary} Discovery refreshed, but the zero-model-cost Health check failed.`);
        reportError(cause);
      } finally {
        setCheckingAgentHealth(false);
      }
    } catch (cause) {
      void disconnectAgentd().catch(() => undefined);
      setConnection("disconnected");
      setAgents([]);
      setDurableState(undefined);
      reportError(cause);
    } finally {
      setRescanningAgents(false);
    }
  }

  /**
   * Accounts and allowance, one Agent per request: each check starts its
   * Agent's CLI, and asking for all at once waited for the slowest before a
   * single card could fill.
   */
  async function checkAgentHealth(only?: AgentKind[]) {
    if (connection !== "connected" || checkingAgentHealth) return;
    const targets = only ?? presentedAgents(agents, durableState?.settings).filter((agent) => !durableState?.settings.hiddenBuiltinAgents.includes(agent.id)).map((agent) => agent.id);
    if (targets.length === 0) return;
    setCheckingAgentHealth(true);
    setCheckingAgents(new Set(targets));
    setError(undefined);
    await Promise.all(targets.map(async (agent) => {
      try {
        const response = await callAgentd<CheckAgentsHealthResponse>("agent.health", { agents: [agent] });
        setAgentHealth((current) => [...current.filter((item) => !response.agents.some((read) => read.id === item.id)), ...response.agents]);
      } catch (cause) {
        reportError(cause);
      } finally {
        setCheckingAgents((current) => { const next = new Set(current); next.delete(agent); return next; });
      }
    }));
    setCheckingAgentHealth(false);
  }

  async function updateAgentSettings(settings: UpdateUserSettingsParams["settings"]) {
    const response = await callAgentd<UpdateUserSettingsResponse>("settings.update", { settings });
    setDurableState((current) => current ? { ...current, settings: response.settings } : current);
    const visible = presentedAgents(agents, response.settings);
    if (!visible.some((agent) => agent.id === selectedAgent && agent.available)) {
      const fallback = visible.find((agent) => agent.available);
      if (fallback) chooseLaunchAgent(fallback.id);
    }
  }

  /**
   * The New project card's project joins the list, before any conversation,
   * and is chosen for the next one. Its folders' side is the hub's to route by
   * how they are written: a `\\wsl.localhost` folder on This computer is Windows'.
   */
  async function createProject(project: { environment: AgentEnvironment; name?: string; folders: string[] }) {
    const added = await callAgentd<AddProjectResponse>("project.add", {
      workspacePath: project.folders[0],
      ...(project.name ? { name: project.name } : {}),
      ...(project.folders.length > 1 ? { folders: project.folders } : {}),
    });
    setDurableState(await callAgentd<GetDurableStateResponse>("state.snapshot", {}));
    setNewProjectSide(undefined);
    setStartSideChoice(project.environment);
    chooseStartFolder(added.project.workspacePath);
    setNewConversationOpen(true);
    setView("conversation");
  }

  /** A folder listed as a project and chosen for the next conversation. */
  async function addProjectAt(path: string) {
    const added = await callAgentd<AddProjectResponse>("project.add", { workspacePath: path });
    setDurableState(await callAgentd<GetDurableStateResponse>("state.snapshot", {}));
    chooseStartFolder(added.project.workspacePath);
    setNewConversationOpen(true);
    setView("conversation");
  }

  /** The project a folder is the first of. */
  function projectAt(path: string): DurableProject | undefined {
    return durableState?.projects.find((project) => project.workspacePath === path);
  }

  /** A project's folders besides its first; none for a folder that is no project. */
  function projectFolders(path: string): string[] {
    const project = projectAt(path);
    return project ? projectExtraFolders(project) : [];
  }

  /** What a folder is called: its project's name where it is one. */
  function projectName(path: string): string {
    const project = projectAt(path);
    return project ? projectDisplayName(project) : workspaceName(path);
  }

  /** A project's conversations, archived ones included, as agentd counts them. */
  function projectConversations(path: string): DurableSession[] {
    const root = durableState?.projects.find((project) => project.workspacePath === path)?.workspaceRoot;
    return (durableState?.sessions ?? []).filter((item) => item.workspacePath === path || (root !== undefined && item.workspaceRoot === root));
  }

  /** Takes a project off the list; one that has conversations asks first. */
  function removeProject(path: string) {
    if (projectConversations(path).length > 0) setProjectRemoval(path);
    else void forgetProject(path);
  }

  async function forgetProject(path: string) {
    try {
      await callAgentd("project.remove", { workspacePath: path });
      const restored = await callAgentd<GetDurableStateResponse>("state.snapshot", {});
      setDurableState(restored);
      if (workspacePath === path) chooseStartFolder(restored.projects[0]?.workspacePath ?? "");
    } catch (cause) {
      reportError(cause);
    }
  }

  /**
   * The project's conversations first, each deleted as it would be alone
   * (a running one stopped, its terminals and worktrees with it); then the
   * project. A failure stops there: what went is gone, the rest stays listed.
   */
  async function removeProjectWithConversations(path: string) {
    for (const item of projectConversations(path)) {
      if (!await deleteSavedSession(item.sessionId)) return;
    }
    setProjectRemoval(undefined);
    await forgetProject(path);
  }

  async function refreshAgentManagement() {
    const [listed, restored] = await Promise.all([
      callAgentd<ListAgentsResponse>("agent.list", {}),
      callAgentd<GetDurableStateResponse>("state.snapshot", {}),
    ]);
    setAgents(listed.agents);
    setDurableState(restored);
    const visible = presentedAgents(listed.agents, restored.settings);
    if (!visible.some((agent) => agent.id === selectedAgent && agent.available)) {
      const fallback = visible.find((agent) => agent.available);
      if (fallback) chooseLaunchAgent(fallback.id);
    }
  }


  // Account and allowance evidence lives on the Agent status page, which
  // reads it when it opens.
  function showAgentHealth() {
    openAgentPage("usage");
  }

  /**
   * The updates or the usage page; with both running, on the side of the
   * conversation or folder in use, else the side shown last, else the one
   * in front.
   */
  function openAgentPage(page: AgentPage) {
    if (dualServices) setAgentPageSide(pathSide(session?.snapshot.workspacePath ?? (workspacePath || undefined)) ?? lastPageSide() ?? sidesNow.front);
    setAgentPage(page);
  }

  function chooseAgentPageSide(side: AgentEnvironment) {
    setAgentPageSide(side);
    rememberPageSide(side);
  }

  // A conversation on the side not in front has that side's account: its allowance, resets and a reading asked for come
  // from there, as Usage and accounts shows that side.
  const sessionOnBack = Boolean(session && backSide.serviceId
    && otherSideService(durableState?.projects.find((project) => project.workspacePath === session.snapshot.workspacePath), services) === backSide.serviceId);
  const sessionHealth = sessionOnBack ? backSide.health : agentHealth;
  const readSessionHealth = (agent: AgentKind) => void (sessionOnBack ? backSide.checkHealth([agent]) : checkAgentHealth([agent]));
  // A turn that ended on a spent allowance: the account is read once, so a
  // reset it holds can be said beside the failure.
  const spentAllowanceTurn = renderedTurns.findLast((item) => item.actionableError?.kind === "quota")?.turnId;
  const readForSpentAllowance = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!spentAllowanceTurn || !session || connection !== "connected" || readForSpentAllowance.current === spentAllowanceTurn) return;
    readForSpentAllowance.current = spentAllowanceTurn;
    readSessionHealth(session.agent.id);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once per such turn
  }, [spentAllowanceTurn, session?.snapshot.sessionId, connection]);

  /** `serviceId`: the side not in front, whose page asked; its own service runs the sign-in. */
  function openAgentAuth(agent: AgentKind, action: AgentAuthAction, serviceId?: string) {
    const onOther = Boolean(serviceId && serviceId === backSide.serviceId);
    const name = agents.find((candidate) => candidate.id === agent)?.name ?? agent;
    // The conversations a sign-in would cut across are that side's.
    const liveForAgent = (durableState?.sessions ?? []).filter((saved) => saved.agent === agent && liveSessionIds.has(saved.sessionId)
      && (!dualServices || (pathSide(saved.workspacePath) ?? sidesNow.front) === (onOther ? backSide.side : sidesNow.front))).length;
    if (liveForAgent > 0) {
      setError(uiText.account.closeLiveFirst(liveForAgent, name));
      return;
    }
    if (action.destructive && !globalThis.confirm(uiText.account.signOutConfirm(name))) return;
    setAgentSettingsOpen(false);
    setAuthTerminal({ agent, action: { ...action, label: action.id === "inspect_account" ? uiText.account.inspect : action.id === "sign_out" ? uiText.account.signOut : uiText.account.signIn, description: uiText.account[agent] }, name, exited: false,
      signedInBefore: (onOther ? backSide.health : agentHealth).find((item) => item.id === agent)?.auth === "signed_in", ...(onOther ? { serviceId } : {}) });
  }

  function closeAgentAuth() {
    const agent = authTerminal?.agent;
    const onOther = Boolean(authTerminal?.serviceId);
    setAuthTerminal(undefined);
    if (onOther) {
      if (agent) void backSide.checkHealth([agent]);
      return;
    }
    void checkAgentHealth(agent ? [agent] : undefined);
    // Antigravity lists its models only to a signed-in account.
    if (agent === "antigravity") void refreshLaunchModels();
  }
  // A sign-in that worked closes its own window; the account's card says so.
  useEffect(() => {
    const onOther = Boolean(authTerminal?.serviceId);
    if (authTerminal && signInFinished({ agent: authTerminal.agent, action: authTerminal.action.id, exited: authTerminal.exited, exitCode: authTerminal.exitCode, signedInBefore: authTerminal.signedInBefore },
      (onOther ? backSide.checkingAgents : checkingAgents).has(authTerminal.agent), (onOther ? backSide.health : agentHealth).find((item) => item.id === authTerminal.agent)?.auth)) closeAgentAuth();
  }, [authTerminal, agentHealth, checkingAgents, backSide.checkingAgents, backSide.health]);

  async function disconnect() {
    if (updateRunning(grokUpdate.snapshot) || anyComponentUpdating) { setError(uiText.grokUpdate.wait); return; }
    discoveryGeneration.current += 1;
    try {
      await disconnectAgentd();
    } catch (cause) {
      reportError(cause);
    } finally {
      setConnectionPanelOpen(true);
      setAgentRescanNotice(undefined);
      setAgents([]);
      setAgentHealth([]);
      setDurableState(undefined);
      resetDisconnectedSessionView();
      setOpeningSessionId(undefined);
      setSessionQuery("");
      approvalsRef.current = [];
      setApprovals([]);
    }
  }

  async function closeLiveSession(requestedSessionId?: string) {
    const sessionId = requestedSessionId ?? session?.snapshot.sessionId;
    if (!sessionId) return;
    try {
      await callAgentd<CloseSessionResponse>("session.close", { sessionId } satisfies CloseSessionParams);
    } catch (cause) {
      reportError(cause);
    }
    sideConversations.forget(sessionId);
    setLiveSessionIds((current) => {
      const next = new Set(current);
      next.delete(sessionId);
      return next;
    });
    setLiveSessionActivity((current) => {
      const next = { ...current };
      delete next[sessionId];
      return next;
    });
    const { removed: dismissed, remaining } = removeSessionApprovals(approvalsRef.current, sessionId);
    approvalsRef.current = remaining;
    setApprovals(approvalsRef.current);
    for (const pending of dismissed) refuseApproval(pending);
    if (activeSessionIdRef.current === sessionId) {
      resetActiveSessionView();
    }
  }

  /** Claude Code's /insights report, opened in the person's browser: its reply names a file nothing here can follow. */
  async function openInsights() {
    if (!session) return;
    try {
      const { opened } = await openClaudeInsightsReport(session.snapshot.sessionId);
      if (!opened) setRecoveryNotice(uiText.workbench.insightsMissing);
    } catch (cause) {
      reportError(cause);
    }
  }

  function rememberCurrentDraft() {
    if (session) sessionDraftsRef.current.set(session.snapshot.sessionId, { prompt: promptRef.current, attachments: pendingAttachments, skill: selectedSkillRef.current });
  }

  /**
   * Fast mode chosen on the start page, switched on for the conversation just
   * created, before its first message. Whether its model and plan have it is
   * the conversation's to say: one without it starts at standard speed, and
   * the notice says so, as it says why Claude Code refused it.
   */
  async function startFast(created: CreateSessionResponse): Promise<{ created: CreateSessionResponse; notice?: string }> {
    const offered = created.snapshot.configOptions.find((option) => option.id === "fast_mode");
    if (!offered?.choices.some((choice) => choice.value === "on")) return { created, notice: uiText.workbench.fastNotOffered };
    if (offered.currentValue === "on") return { created };
    try {
      const params: SetSessionConfigOptionParams = { sessionId: created.snapshot.sessionId, configId: "fast_mode", value: "on" };
      const result = await callAgentd<SetSessionConfigOptionResponse>("session.setConfigOption", params);
      return { created: { ...created, snapshot: { ...created.snapshot, configOptions: result.configOptions } } };
    } catch (cause) {
      return { created, notice: uiText.workbench.fastNotStarted(serviceMessage(locale, cause instanceof Error ? cause.message : String(cause))) };
    }
  }

  async function createSession(initialPrompt = "", acknowledgedMode = acknowledgedLaunchMode, codexProjectTrust?: CodexProjectTrustAnswer) {
    if (creatingSessionRef.current || connection !== "connected") return;
    if (startBlocker) {
      setStartNudge((count) => count + 1);
      return;
    }
    // The same boundary an earlier decision protects, at the only moment Grok can be told
    // about it. Asking after the process is up would be theatre: the flag is
    // already on the command line and no ACP call can take it back.
    if (selectedPermissionMode
      && selectedPermissionMode !== acknowledgedMode
      && requiresDangerousConfigConfirmation(selectedAgent, "permission_mode", selectedPermissionMode)) {
      setDangerousConfig({ configId: "permission_mode", value: selectedPermissionMode, launch: { prompt: initialPrompt } });
      setDangerousConfigAcknowledged(false);
      return;
    }
    // Nothing picked, and the Agent's own default switches the boundary off
    // (every Agent's does in Synchord): asked once for each Agent, then
    // remembered, so a stranger's first conversation does not start that way
    // unasked (for the public build).
    if (!selectedPermissionMode && launchModeStarting
      && requiresDangerousConfigConfirmation(selectedAgent, "permission_mode", launchModeStarting)
      && !defaultModeAccepted(selectedAgent, launchModeStarting)) {
      setDangerousConfig({ configId: "permission_mode", value: launchModeStarting, launch: { prompt: initialPrompt, standing: true } });
      setDangerousConfigAcknowledged(false);
      return;
    }
    creatingSessionRef.current = true;
    setCreatingSession(true);
    setError(undefined);
    setSessionStartError(undefined);
    try {
      let folder = workspacePath;
      // A new worktree for it, from the branch chosen in the project menu.
      if (!startProjectless && startWorktreeOn && startPlace?.kind === "primary") {
        setStartStep("worktree");
        const listing = await callAgentd<ListManagedWorktreesResponse>("git.worktree.list", { workspacePath });
        const made = await callAgentd<CreateManagedWorktreeResponse>("git.worktree.create", {
          workspacePath: listing.repositoryPath, expectedRepositoryRevision: listing.repositoryRevision,
          branch: newWorktreeBranch((listing.branches ?? []).map((branch) => branch.name)), source: "ref",
          ...(startBase ? { startPoint: startBase } : {}),
        } satisfies CreateManagedWorktreeParams);
        folder = made.worktree.workspacePath;
        // Another try starts in it, not in another new one.
        setWorkspacePath(folder);
        setStartStep(undefined);
        if (made.setup && made.setup.status !== "passed") {
          const message = uiText.startPlace.setupFailed(made.worktree.branch);
          setSessionStartError({ message, actionable: classifyAgentError(message) });
          return;
        }
      }
      // A worktree's conversation lists under its project, not its own folder.
      const repository = startPlace?.kind === "primary" || startPlace?.kind === "worktree" ? startPlace.listing.repositoryPath : undefined;
      const project = !startProjectless && repository && folder !== repository ? durableState?.projects.find((each) => each.workspacePath === repository) : undefined;
      const params: CreateSessionParams = {
        // No project: the service makes the folder; none is named.
        ...(startProjectless ? { projectless: true } : { workspacePath: folder }),
        ...(project ? { projectId: project.workspaceRoot } : {}),
        agent: selectedAgent,
        model: selectedModel || undefined,
        reasoningEffort: launchEffort || undefined,
        permissionMode: selectedLaunchCapabilities.includes("launch_permission_mode") ? selectedPermissionMode || undefined : undefined,
        ...(selectedAgent === "grok" && !selectedWebSearch ? { webSearch: false } : {}),
        ...((selectedAgent === "grok" || selectedAgent === "claude") && selectedPluginDir ? { pluginDir: selectedPluginDir } : {}),
        ...(takesAppendPrompt(selectedAgent) && selectedAppendPrompts[selectedAgent] ? { appendSystemPrompt: selectedAppendPrompts[selectedAgent] } : {}),
        // The tools it is limited to, where some are.
        ...(startToolLimits ? { toolRestrictions: startToolLimits } : {}),
        // Claude Code's agent and style, and its Ultracode (2.1.329: a switch at any effort).
        ...(startChoices.selection || launchUltracodeOn ? { startChoices: { ...startChoices.selection, ...(launchUltracodeOn ? { ultracode: true } : {}) } } : {}),
        // Antigravity's Orchestrator: what was chosen of its two models and their efforts.
        ...(orchestratorFamilies.length >= 2 && Object.values(orchestratorChoices).some(Boolean) ? { startChoices: {
          ...(orchestratorChoices.orchestrator_plan_model ? { orchestratorPlanModel: orchestratorChoices.orchestrator_plan_model } : {}),
          ...(orchestratorChoices.orchestrator_plan_effort ? { orchestratorPlanEffort: orchestratorChoices.orchestrator_plan_effort } : {}),
          ...(orchestratorChoices.orchestrator_execution_model ? { orchestratorExecutionModel: orchestratorChoices.orchestrator_execution_model } : {}),
          ...(orchestratorChoices.orchestrator_execution_effort ? { orchestratorExecutionEffort: orchestratorChoices.orchestrator_execution_effort } : {}),
        } } : {}),
        // Muse Code's Contributor switch, where it was chosen.
        ...(selectedAgent === "muse" && selectedMuseContributor !== undefined ? { startChoices: { contributor: selectedMuseContributor } } : {}),
        transport: transportMustBeChosen(selectedAgentDescriptor) ? selectedTransport : undefined,
        // Codex takes the team tool only when its thread starts.
        team: newConversationLeads && newConversationTeam.enabled ? newConversationTeam : undefined,
        ...(codexProjectTrust ? { codexProjectTrust } : {}),
      };
      // One without a project has no folder to route it by: it goes to the side chosen.
      const begun = startProjectless && startServiceId
        ? await callAgentd<CreateSessionResponse>("session.create", params, startServiceId)
        : await callAgentd<CreateSessionResponse>("session.create", params);
      // Fast mode chosen here is the conversation's before its first message is sent.
      const { created, notice: fastNotice } = launchFast && selectedFast ? await startFast(begun) : { created: begun, notice: undefined };
      rememberLaunchChoice(selectedAgent, { model: selectedModel, reasoningEffort: launchEffort });
      // Leading is chosen for one conversation, not carried to the next, nor
      // is an agent or a style of Claude Code's, an appended system prompt of its or Codex's, its Ultracode (which uses much
      // more of the plan), fast mode (which uses more of it too), Grok Build's
      // plugin directory, Muse Code's Contributor switch (which shares the
      // conversation's content), nor any Agent's tool limits.
      setNewConversationTeam(DEFAULT_TEAM);
      startChoices.reset();
      setSelectedUltracode(false);
      setSelectedFast(false);
      setSelectedAppendPrompts({});
      setSelectedToolLimits({});
      setSelectedPluginDir(undefined);
      setSelectedMuseContributor(undefined);
      setOrchestratorChoices({});
      rememberCurrentDraft();
      activeSessionIdRef.current = created.snapshot.sessionId;
      setTurn(undefined);
      setPrompt(initialPrompt);
      setSelectedSkill(undefined);
      setPendingAttachments([]);
      setSession(created);
      setLiveSessionIds((current) => new Set(current).add(created.snapshot.sessionId));
      setLiveSessionActivity((current) => ({ ...current, [created.snapshot.sessionId]: "ready" }));
      setEvents([]);
      setConversationTurns([]);
      setRecoveryNotice(fastNotice);
      setView("conversation");
      setDockView(undefined);
      setRightRailForcedOpen(false);
      startPreviewSession(created.snapshot.sessionId);
      resetTerminalTabs();
      setConfigChanging(undefined);
      setNewConversationOpen(false);
      setNewConversationPrompt("");
      firstTurnRef.current = initialPrompt.trim() ? created.snapshot.sessionId : undefined;
      // Creation succeeded; a refresh failure must not offer another creation.
      // Finish the snapshot before the first send so title derivation can see
      // the durable record even when discovery/state IO is slower than a turn.
      try {
        setDurableState(await callAgentd<GetDurableStateResponse>("state.snapshot", {}));
      } catch (cause) {
        reportError(cause);
      }
    } catch (cause) {
      // Codex asks before it loads a folder's own settings: the person answers, and the launch goes again.
      const trust = selectedAgent === "codex" && !codexProjectTrust ? codexTrustRequest(cause) : undefined;
      if (trust) {
        setCodexTrustAsk({ ...trust, prompt: initialPrompt, acknowledged: acknowledgedMode });
        return;
      }
      const message = cause instanceof Error ? cause.message : String(cause);
      setSessionStartError({ message, actionable: classifyAgentError(message) });
    } finally {
      creatingSessionRef.current = false;
      setCreatingSession(false);
      setStartStep(undefined);
    }
  }



  async function hydrateOpenedSession(opened: CreateSessionResponse) {
    activeSessionIdRef.current = opened.snapshot.sessionId;
    const hydration = { sessionId: opened.snapshot.sessionId, events: [] as SessionEvent[] };
    hydratingSessionEventsRef.current = hydration;
    let replayed: SessionEvent[];
    try {
      replayed = await readAllSessionEvents(opened.snapshot.sessionId, (afterSeq) => {
        const params: ReadSessionEventsParams = { sessionId: opened.snapshot.sessionId, afterSeq };
        return callAgentd<ReadSessionEventsResponse>("session.events", params);
      });
    } finally {
      if (hydratingSessionEventsRef.current === hydration) {
        hydratingSessionEventsRef.current = undefined;
      }
    }
    const events = mergeSessionEvents(replayed, hydration.events);
    setSession(opened);
    const draft = sessionDraftsRef.current.get(opened.snapshot.sessionId);
    setPrompt(draft?.prompt ?? "");
    setSelectedSkill(draft?.skill);
    setPendingAttachments(draft?.attachments ?? []);
    const live = !opened.unavailableReason && !opened.dormant;
    warmFailedRef.current.delete(opened.snapshot.sessionId);
    liveSessionIdsRef.current = new Set([...liveSessionIdsRef.current].filter((id) => id !== opened.snapshot.sessionId).concat(live ? [opened.snapshot.sessionId] : []));
    setLiveSessionIds((current) => { const next = new Set(current); if (live) next.add(opened.snapshot.sessionId); else next.delete(opened.snapshot.sessionId); return next; });
    followStartFolder(opened.snapshot.workspacePath, durableState?.sessions.find((item) => item.sessionId === opened.snapshot.sessionId));
    // The start page follows to this conversation's Agent; one already on it
    // keeps what was chosen there.
    if (opened.agent.id !== selectedAgent) chooseLaunchAgent(opened.agent.id);
    setEvents(events);
    setConversationTurns(conversationTurnsFromEvents(events));
    const runningTurn = opened.snapshot.turns.find((item) => item.status === "running");
    setTurn(runningTurn ? { turnId: runningTurn.turnId } : undefined);
    setLiveSessionActivity((current) => {
      const next = { ...current };
      if (opened.dormant) delete next[opened.snapshot.sessionId];
      else next[opened.snapshot.sessionId] = runningTurn ? "running" : opened.snapshot.runtime === "exited" ? "exited" : "ready";
      return next;
    });
    setRecoveryNotice(opened.unavailableReason ? undefined : recoveryNoticeFor(opened, uiText.recovery));
    const restoredPreviews = restorePreviewTabs(opened.snapshot.sessionId);
    setView("conversation");
    if (!restoredPreviews.visible || !restoredPreviews.activeId) setDockView(undefined);
    resetTerminalTabs();
    setConfigChanging(undefined);
    const refreshedState = await callAgentd<GetDurableStateResponse>("state.snapshot", {});
    setDurableState(refreshedState);
  }

  async function openSavedSession(saved: DurableSession, allowReplacement = false) {
    if (openingSessionId || creatingSessionRef.current) return false;
    setNewConversationOpen(false);
    setError(undefined);
    setSessionMenuId(undefined);
    try {
      if (session?.snapshot.sessionId === saved.sessionId) {
        setView("conversation");
        return true;
      }
      rememberCurrentDraft();
      setOpeningSessionId(saved.sessionId);
      resetActiveSessionView();
      followStartFolder(saved.workspacePath, saved);
      setView("conversation");
      // Read from its record; its Agent starts when it is used. An
      // answered replacement question starts it now.
      const params: OpenSessionParams = { sessionId: saved.sessionId, allowReplacement, deferStart: !allowReplacement };
      const opened = await callAgentd<CreateSessionResponse>("session.open", params);
      await hydrateOpenedSession(opened);
      return true;
    } catch (cause) {
      resetActiveSessionView();
      // The Agent having lost its side of a conversation is a question,
      // not a failure. Ask it instead of reporting an error whose only
      // remaining action was to delete the session.
      const detail = replaceableRecoveryDetail(cause instanceof Error ? cause.message : String(cause));
      if (detail && !allowReplacement) {
        setRecoveryChoice({ session: saved, detail });
        return false;
      }
      reportError(cause);
      return false;
    } finally {
      setOpeningSessionId(undefined);
    }
  }

  /**
   * Claude Code purged a folder's local data: the conversations it ended
   * read again, so the one on screen says it is read-only and why.
   */
  async function claudePurged(sessionIds: string[]) {
    try {
      setDurableState(await callAgentd<GetDurableStateResponse>("state.snapshot", {}));
      const active = activeSessionIdRef.current;
      if (active && sessionIds.includes(active)) {
        const params: OpenSessionParams = { sessionId: active, allowReplacement: false, deferStart: true };
        await hydrateOpenedSession(await callAgentd<CreateSessionResponse>("session.open", params));
      }
    } catch (cause) {
      reportError(cause);
    }
  }

  /**
   * A move ended. The service took the conversation up in its new
   * folder, so it is read again from there; a move that did not finish shows
   * where the composer was until it is finished.
   */
  async function finishMove(operation: SessionMoveOperation) {
    setMoveDestination(undefined);
    sessionMoves.apply(operation);
    setPlaceRefresh((count) => count + 1);
    try {
      setDurableState(await callAgentd<GetDurableStateResponse>("state.snapshot", {}));
      if (operation.phase === "completed" && !operation.requiresRecovery && activeSessionIdRef.current === operation.sessionId) {
        const params: OpenSessionParams = { sessionId: operation.sessionId, allowReplacement: false, deferStart: false };
        await hydrateOpenedSession(await callAgentd<CreateSessionResponse>("session.open", params));
      }
    } catch (cause) {
      reportError(cause);
    }
  }

  async function confirmRecoveryReplacement() {
    if (!recoveryChoice) return;
    const saved = recoveryChoice.session;
    setReplacingRecovery(true);
    try {
      // The second open carries the answer. `nativeResumed` still reports what
      // actually happened, so the transcript notice says the Agent started
      // without its earlier context. A conversation already shown from its
      // record only needs its Agent started.
      if (activeSessionIdRef.current === saved.sessionId) await ensureLive(saved.sessionId, true);
      else await openSavedSession(saved, true);
    } finally {
      setReplacingRecovery(false);
      setRecoveryChoice(undefined);
    }
  }

  /**
   * Start the Agent of a conversation opened from its record, once:
   * a caller arriving while it starts waits for the same start. True once
   * the conversation is live. An Agent that cannot resume the conversation
   * asks the replacement question, as opening used to.
   */
  function ensureLive(sessionId: string, allowReplacement = false): Promise<boolean> {
    if (liveSessionIdsRef.current.has(sessionId)) return Promise.resolve(true);
    const pending = startingAgentsRef.current.get(sessionId);
    if (pending) return pending;
    const start = (async () => {
      setStartingAgentSessionId(sessionId);
      try {
        const params: OpenSessionParams = { sessionId, allowReplacement };
        const opened = await callAgentd<CreateSessionResponse>("session.open", params);
        // A retired route reads but never starts.
        if (opened.unavailableReason) throw new Error(opened.unavailableReason);
        liveSessionIdsRef.current = new Set(liveSessionIdsRef.current).add(sessionId);
        setLiveSessionIds((current) => new Set(current).add(sessionId));
        setLiveSessionActivity((current) => ({ ...current, [sessionId]: opened.snapshot.turns.some((item) => item.status === "running") ? "running" : "ready" }));
        warmFailedRef.current.delete(sessionId);
        if (activeSessionIdRef.current === sessionId) {
          setSession(opened);
          // The Agent kept nothing of it: say so where there was something.
          if (!opened.nativeResumed && opened.snapshot.turns.length > 0) setRecoveryNotice(uiText.recovery.fresh);
        }
        return true;
      } catch (cause) {
        warmFailedRef.current.add(sessionId);
        const detail = replaceableRecoveryDetail(cause instanceof Error ? cause.message : String(cause));
        const saved = durableStateRef.current?.sessions.find((item) => item.sessionId === sessionId);
        if (detail && saved) setRecoveryChoice({ session: saved, detail });
        else reportError(cause);
        return false;
      } finally {
        startingAgentsRef.current.delete(sessionId);
        setStartingAgentSessionId((current) => current === sessionId ? undefined : current);
      }
    })();
    startingAgentsRef.current.set(sessionId, start);
    return start;
  }

  /** Typing in a conversation opened from its record starts its Agent. */
  function warmActiveConversation(text: string) {
    if (!text || !session || session.unavailableReason || connection !== "connected") return;
    const sessionId = session.snapshot.sessionId;
    if (liveSessionIdsRef.current.has(sessionId) || warmFailedRef.current.has(sessionId)) return;
    void ensureLive(sessionId);
  }

  async function updateSavedSession(params: UpdateDurableSessionParams) {
    try {
      const updated = await callAgentd<DurableSession>("session.update", params);
      setDurableState((current) => current ? {
        ...current,
        sessions: current.sessions.map((session) => session.sessionId === updated.sessionId ? updated : session),
      } : current);
    } catch (cause) {
      reportError(cause);
    }
  }

  async function configureTeam(sessionId: string, settings: TeamSettings) {
    try {
      const response = await callAgentd<TeamResponse>("team.configure", { sessionId, settings });
      setTeams((current) => ({ ...current, [sessionId]: response.team }));
      return true;
    } catch (cause) {
      reportError(cause);
      return false;
    }
  }

  async function stopTeamHeads(sessionId: string, headSessionId?: string) {
    try {
      const response = await callAgentd<StopTeamHeadsResponse>("team.stop", { sessionId, headSessionId });
      setTeams((current) => ({ ...current, [sessionId]: response.team }));
    } catch (cause) {
      reportError(cause);
    }
  }

  async function mergeTeamHead(sessionId: string, headSessionId: string) {
    try {
      const response = await callAgentd<MergeTeamHeadResponse>("team.merge", { sessionId, headSessionId } satisfies MergeTeamHeadParams);
      setTeams((current) => ({ ...current, [sessionId]: response.team }));
    } catch (cause) {
      reportError(cause);
    }
  }

  function openTeamConversation(sessionId: string) {
    const saved = durableState?.sessions.find((candidate) => candidate.sessionId === sessionId);
    if (saved) void openSavedSession(saved);
  }

  /** A run the composer started takes its words, and shows in the Collaboration tab. */
  async function startRun(create: () => Promise<unknown>, clear: () => void = () => setPrompt("")) {
    await create();
    clear();
    openDock("collaboration");
  }

  /** A discussion is held in the middle, in place of the conversation, until closed. */
  function openDiscussion(runId: string) {
    setDiscussionRunId(runId);
    setView("discussion");
  }

  /** A discussion the composer started takes its words, and opens in the middle. */
  async function startDiscussion(params: CreateDiscussionParams, clear: () => void = () => setPrompt("")) {
    const run = await runs.createDiscussion(params);
    clear();
    openDiscussion(run.runId);
  }

  /** False when agentd could not delete it; a conversation already gone counts as deleted. */
  async function deleteSavedSession(sessionId: string): Promise<boolean> {
    try {
      const result = await callAgentd<DeleteSessionResponse>("session.delete", { sessionId } satisfies DeleteSessionParams);
      if (session?.snapshot.sessionId === sessionId) {
        resetActiveSessionView();
      }
      if (result.deleted) forgetDeletedSession(sessionId);
      // `retained` repeats what the confirmation said (native history is the
      // Agent's own); a warning is news.
      const warnings = result.warnings ?? [];
      if (warnings.length > 0) setDeletionWarnings((current) => [...new Set([...current, ...warnings])]);
      return true;
    } catch (cause) {
      // Saved side chats are deleted first, one by one, where they are listed: the service refuses the whole deletion.
      const blocking = savedSidesBlockingDelete(cause instanceof Error ? cause.message : String(cause));
      if (blocking !== undefined) setError(uiText.side.deleteSidesFirst(blocking));
      else reportSideError(cause);
      return false;
    }
  }

  /** What the desktop held of a conversation deleted here or on a paired phone. */
  function forgetDeletedSession(sessionId: string) {
    sideConversations.forget(sessionId);
    const { removed: dismissed, remaining } = removeSessionApprovals(approvalsRef.current, sessionId);
    approvalsRef.current = remaining;
    setApprovals(remaining);
    for (const pending of dismissed) refuseApproval(pending);
    setLiveSessionIds((current) => {
      const next = new Set(current);
      next.delete(sessionId);
      return next;
    });
    setLiveSessionActivity((current) => {
      const next = { ...current };
      delete next[sessionId];
      return next;
    });
    setDurableState((current) => current ? {
      ...current,
      sessions: current.sessions.filter((item) => item.sessionId !== sessionId),
    } : current);
  }

  // A paired phone renamed, favoured, archived or deleted a conversation:
  // the list is read again, and one deleted there leaves the view here.
  phoneSessionsChangedRef.current = (event) => {
    if (event.deleted) {
      if (activeSessionIdRef.current === event.sessionId) resetActiveSessionView();
      forgetDeletedSession(event.sessionId);
    }
    void callAgentd<GetDurableStateResponse>("state.snapshot", {}).then(setDurableState).catch(reportError);
  };

  /**
   * A conversation exported by its service (`session.export`, Codex's of
   * 2026-11-23): Markdown of what was said and done, its secrets taken out,
   * open or closed. Saved where the person chooses, or copied.
   */
  async function exportSavedSession(saved: DurableSession, to: "file" | "clipboard") {
    try {
      const exported = await callAgentd<ExportSessionResponse>("session.export", { sessionId: saved.sessionId } satisfies ExportSessionParams);
      if (exported.kind !== "text") return;
      // Its earliest part may be gone from Synchord's record: said, not hidden.
      const partial = exported.historyComplete ? "" : ` ${uiText.workbench.exportPartial}`;
      if (to === "clipboard") {
        await navigator.clipboard.writeText(exported.markdown);
        setError(undefined);
        setRecoveryNotice(uiText.workbench.exportCopied + partial);
        return;
      }
      // Named after the export's own heading, which the service has taken the
      // credentials out of: a title is the first words of the first message,
      // a token typed there included (review round 12).
      const heading = /^# (.+)$/m.exec(exported.markdown)?.[1]?.trim();
      const savedTo = await saveTextFile(heading || workspaceName(saved.workspacePath), exported.markdown);
      if (!savedTo) return;
      setError(undefined);
      setRecoveryNotice(uiText.workbench.exportSaved(savedTo) + partial);
    } catch (cause) {
      // Over 2 MiB the service writes a file of its own on its side; not offered here yet.
      if (/too large to return as text/.test(String(cause))) setError(uiText.workbench.exportTooLarge);
      else reportError(cause);
    }
  }

  async function readSavedSessionEvents(sessionId: string): Promise<SessionEvent[]> {
    return readAllSessionEvents(sessionId, (afterSeq) => {
      const params: ReadSessionEventsParams = { sessionId, afterSeq };
      return callAgentd<ReadSessionEventsResponse>("session.events", params);
    });
  }

  async function compareWithActive(saved: DurableSession) {
    if (!session || saved.sessionId === session.snapshot.sessionId) return;
    const activeSaved = durableState?.sessions.find((item) => item.sessionId === session.snapshot.sessionId);
    if (!activeSaved) return;
    setError(undefined);
    try {
      const otherEvents = await readSavedSessionEvents(saved.sessionId);
      setComparison({
        sides: [
          {
            agentName: session.agent.name,
            title: activeSaved.title || workspaceName(activeSaved.workspacePath),
            workspacePath: activeSaved.workspacePath,
            turns: workflowTurns(events),
          },
          {
            agentName: agents.find((agent) => agent.id === saved.agent)?.name ?? saved.agent,
            title: saved.title || workspaceName(saved.workspacePath),
            workspacePath: saved.workspacePath,
            turns: workflowTurns(otherEvents),
          },
        ],
      });
      setView("compare");
    } catch (cause) {
      reportError(cause);
    }
  }

  /**
   * Ask for a review of the conversation in view (stage 5). An existing
   * reviewer opened from its record starts its Agent first; a new one
   * joins the list.
   */
  async function requestReview(implementerId: string, reviewer: ReviewerChoice, brief: string, expectedWorkspaceTree: string | undefined) {
    if (reviewer.type === "existing" && !(await ensureLive(reviewer.sessionId))) throw new Error(reviewText.openImplementer);
    const review = await reviews.request({ sessionId: implementerId, reviewer, brief, expectedWorkspaceTree });
    setDurableState(await callAgentd<GetDurableStateResponse>("state.snapshot", {}));
    setRecoveryNotice(reviewText.requested(agentDisplayName(review.reviewerAgent)));
    openDock("review");
  }

  /**
   * Give a finished round's findings back to the implementer as its next
   * message; its Agent starts first when it was opened from its record, and it comes into view to show the turn.
   */
  async function returnReviewFindings(review: Review, round: number, note: string, stale: boolean) {
    const implementer = durableState?.sessions.find((saved) => saved.sessionId === review.implementerSessionId);
    if (!implementer || !(await ensureLive(implementer.sessionId))) throw new Error(reviewText.openImplementer);
    await reviews.returnFindings({ reviewId: review.reviewId, round, ...(note ? { note } : {}), ...(stale ? { acknowledgeStale: true } : {}) });
    if (session?.snapshot.sessionId !== implementer.sessionId) await openSavedSession(implementer);
    setRecoveryNotice(reviewText.returned(implementer.title || workspaceName(implementer.workspacePath)));
  }

  /** Ask a review's reviewer for another round; its Agent starts first. */
  async function requestNextRound(review: Review, brief: string, expectedWorkspaceTree: string | undefined) {
    if (!(await ensureLive(review.reviewerSessionId))) throw new Error(reviewText.openReviewer);
    const next = await reviews.next({ reviewId: review.reviewId, brief, expectedWorkspaceTree });
    setRecoveryNotice(reviewText.nextAsked(agentDisplayName(next.reviewerAgent), next.rounds.at(-1)?.round ?? 0));
    openDock("review");
  }

  /** The request dialog: a new review of the conversation in view, or another round of one. */
  function reviewRequestDialog() {
    if (!reviewRequest || connection !== "connected" || !durableState) return null;
    const next = reviewRequest.nextOf;
    const implementerId = next?.implementerSessionId ?? session?.snapshot.sessionId;
    const implementer = durableState.sessions.find((saved) => saved.sessionId === implementerId);
    if (!implementerId || !implementer) return null;
    const inView = session?.snapshot.sessionId === implementerId;
    const reviewer = next && durableState.sessions.find((saved) => saved.sessionId === next.reviewerSessionId);
    return <ReviewRequestDialog agents={teamAgentChoices} busy={inView ? Boolean(turn) : interactionActivity[implementerId] === "running"} initialReviewerId={reviewRequest.reviewerId}
      implementer={{ sessionId: implementerId, title: implementer.title || workspaceName(implementer.workspacePath), agent: implementer.agent, agentName: agentDisplayName(implementer.agent), workspacePath: inView && session ? session.snapshot.workspacePath : implementer.workspacePath }}
      key={`${implementerId}:${next?.reviewId ?? ""}`}
      nextRound={next && { round: (next.rounds.at(-1)?.round ?? 0) + 1, reviewerTitle: reviewer?.title || agentDisplayName(next.reviewerAgent), reviewerAgent: next.reviewerAgent }}
      onClose={() => setReviewRequest(undefined)} onPrepare={() => reviews.prepare(implementerId, next?.reviewId)}
      onRequest={(choice, brief, expectedWorkspaceTree) => next ? requestNextRound(next, brief, expectedWorkspaceTree) : requestReview(implementerId, choice!, brief, expectedWorkspaceTree)}
      renderAvatar={renderTeamAvatar} sessionLabel={workflowSessionLabel} sessions={durableState.sessions} />;
  }

  function workflowSessionLabel(saved: DurableSession) {
    const agent = displayAgents.find((item) => item.id === saved.agent);
    return `${agent?.name ?? saved.agent} · ${saved.title || workspaceName(saved.workspacePath)}`;
  }

  function sendSequentialStep(sessionId: string, nextPrompt: string): Promise<string | undefined> {
    const sent = startSequentialStep(sessionId, nextPrompt);
    sequentialSendRef.current = sent;
    return sent;
  }

  async function startSequentialStep(sessionId: string, nextPrompt: string): Promise<string | undefined> {
    try {
      const saved = durableState?.sessions.find((item) => item.sessionId === sessionId);
      if (!saved) return undefined;
      if (session?.snapshot.sessionId !== sessionId && !await openSavedSession(saved)) return undefined;
      // Opened from its record, its Agent starts before the step.
      if (!(await ensureLive(sessionId))) return undefined;
      const started = await callAgentd<StartTurnResponse>("turn.start", {
        sessionId,
        prompt: nextPrompt,
        attachments: [],
      });
      return started.turnId;
    } catch (cause) {
      reportError(cause);
      return undefined;
    }
  }

  async function cancelSequentialTurn(sessionId: string, turnId: string): Promise<boolean> {
    try {
      const result = await callAgentd<CancelTurnResponse>("turn.cancel", { sessionId, turnId } satisfies CancelTurnParams);
      return result.cancelled;
    } catch (cause) {
      reportError(cause);
      return false;
    }
  }

  async function alignFanoutSessions(sessionIds: string[]) {
    if (!durableState) return;
    try {
      const inputs = [];
      for (const sessionId of sessionIds) {
        const saved = durableState.sessions.find((item) => item.sessionId === sessionId);
        if (!saved) continue;
        inputs.push({
          sessionId,
          agentName: agents.find((agent) => agent.id === saved.agent)?.name ?? saved.agent,
          title: saved.title || workspaceName(saved.workspacePath),
          workspacePath: saved.workspacePath,
          events: await readSavedSessionEvents(sessionId),
        });
      }
      setComparison({
        sides: comparisonSidesFromOutcomes(alignFanoutResults(inputs)),
        subtitle: uiText.comparison.alignedSubtitle,
        title: uiText.comparison.fanoutTitle,
      });
      setFanoutOpen(false);
      setView("compare");
    } catch (cause) {
      reportError(cause);
    }
  }

  async function alignSequentialRun() {
    const run = sequentialRunRef.current;
    if (!run || !durableState) return;
    try {
      const inputs = [];
      for (const step of run.steps) {
        const saved = durableState.sessions.find((item) => item.sessionId === step.sessionId);
        inputs.push({
          sessionId: step.sessionId,
          agentName: saved ? agents.find((agent) => agent.id === saved.agent)?.name ?? saved.agent : step.sessionId,
          title: saved?.title || saved?.workspacePath || step.workspacePath,
          workspacePath: saved?.workspacePath ?? step.workspacePath,
          events: saved ? await readSavedSessionEvents(step.sessionId) : [],
        });
      }
      setComparison({
        sides: comparisonSidesFromOutcomes(alignSequentialResults(run, inputs)),
        subtitle: uiText.comparison.alignedSubtitle,
        title: uiText.comparison.sequentialTitle,
      });
      setSequentialOpen(false);
      setView("compare");
    } catch (cause) {
      reportError(cause);
    }
  }

  async function copyDiagnostics() {
    try {
      await navigator.clipboard.writeText(diagnosticReport({
        generatedAt: new Date().toISOString(),
        connection,
        protocolVersion,
        agents,
        health: agentHealth,
        lines: stderr,
      }));
      setError(undefined);
      setRecoveryNotice(uiText.workbench.diagnosticsCopied);
    } catch (cause) {
      reportError(cause);
    }
  }

  /**
   * Enter, Send and Steer all come here, so a command reaches its executor
   * whichever the user pressed. Synchord's own commands run at once, even
   * mid-turn; an Agent command is its own turn, so while one runs it waits in
   * the queue instead of being steered in as text; a bare configuration
   * command opens the control that sets it.
   */
  /**
   * Antigravity's plan review: the comments
   * gathered on its documents, with what was typed, sent as its own review
   * turn (`session.artifacts.review`), changes asked for; or the plan approved,
   * its own app's Proceed, with any comments gathered. The URIs are the
   * service's, asked for as it is sent.
   */
  async function submitArtifactReview(decision: ArtifactReviewDecision, artifactName?: string) {
    if (!session || turn || startingTurnRef.current) return;
    const sessionId = session.snapshot.sessionId;
    const pending = artifactComments[sessionId] ?? [];
    const typed = decision === "request_changes" ? promptRef.current.trim() : "";
    startingTurnRef.current = true;
    setSubmittingSessionId(sessionId);
    if (typed) setPrompt("");
    const giveBack = () => { if (typed && activeSessionIdRef.current === sessionId) setPrompt(typed); };
    try {
      if (!(await ensureLive(sessionId))) { giveBack(); return; }
      const listed = await callAgentd<ListSessionArtifactsResponse>("session.artifacts.list", { sessionId, includeContent: false });
      const uriOf = (name: string) => listed.artifacts.find((each) => each.name === name)?.uri;
      const comments = wireComments(pending, uriOf);
      if (comments.length < pending.length) throw new Error(uiText.artifactReview.documentGone);
      const approved = artifactName ? uriOf(artifactName) : undefined;
      const params: SubmitArtifactReviewParams = { sessionId, decision, artifactUris: approved ? [approved] : [], comments, ...(typed ? { prompt: typed } : {}) };
      const started = await callAgentd<SubmitArtifactReviewResponse>("session.artifacts.review", params);
      setArtifactComments((all) => { const rest = { ...all }; delete rest[sessionId]; return rest; });
      if (activeSessionIdRef.current !== sessionId) return;
      if (!endedTurnsRef.current.includes(started.turnId)) setTurn({ turnId: started.turnId });
      scrollConversationToLatest();
    } catch (cause) {
      giveBack();
      reportError(cause);
    } finally {
      startingTurnRef.current = false;
      setSubmittingSessionId(undefined);
    }
  }

  async function submitComposer(steer: boolean) {
    if (!session) return;
    // Comments gathered on Antigravity's plan go with this message, as its review.
    if (!turn && artifactReview && reviewComments.length > 0) { await submitArtifactReview("request_changes"); return; }
    const text = promptRef.current.trim();
    if (!selectedSkillRef.current && text.startsWith("/")) {
      const typed = resolveTypedCommand(text, menuEntries);
      // Claude Code's `/batch` starts many agents that each open a pull request: asked first.
      if (session.agent.id === "claude" && typed?.entry.command?.name === "batch" && !typed.entry.unavailable && !batchAnswered.current) {
        setBatchAsked({ steer });
        return;
      }
      batchAnswered.current = false;
      if (typed?.entry.action) {
        runComposerAction(typed.entry.action, typed.argument, typed.entry.name);
        return;
      }
      const action = typed?.entry.command?.action;
      if (action?.type === "fork_session") { await forkConversation(); return; }
      if (action?.type === "rewind_files" || action?.type === "rewind_conversation") { void openRewind(); return; }
      if (action?.type === "manage_memories") { await openMemories(); return; }
      if (action?.type === "manage_experimental_features") { await openExperimental(); return; }
      if (action?.type === "manage_privacy") { await openPrivacy(); return; }
      if (action?.type === "manage_agent_settings" || action?.type === "manage_grok_settings") { await openAgentSettings(); return; }
      if (action?.type === "import_setup") { await openImport(); return; }
      if (action?.type === "manage_permissions") { openPermissions(); return; }
      if (action?.type === "manage_memory_files") { await openMemoryFiles(); return; }
      if (action?.type === "add_directory") { openPermissions(false, "folders", typed?.argument ?? ""); return; }
      if (action?.type === "show_subagents") { await openSubagents(); return; }
      if (action?.type === "open_side_conversation") { await openSide(typed?.argument ?? ""); return; }
      if (action?.type === "change_directory") { if (await changeDirectory(typed?.argument ?? "")) setPrompt(""); return; }
      if (action?.type === "import_claude_setup") { await openConfigImport("claude", typed?.argument ?? ""); return; }
      if (action?.type === "import_grok_claude") { await openConfigImport("grok", ""); return; }
      if (action?.type === "show_working_directory") {
        if (typed?.argument) { setError(uiText.workbench.commandUsage("/pwd")); return; }
        setPrompt("");
        showWorkingDirectory();
        return;
      }
      if (action?.type === "manage_goal") { if (await manageGoal(typed?.argument ?? "")) setPrompt(""); return; }
      if (action?.type === "set_config_option" && (turn || !typed?.argument)) {
        if (turn) { setError(uiText.commandMenu.waitForTurn); return; }
        configureFromCommand(action.config_id);
        return;
      }
      if (typed && turn) {
        if (typed.entry.unavailable) { setError(typed.entry.unavailable); return; }
        await enqueuePrompt();
        return;
      }
    }
    if (steer && canSteer && !picturesWait) await steerTurn();
    else await startTurn();
  }

  // A reply from a row of the transcript (a plan to approve). Stable, as the
  // transcript's turns are memoized. A conversation whose Agent is at hand
  // sends it as the composer would; one not started yet gets it in the
  // composer, to send as the person's own.
  const replyRef = useRef<(text: string) => void>(() => undefined);
  replyRef.current = (text) => {
    if (!session || turn) return;
    if (session.snapshot.runtime === "ready") void startTurn({ sessionId: session.snapshot.sessionId, prompt: text });
    else setPrompt(text);
  };
  const replyFromTranscript = useCallback((text: string) => replyRef.current(text), []);

  async function startTurn(commandRequest?: Pick<StartTurnParams, "sessionId" | "prompt">) {
    if (session?.unavailableReason || session?.snapshot.messagesClosed) return;
    if (!session) return;
    if (commandRequest && (commandRequest.sessionId !== session.snapshot.sessionId
      || commandRequest.sessionId !== activeSessionIdRef.current || connection !== "connected"
      || session.snapshot.runtime !== "ready" || turn)) return;
    const submitted = skillDraft((commandRequest?.prompt ?? promptRef.current).trim(), commandRequest ? undefined : selectedSkillRef.current, skills.data);
    const submittedPrompt = submitted.prompt;
    const submittedSkill = submitted.skill;
    const submittedAttachments = commandRequest ? [] : pendingAttachments;
    const submittedReferences = commandRequest ? [] : references;
    if (!submittedPrompt && submittedAttachments.length === 0 && !submittedSkill) return;
    // A send already in flight. `turn` is not set until `turn.start` answers,
    // and the composer used to keep its text until then, so a second Enter
    // inside that window passed every check below and started a second turn
    // with the same words. Reported from use as one message arriving twice --
    // Mod+Enter hid it, because a two-hand chord is not double-pressed.
    if (startingTurnRef.current) return;
    if (configChanging) {
      setError(uiText.workbench.waitConfigChange);
      return;
    }
    setError(undefined);
    // `/model <model> <message>`: the words alone, on that model for this message.
    const oneTurn = !submittedSkill && !commandRequest
      ? oneTurnModel(submittedPrompt, session.snapshot.commands, session.snapshot.configOptions) : undefined;
    if (oneTurn && !oneTurn.live && !oneTurn.sameAsCurrent) {
      setError(uiText.oneTurnModel.notLive(session.agent.name));
      return;
    }
    const sentPrompt = oneTurn?.prompt ?? submittedPrompt;
    if (!oneTurn && !submittedSkill && submittedPrompt.startsWith("/")) {
      const resolved = resolveSlashCommand(submittedPrompt, interfaceCommands);
      if (!resolved) {
        setError(uiText.commandMenu.unknown);
        return;
      }
      if (resolved.command.action.type === "set_config_option") {
        const configId = resolved.command.action.config_id;
        if (!resolved.argument) {
          setError(uiText.workbench.commandUsage(`/${resolved.command.name} ${resolved.command.inputHint ?? "<value>"}`));
          return;
        }
        const option = session.snapshot.configOptions.find(
          (candidate) => candidate.id === configId,
        );
        const choice = option?.choices.find((candidate) =>
          candidate.value.toLocaleLowerCase() === resolved.argument.toLocaleLowerCase()
            || candidate.name.toLocaleLowerCase() === resolved.argument.toLocaleLowerCase());
        if (!option || (option.choices.length > 0 && !choice)) {
          setError(uiText.workbench.invalidConfigValue(option?.name, resolved.argument));
          return;
        }
        if (await setSessionConfigOption(option.id, choice?.value ?? resolved.argument) && !commandRequest) setPrompt("");
        return;
      }
      if ((resolved.command.action.type === "show_session_context"
        || resolved.command.action.type === "show_usage"
        || resolved.command.action.type === "show_skills"
        || resolved.command.action.type === "show_working_directory") && resolved.argument) {
        setError(uiText.workbench.commandUsage(`/${resolved.command.name}`));
        return;
      }
      if (resolved.command.action.type === "manage_goal") {
        if (await manageGoal(resolved.argument) && !commandRequest) setPrompt("");
        return;
      }
      if (resolved.command.action.type === "rewind_files" || resolved.command.action.type === "rewind_conversation") {
        await openRewind();
        return;
      }
      if (resolved.command.action.type === "manage_memories") {
        await openMemories(Boolean(commandRequest));
        return;
      }
      if (resolved.command.action.type === "manage_experimental_features") {
        await openExperimental(Boolean(commandRequest));
        return;
      }
      if (resolved.command.action.type === "manage_privacy") {
        await openPrivacy(Boolean(commandRequest));
        return;
      }
      if (resolved.command.action.type === "manage_agent_settings" || resolved.command.action.type === "manage_grok_settings") {
        await openAgentSettings(Boolean(commandRequest), resolved.argument);
        return;
      }
      if (resolved.command.action.type === "import_setup") {
        await openImport(Boolean(commandRequest));
        return;
      }
      if (resolved.command.action.type === "manage_permissions") {
        openPermissions(Boolean(commandRequest));
        return;
      }
      if (resolved.command.action.type === "manage_memory_files") {
        await openMemoryFiles(Boolean(commandRequest));
        return;
      }
      if (resolved.command.action.type === "add_directory") {
        openPermissions(Boolean(commandRequest), "folders", resolved.argument);
        return;
      }
      if (resolved.command.action.type === "show_subagents") {
        await openSubagents(Boolean(commandRequest));
        return;
      }
      if (resolved.command.action.type === "open_side_conversation") {
        if (!commandRequest) await openSide(resolved.argument);
        return;
      }
      if (resolved.command.action.type === "change_directory") {
        if (await changeDirectory(resolved.argument) && !commandRequest) setPrompt("");
        return;
      }
      if (resolved.command.action.type === "import_claude_setup") {
        await openConfigImport("claude", resolved.argument);
        return;
      }
      if (resolved.command.action.type === "import_grok_claude") {
        await openConfigImport("grok", "");
        return;
      }
      if (resolved.command.action.type === "show_working_directory") {
        showWorkingDirectory();
        if (!commandRequest) setPrompt("");
        return;
      }
      if (resolved.command.action.type === "unavailable") {
        setError(resolved.command.action.reason);
        return;
      }
    }
    if (submitMode === "queue") {
      await enqueuePrompt();
      return;
    }
    startingTurnRef.current = true;
    setSubmittingSessionId(session.snapshot.sessionId);
    // Emptied before the await, not after. The flag alone would stop a second
    // turn, but the composer still reading back what was just sent is the part
    // that made a second Enter look reasonable.
    // A command launched from Tools & extensions has its own input. Keep the
    // user's unsent composer text and attachments through success or failure.
    if (!commandRequest) {
      setPrompt("");
      setSelectedSkill(undefined);
      setPendingAttachments([]);
      if (submittedReferences.length > 0) setReferences(session.snapshot.sessionId, []);
    }
    // Handed back rather than lost: a turn that never started leaves the
    // words the user's, and retyping them is not their job.
    const giveBack = () => {
      if (commandRequest) return;
      if (submittedReferences.length > 0) setReferences(session.snapshot.sessionId, submittedReferences);
      if (activeSessionIdRef.current === session.snapshot.sessionId) {
        setPrompt(submittedPrompt);
        setSelectedSkill(submittedSkill);
        setPendingAttachments(submittedAttachments);
      } else {
        sessionDraftsRef.current.set(session.snapshot.sessionId, { prompt: submittedPrompt, attachments: submittedAttachments, skill: submittedSkill });
      }
    };
    try {
      scrollConversationToLatest();
      // Opened from its record, the conversation's Agent starts first.
      if (!(await ensureLive(session.snapshot.sessionId))) {
        giveBack();
        return;
      }
      // Stopped while its Agent started: the message was never sent.
      if (pendingStop.take(session.snapshot.sessionId)) {
        giveBack();
        return;
      }
      const params: StartTurnParams = {
        sessionId: session.snapshot.sessionId,
        prompt: sentPrompt,
        ...(oneTurn && !oneTurn.sameAsCurrent ? { modelForTurn: oneTurn.value } : {}),
        attachments: submittedAttachments.map((attachment) => attachment.wire) satisfies TurnAttachment[],
        ...(submittedSkill ? { skill: submittedSkill.invocation.reference } : {}),
        ...(submittedReferences.length > 0 ? { mentions: submittedReferences.map((reference) => reference.mention) } : {}),
      };
      const started = await callAgentd<StartTurnResponse>("turn.start", params);
      // Stopped while the turn started: it stops now that it has an id.
      if (pendingStop.take(params.sessionId)) {
        void callAgentd<CancelTurnResponse>("turn.cancel", { sessionId: params.sessionId, turnId: started.turnId } satisfies CancelTurnParams).catch(reportError);
      }
      if (activeSessionIdRef.current !== params.sessionId) return;
      if (!endedTurnsRef.current.includes(started.turnId)) setTurn(started);
      // The first words become the session's name. Nothing ever set one, so a
      // list of sessions in one workspace was a list of identical rows. They
      // are said to be derived: sent as a rename they were the person's own
      // title, which no title of the Agent's or a generated one may replace,
      // so none ever appeared on a conversation begun here (on a Muse Code conversation that kept its first sentence).
      const saved = durableState?.sessions.find((item) => item.sessionId === session.snapshot.sessionId);
      if (saved && needsDerivedTitle(saved.title)) {
        const derived = sessionTitleFromPrompt(submittedSkill ? `/${submittedSkill.invocation.name} ${submittedPrompt}` : sentPrompt);
        if (derived) void updateSavedSession({ sessionId: saved.sessionId, title: derived, titleSource: "derived" });
      }
      // Deduplicated, because the `turn_started` event normally arrives first
      // and has already added this turn. Appending unconditionally is what drew
      // every message twice.
      setConversationTurns((current) => adoptTurn(current, {
        turnId: started.turnId,
        prompt: sentPrompt,
        attachments: submittedAttachments.map((attachment) => attachment.summary),
        ...(submittedSkill ? { skill: submittedSkill.invocation } : {}),
      }));
    } catch (cause) {
      giveBack();
      reportError(cause);
    } finally {
      startingTurnRef.current = false;
      setSubmittingSessionId(undefined);
      // A stop the send could not use has nothing left to stop.
      pendingStop.take(session.snapshot.sessionId);
    }
  }

  useEffect(() => {
    // Wait for the new session and its controls. Consume the identity before
    // sending so StrictMode or a fast rerender cannot submit it twice.
    if (creatingSession || newConversationOpen || firstTurnRef.current !== session?.snapshot.sessionId || !firstTurnRef.current) return;
    firstTurnRef.current = undefined;
    void startTurn();
  }, [creatingSession, newConversationOpen, session?.snapshot.sessionId]);

  /**
   * Hold this message for after the running turn.
   *
   * Its own function rather than a branch of `startTurn`, because steering and
   * queueing do not compete: an Agent that can take a follow-up into the
   * running turn can also be given one to answer after it, and which the user
   * wants is theirs to say. Enter takes the immediate path where there is one;
   * this is the deliberate alternative.
   *
   * `agentd` holds the queue, so it survives this window closing.
   */
  async function enqueuePrompt() {
    const attachments = pendingAttachmentsRef.current;
    if (!session || startingTurnRef.current || (!promptRef.current.trim() && !selectedSkillRef.current && attachments.length === 0)) return;
    const sessionId = session.snapshot.sessionId;
    const draft = skillDraft(promptRef.current, selectedSkillRef.current, skills.data);
    const submitted = draft.prompt;
    const skill = draft.skill;
    if (!skill && submitted.trim().startsWith("/")) {
      const typed = resolveTypedCommand(submitted.trim(), menuEntries);
      if (typed?.entry.action) { runComposerAction(typed.entry.action, typed.argument, typed.entry.name); return; }
      if (!typed && !resolveSlashCommand(submitted.trim(), interfaceCommands)) { setError(uiText.commandMenu.unknown); return; }
    }
    // Antigravity's references are kept with the queued message, as its pictures are.
    const sentReferences = references;
    startingTurnRef.current = true;
    setSubmittingSessionId(session.snapshot.sessionId);
    setPrompt("");
    setSelectedSkill(undefined);
    setPendingAttachments([]);
    if (sentReferences.length > 0) setReferences(sessionId, []);
    try {
      // The service keeps the pictures with the queued message.
      const params: EnqueuePromptParams = { sessionId, prompt: submitted.trim(), ...(attachments.length ? { attachments: attachments.map((attachment) => attachment.wire) } : {}), ...(skill ? { skill: skill.invocation.reference } : {}),
        ...(sentReferences.length ? { mentions: sentReferences.map((reference) => reference.mention) } : {}) };
      const queued = await callAgentd<PromptQueueResponse>("turn.enqueue", params);
      setPromptQueues((current) => withQueue(current, sessionId, queued.queued));
    } catch (cause) {
      // What was typed and attached comes back as it was, pictures and references included.
      if (sentReferences.length > 0) setReferences(sessionId, sentReferences);
      if (activeSessionIdRef.current === sessionId) { setPrompt(submitted); setSelectedSkill(skill); setPendingAttachments(attachments); }
      else sessionDraftsRef.current.set(sessionId, { prompt: submitted, attachments, skill });
      reportError(cause);
    } finally { startingTurnRef.current = false; setSubmittingSessionId(undefined); }
  }

  /**
   * Start whatever the finished turn left waiting.
   *
   * `agentd` pops and starts in one call. Splitting it here is what would send
   * a message twice: a window that started the turn and then failed to dequeue
   * would replay the same prompt on its next drain.
   */
  async function drainPromptQueue(sessionId: string) {
    try {
      const params: StartNextQueuedPromptParams = { sessionId: sessionId as never };
      const result = await callAgentd<StartNextQueuedPromptResponse>("turn.startNextQueued", params);
      setPromptQueues((current) => withQueue(current, sessionId, result.queued));
      if (result.turnId) setTurn({ turnId: result.turnId });
    } catch (cause) {
      reportError(cause);
    }
  }

  /**
   * Start the first waiting message as the next turn. A stopped or failed
   * turn keeps its queue (Stop means stop, `shouldDrainQueueAfter`), and
   * nothing else sent it: only the next completed turn would have, after
   * whatever was typed in the meantime. agentd puts the
   * message back first in line if its turn does not start.
   */
  async function sendQueuedNow() {
    if (!session || turn || startingTurnRef.current) return;
    const sessionId = session.snapshot.sessionId;
    startingTurnRef.current = true;
    try {
      if (await ensureLive(sessionId)) await drainPromptQueue(sessionId);
    } finally { startingTurnRef.current = false; }
  }

  async function moveQueuedPrompt(queuedId: string, direction: QueueMove) {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    try {
      const params: MoveQueuedPromptParams = { sessionId, queuedId: queuedId as never, direction };
      const queued = await callAgentd<PromptQueueResponse>("turn.moveQueued", params);
      setPromptQueues((current) => withQueue(current, sessionId, queued.queued));
    } catch (cause) {
      reportError(cause);
    }
  }

  /** Ends an edit in place: kept on Enter or leaving the field, dropped on Escape. */
  function finishQueuedEdit(keep: boolean) {
    const editing = editingQueued;
    setEditingQueued(undefined);
    const entry = editing && sessionQueue.find((q) => q.id === editing.id);
    if (keep && editing && entry && editing.text !== entry.prompt) void editQueuedPrompt(editing.id, editing.text);
  }

  async function editQueuedPrompt(queuedId: string, text: string) {
    const entry = sessionQueue.find((q) => q.id === queuedId);
    if (!session || (!text.trim() && !entry?.skill && !entry?.attachments?.length)) return;
    const sessionId = session.snapshot.sessionId;
    try {
      const params: EditQueuedPromptParams = { sessionId, queuedId: queuedId as never, prompt: text.trim() };
      const queued = await callAgentd<PromptQueueResponse>("turn.editQueued", params);
      setPromptQueues((current) => withQueue(current, sessionId, queued.queued));
    } catch (cause) {
      reportError(cause);
    }
  }

  /**
   * Promote a waiting prompt into the turn that is running.
   *
   * `agentd` takes it off the queue and steers in one call, because the two
   * halves apart are how the same message gets sent twice — once into this turn
   * and again after it. Offered only where the process advertised steering;
   * everywhere else a queued prompt has nowhere to be promoted to.
   */
  async function steerQueuedPrompt(queuedId: string) {
    if (!session || !turn) return;
    const sessionId = session.snapshot.sessionId;
    try {
      const params: SteerQueuedPromptParams = { sessionId, turnId: turn.turnId, queuedId: queuedId as never };
      const queued = await callAgentd<PromptQueueResponse>("turn.steerQueued", params);
      setPromptQueues((current) => withQueue(current, sessionId, queued.queued));
    } catch (cause) {
      reportError(cause);
    }
  }

  async function unqueuePrompt(queuedId: string) {
    if (!session) return;
    const sessionId = session.snapshot.sessionId;
    try {
      const params: UnqueuePromptParams = { sessionId, queuedId: queuedId as never };
      const queued = await callAgentd<PromptQueueResponse>("turn.unqueue", params);
      setPromptQueues((current) => withQueue(current, sessionId, queued.queued));
    } catch (cause) {
      reportError(cause);
    }
  }

  async function cancelTurn() {
    if (!session || !turn) return;
    try {
      const params: CancelTurnParams = { sessionId: session.snapshot.sessionId, turnId: turn.turnId };
      const result = await callAgentd<CancelTurnResponse>("turn.cancel", params);
      if (!result.cancelled) setError("agentd did not have this turn as the active turn");
    } catch (cause) {
      reportError(cause);
    }
  }

  async function steerTurn() {
    const attachments = pendingAttachmentsRef.current;
    if (!session || !turn || startingTurnRef.current || (!promptRef.current.trim() && !selectedSkillRef.current && attachments.length === 0) || !canSteer) return;
    const sessionId = session.snapshot.sessionId;
    const draft = skillDraft(promptRef.current, selectedSkillRef.current, skills.data);
    const submitted = draft.prompt;
    const skill = draft.skill;
    // Antigravity takes its references into the running turn (its language server 2.34.0).
    const sentReferences = references;
    startingTurnRef.current = true;
    setSubmittingSessionId(session.snapshot.sessionId);
    setPrompt("");
    setSelectedSkill(undefined);
    setPendingAttachments([]);
    if (sentReferences.length > 0) setReferences(sessionId, []);
    try {
      const params: SteerTurnParams = { sessionId, turnId: turn.turnId, prompt: submitted.trim(), ...(attachments.length ? { attachments: attachments.map((attachment) => attachment.wire) } : {}), ...(skill ? { skill: skill.invocation.reference } : {}),
        ...(sentReferences.length ? { mentions: sentReferences.map((reference) => reference.mention) } : {}) };
      const result = await callAgentd<SteerTurnResponse>("turn.steer", params);
      if (!result.accepted) throw new Error(`${session.agent.name} no longer has this turn active`);
    } catch (cause) {
      // A refusal (Grok Build takes words alone into a running turn) keeps the
      // message and its pictures for the person to queue or send later; none
      // is dropped to make a retry pass.
      if (sentReferences.length > 0) setReferences(sessionId, sentReferences);
      if (activeSessionIdRef.current === sessionId) { setPrompt(submitted); setSelectedSkill(skill); setPendingAttachments(attachments); }
      else sessionDraftsRef.current.set(sessionId, { prompt: submitted, attachments, skill });
      reportError(cause);
    } finally { startingTurnRef.current = false; setSubmittingSessionId(undefined); }
  }

  async function applySessionConfigOption(configId: string, value: SessionConfigValue): Promise<boolean> {
    if (!session || turn) return false;
    const sessionId = session.snapshot.sessionId;
    // A setting is the Agent's to apply: one opened from its record starts
    // first.
    if (!(await ensureLive(sessionId))) return false;
    setError(undefined);
    // This change's own mark: a later change, in this conversation or another,
    // is not cleared when this one ends.
    const operation = {};
    configOperationRef.current = operation;
    setConfigChanging(configId);
    try {
      const params: SetSessionConfigOptionParams = { sessionId, configId, value };
      const result = await callAgentd<SetSessionConfigOptionResponse>("session.setConfigOption", params);
      // The answer is this conversation's controls, whichever is shown now.
      setSession((current) => current && current.snapshot.sessionId === sessionId ? {
        ...current,
        snapshot: { ...current.snapshot, configOptions: result.configOptions },
      } : current);
      return true;
    } catch (cause) {
      reportError(cause);
      return false;
    } finally {
      if (configOperationRef.current === operation) {
        configOperationRef.current = undefined;
        setConfigChanging(undefined);
      }
    }
  }

  async function setSessionConfigOption(configId: string, value: SessionConfigValue): Promise<boolean> {
    if (requiresDangerousConfigConfirmation(session?.agent.id, configId, value)) {
      setDangerousConfig({ configId, value });
      setDangerousConfigAcknowledged(false);
      return false;
    }
    return applySessionConfigOption(configId, value);
  }

  async function confirmDangerousConfig() {
    if (!dangerousConfig || !dangerousConfigAcknowledged) return;
    if (dangerousConfig.launch) {
      const mode = String(dangerousConfig.value);
      if (dangerousConfig.launch.standing) acceptDefaultMode(selectedAgent, mode);
      else setAcknowledgedLaunchMode(mode);
      setDangerousConfig(undefined);
      setDangerousConfigAcknowledged(false);
      // Confirmed is sent: the conversation starts now, with what was typed.
      void createSession(dangerousConfig.launch.prompt, mode);
      return;
    }
    if (await applySessionConfigOption(dangerousConfig.configId, dangerousConfig.value)) {
      setDangerousConfig(undefined);
      setDangerousConfigAcknowledged(false);
    }
  }

  function configureNewSessionFromActive(configId?: string, value?: SessionConfigValue) {
    if (!session) return;
    // Another of Claude Code's agents is a new conversation: it starts on that
    // agent, in this conversation's output style.
    if (configId === "agent_variant" && typeof value === "string") {
      const style = session.snapshot.configOptions.find((option) => option.id === "output_style")?.currentValue;
      startChoices.preset({ agent_variant: value, ...(typeof style === "string" ? { output_style: style } : {}) });
    }
    const currentModel = session.snapshot.configOptions.find((option) => option.id === "model")?.currentValue;
    const currentEffort = session.snapshot.configOptions.find((option) => option.id === "reasoning_effort")?.currentValue;
    const currentUltracode = session.snapshot.configOptions.find((option) => option.id === "ultracode")?.currentValue;
    const model = configId === "model" ? value : currentModel;
    const effort = configId === "reasoning_effort" ? value : currentEffort;
    setSelectedUltracode((configId === "ultracode" ? value : currentUltracode) === "on");
    setSelectedAgent(session.agent.id);
    // A new conversation takes the Agent's route of today, not a retired one
    // an old conversation still reads on.
    const descriptor = displayAgents.find((agent) => agent.id === session.agent.id);
    const transport = defaultSessionTransport(descriptor);
    setSelectedTransport(transport);
    // An approval mode only a new conversation can take (Grok Build's, fixed
    // at launch) is the one that conversation starts in; dangerous ones are
    // still confirmed when it is sent.
    const launchModes = descriptor?.permissionModes ?? [];
    const launchCapabilities = selectedSessionTransport(descriptor, transport)?.capabilities ?? descriptor?.capabilities ?? [];
    if (configId === "permission_mode" && typeof value === "string" && launchCapabilities.includes("launch_permission_mode") && launchModes.some((mode) => mode.value === value)) {
      carriedLaunchModeRef.current = { agent: session.agent.id, transport, mode: value };
      setSelectedPermissionMode(value);
    }
    setSelectedModel(typeof model === "string" ? model : "");
    setSelectedReasoningEffort(typeof effort === "string" ? effort : "");
    setSessionStartError(undefined);
    setNewConversationOpen(true);
  }

  async function answerApproval(optionId?: string, feedback?: string) {
    const approval = approvals[0];
    if (!approval || respondingApproval !== undefined) return;
    setRespondingApproval(approval.rpcId);
    try {
      const words = feedback?.trim();
      // Answered on a paired phone first, or withdrawn: it is settled, and
      // the dialog goes as it does after an answer here.
      await answerRequest(approval, optionId ? { optionId, ...(words ? { feedback: words } : {}) } : {}).catch((cause) => { if (!alreadySettled(cause)) throw cause; });
      setApprovalFeedback("");
      approvalsRef.current = approvalsRef.current.filter((pending) => pending !== approval);
      setApprovals(approvalsRef.current);
    } catch (cause) {
      reportError(cause);
    } finally {
      setRespondingApproval(undefined);
    }
  }

  /** With the host's keys for the request when it gave any. */
  function answerRequest(pending: PendingApproval, result: unknown): Promise<void> {
    const keys = requestKeys(pending);
    return keys ? respondAgentdRequest(pending.rpcId, result, keys) : respondAgentdRequest(pending.rpcId, result);
  }

  /** Refuses an approval that is going away; one the host no longer waits
   *  for -- answered on a phone, withdrawn by its Agent -- needs no refusal. */
  function refuseApproval(pending: PendingApproval) {
    void answerRequest(pending, {}).catch((cause) => { if (!alreadySettled(cause)) reportError(cause); });
  }

  function dismissApproval(dismissal: RequestKeys & { approvalId: string }) {
    const pending = dismissedApproval(approvalsRef.current, dismissal);
    if (!pending) return;
    // Words typed for this approval are not the next one's.
    if (approvalsRef.current[0] === pending) setApprovalFeedback("");
    approvalsRef.current = approvalsRef.current.filter((item) => item !== pending);
    setApprovals(approvalsRef.current);
    // The host settled its own dismissal; any other is still refused here.
    if (!dismissal.requestId) refuseApproval(pending);
  }

  // Stable, so `RichMessage`'s memo actually holds: an inline arrow here made
  // every message in the conversation re-parse on every streamed chunk.
  const openWorkspaceReferenceRef = useRef<(reference: WorkspaceReference) => void>(() => undefined);
  openWorkspaceReferenceRef.current = (reference) => void openWorkspaceReference(reference);
  const onOpenReference = useCallback(
    (reference: WorkspaceReference) => openWorkspaceReferenceRef.current(reference),
    [],
  );

  async function openWorkspaceReference(reference: WorkspaceReference) {
    // A prose reference like `crates/synchord-protocol` is a perfectly valid
    // contained path, so the evidence rules accept it — it just happens to
    // be a directory. Reading it as a file returned the raw transport error
    // `-32010: requested path is not a regular file`, which tells the reader
    // nothing about what to do. Ask what the path is before deciding.
    const sessionId = session?.snapshot.sessionId;
    if (sessionId) {
      try {
        const params: InspectWorkspacePathsParams = { sessionId, paths: [reference.path] };
        const response = await callAgentd<InspectWorkspacePathsResponse>("workspace.inspectPaths", params);
        const status = response.paths[0]?.status;
        if (status === "directory") {
          setError(uiText.workbench.referenceIsDirectory(reference.path));
          return;
        }
        if (status === "missing") {
          setError(uiText.workbench.referenceMissing(reference.path));
          return;
        }
      } catch {
        // Fall through: an inspection failure is not a reason to refuse the
        // read, and the read reports its own error honestly.
      }
    }
    void openWorkspaceFile(reference.path, reference);
  }

  function addTerminal() {
    addTerminalTab(terminalShells.includes(terminalLaunchChoice) ? terminalLaunchChoice : "default_shell");
  }

  function showTerminal() {
    // The terminal is the conversation's: in the full view, on its tab.
    setPanelTabChosenFor(undefined);
    if (terminalTabs.length === 0) addTerminal();
    else setTerminalCollapsed(false);
  }

  shortcutHandlerRef.current = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      const composer = Boolean(target?.closest(".composer"));
      const command = commandForKeyboardEvent(event, shortcuts, composer);
      if (!command) {
        // The panel's two fixed chords, Codex's, while nothing else is bound to them.
        const chord = shortcutChordFromEvent(event);
        // Find in the conversation, Codex's Ctrl+F likewise; a terminal keeps its own.
        if (chord === "Mod+F" && conversationInView && !document.querySelector('[aria-modal="true"]') && !target?.closest(".terminal-surface, .xterm")) {
          event.preventDefault();
          setFindOpen(true);
          setFindRequest((count) => count + 1);
          return;
        }
        if ((chord === "Mod+Shift+B" || chord === "Mod+Shift+F") && !document.querySelector('[aria-modal="true"]')) {
          event.preventDefault();
          if (chord === "Mod+Shift+B") openDock("new");
          else toggleFullView();
        }
        return;
      }
      if (document.querySelector('[aria-modal="true"]')) return;
      // While a run is set up from Collaborate, the composer's words are its
      // task: Enter goes to its Start, not to the Agent as a message.
      const setupStart = command === "send_or_steer" && composer ? document.querySelector<HTMLButtonElement>(".collab-layer[data-run-setup] .collab-go") : null;
      if (setupStart) {
        event.preventDefault();
        setupStart.focus();
        return;
      }
      if (target?.closest(".new-conversation")) {
        if (command === "send_or_steer") {
          event.preventDefault();
          if (connection === "connected" && newConversationPrompt.trim()) void createSession(newConversationPrompt);
          return;
        }
        if (command === "insert_newline") {
          event.preventDefault();
          const field = target.closest(".composer")?.querySelector("textarea");
          if (field) {
            const { value, caret } = insertLineBreak(field.value, { start: field.selectionStart, end: field.selectionEnd });
            setNewConversationPrompt(value);
            requestAnimationFrame(() => field.setSelectionRange(caret, caret));
          }
          return;
        }
      }
      if (target?.closest(".terminal-surface, .xterm") && command !== "stop_turn") return;
      event.preventDefault();
      if (command === "settings") { setSettingsSection(SETTINGS_SECTIONS[0]); setAgentSettingsOpen(true); }
      else if (command === "new_session" && !openingSessionId && !creatingSession) openNewConversation();
      else if (command === "toggle_left_panel") setLeftRailCollapsed((collapsed) => !collapsed);
      else if (command === "toggle_right_panel") toggleRightRail();
      else if (command === "show_files") openDock("files");
      else if (command === "toggle_file_focus") toggleFullView();
      else if (command === "toggle_terminal" && terminalHost) {
        if (terminalTabs.length > 0 && !terminalCollapsed && !fullViewPanel) setTerminalCollapsed(true); else showTerminal();
      } else if (command === "quick_file") {
        openDock("files");
        requestAnimationFrame(() => document.querySelector<HTMLInputElement>(".workspace-file-search input")?.focus());
      } else if (command === "show_activity") { setActivityView("session"); openDock("activity"); }
      else if (command === "show_health") showAgentHealth();
      else if (command === "cycle_transcript_view") {
        // The conversation being read: none while a page or a full-view panel covers it.
        const reading = view === "conversation" && !showNewConversation && !fullViewPanel ? session?.snapshot.sessionId : undefined;
        if (reading) transcriptViews.choose(reading, nextTranscriptView(transcriptViews.viewOf(reading)));
      }
      else if (command === "stop_turn" && turn) void cancelTurn();
      else if (command === "stop_turn" && submittingPrompt && session) pendingStop.request(session.snapshot.sessionId);
      // Enter sends, or while the Agent works does what the follow-up
      // setting says: queue by default, steer where steering was
      // chosen. The Steer button beside it always steers.
      else if (command === "send_or_steer") void submitComposer(followUp === "steer");
      else if (command === "insert_newline") {
        // Read from the element rather than from `prompt`: the caret lives in
        // the DOM, and inserting at the end of the state would move a break the
        // user placed mid-message down to the bottom of it.
        const field = target?.closest(".composer")?.querySelector("textarea");
        if (field) {
          const { value, caret } = insertLineBreak(field.value, { start: field.selectionStart, end: field.selectionEnd });
          setPrompt(value);
          requestAnimationFrame(() => field.setSelectionRange(caret, caret));
        }
      }
      else if (command === "previous_session" || command === "next_session") {
        const current = visibleSavedSessions.findIndex((saved) => saved.sessionId === session?.snapshot.sessionId);
        const delta = command === "previous_session" ? -1 : 1;
        const target = visibleSavedSessions[current < 0 ? 0 : (current + delta + visibleSavedSessions.length) % visibleSavedSessions.length];
        if (target) void openSavedSession(target);
      }
  };

  useEffect(() => {
    const handleShortcut = (event: KeyboardEvent) => shortcutHandlerRef.current(event);
    document.addEventListener("keydown", handleShortcut);
    return () => document.removeEventListener("keydown", handleShortcut);
  }, []);

  useEffect(() => {
    void setCompanionVisible(companionVisible);
  }, [companionVisible]);

  // Closed from its own menu: kept closed, as the setting says.
  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void listenCompanionClosed(() => setCompanionVisibleState(false)).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  useEffect(() => {
    const next = projectMachineStatus({
      connection,
      liveSessionIds,
      activity: interactionActivity,
      phases: liveSessionPhases,
      pendingApprovals: approvals.length + userInputs.queue.length,
      sessions: (durableState?.sessions ?? []).map((saved) => ({
        sessionId: saved.sessionId,
        agent: saved.agent,
        displayName: nameForAgent(agentPresentation, agents, saved.agent),
        title: saved.title || workspaceName(saved.workspacePath),
      })),
      // What the companion shows of each: an approval's call, an account's
      // most used window, a review or contest at work.
      approvals: approvals.map((pending) => pending.request),
      allowances: machineAllowances(agentHealth.map((health) => ({
        agent: health.id,
        displayName: nameForAgent(agentPresentation, agents, health.id),
        quotas: health.quotas,
      }))),
      reviewing: runs.runs.some((run) => isRunActive(run) && runKind(run) !== "discussion"),
      // Today's tokens by each Agent's own records, where it has a reading.
      today: (usageToday?.agents ?? []).filter((item) => !item.unavailable && item.counts.tokens > 0).map((item) => ({
        agent: item.agent,
        displayName: nameForAgent(agentPresentation, agents, item.agent),
        tokens: item.counts.tokens,
        partial: Boolean(item.unreadable),
      })),
    });
    if (sound === "attention") {
      for (const event of attentionEvents(machineStatusRef.current, next)) playAttentionSound(event);
    }
    machineStatusRef.current = next;
    void publishMachineStatus(next);
  }, [agentHealth, agentPresentation, agents, approvals, connection, durableState, interactionActivity, liveSessionIds, liveSessionPhases, runs.runs, sound, usageToday, userInputs.queue.length]);

  // Today's tokens for the companion's card: each Agent's own
  // records, read cheaply by the service's cache (`usage.today`), while the
  // companion is shown; again every five minutes, which also turns the day.
  useEffect(() => {
    if (connection !== "connected" || !companionVisible) return undefined;
    let live = true;
    const read = async () => {
      try {
        const otherHomes = await usageHomes();
        const reply = await callAgentd<ReadUsageTodayResponse>("usage.today", { utcOffsetMinutes: -new Date().getTimezoneOffset(), ...(otherHomes.length > 0 ? { otherHomes } : {}) } satisfies ReadUsageStatsParams);
        if (live) setUsageToday(reply);
      } catch {
        // An older service has no usage.today: the card says nothing of today.
      }
    };
    void read();
    const timer = window.setInterval(() => void read(), 5 * 60_000);
    return () => { live = false; window.clearInterval(timer); };
  }, [connection, companionVisible]);

  // What the companion asks of this window. The host
  // held each request to what the companion was shown; here it is decided as
  // it would be from the workbench, and only while the person allows it.
  const pendingDropRef = useRef<{ sessionId: string; files: File[] }>(undefined);
  const companionRequestsRef = useRef<Parameters<typeof listenCompanionRequests>[0]>(undefined);
  companionRequestsRef.current = {
    reply: ({ sessionId, text }) => {
      if (!readCompanionBehavior().actions || connection !== "connected" || !liveSessionIds.has(sessionId)) return;
      // A command needs the composer's own handling; the companion says so.
      if (/^[/$]/.test(text)) return;
      const active = activeSessionIdRef.current === sessionId;
      const activity = interactionActivity[sessionId];
      const busy = active ? Boolean(turn) || startingTurnRef.current : activity === "running" || activity === "waiting_approval";
      void (async () => {
        try {
          // Behind a turn at work it waits its turn, as the composer's queue does.
          if (busy) {
            const queued = await callAgentd<PromptQueueResponse>("turn.enqueue", { sessionId, prompt: text } satisfies EnqueuePromptParams);
            setPromptQueues((current) => withQueue(current, sessionId, queued.queued));
          } else if (active) await startTurn({ sessionId, prompt: text });
          else await callAgentd<StartTurnResponse>("turn.start", { sessionId, prompt: text, attachments: [] } satisfies StartTurnParams);
        } catch (cause) {
          reportError(cause);
        }
      })();
    },
    answer: ({ sessionId, approvalId, optionId }) => {
      if (!readCompanionBehavior().actions) return;
      const pending = approvalsRef.current.find((item) => item.request.sessionId === sessionId && item.request.approvalId === approvalId);
      if (!pending || !machineApproval(pending.request).simple || !pending.request.options.some((option) => option.optionId === optionId)) return;
      void (async () => {
        try {
          await answerRequest(pending, { optionId }).catch((cause) => { if (!alreadySettled(cause)) throw cause; });
          if (approvalsRef.current[0] === pending) setApprovalFeedback("");
          approvalsRef.current = approvalsRef.current.filter((item) => item !== pending);
          setApprovals(approvalsRef.current);
        } catch (cause) {
          reportError(cause);
        }
      })();
    },
    // Into the composer of the conversation in view, or of the one the
    // companion showed first once it is open; never sent from here.
    drop: ({ sessionId, files }) => {
      const made = files.map((file) => new File([new Uint8Array(file.bytes)], file.name, { type: file.type, lastModified: file.lastModified }));
      if (session && !showNewConversation) { void addAttachmentFiles(made); return; }
      const saved = sessionId ? durableState?.sessions.find((item) => item.sessionId === sessionId) : undefined;
      if (!saved) { setError(uiText.companion.dropNoConversation); return; }
      pendingDropRef.current = { sessionId: saved.sessionId, files: made };
      void openSavedSession(saved);
    },
  };
  useEffect(() => {
    const pending = pendingDropRef.current;
    if (!pending || !session || showNewConversation || session.snapshot.sessionId !== pending.sessionId) return;
    pendingDropRef.current = undefined;
    void addAttachmentFiles(pending.files);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once the conversation the files were dropped for is in view
  }, [session?.snapshot.sessionId, showNewConversation]);
  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void listenCompanionRequests({
      reply: (request) => companionRequestsRef.current?.reply(request),
      answer: (request) => companionRequestsRef.current?.answer(request),
      drop: (request) => companionRequestsRef.current?.drop(request),
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void listenCompanionOpenSession((sessionId) => {
      const saved = durableState?.sessions.find((item) => item.sessionId === sessionId);
      if (saved) void openSavedSession(saved);
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, [durableState]);

  // The filing, for the rows and headings below. A drag's landing is one
  // key: `row:<id>` (before that row of a section), `section:<id>`,
  // `before:<id>` (a section dragged before another), `project:<folder>`.
  const searchingSessions = Boolean(sessionQuery.trim());
  const filingLive = sectionsOn && !searchingSessions && connection === "connected";
  const listingOf = (saved: DurableSession) => listingPath(saved, durableState?.projects ?? []);
  const projectNameAt = (path: string) => { if (path === NO_PROJECT) return uiText.sidebar.noProject; const project = projectAt(path); return project ? projectDisplayName(project) : workspaceName(path); };
  /** Where a row is listed or runs, when its heading does not say. */
  const placeOf = (saved: DurableSession, sectionId?: string) => {
    if (!sectionsOn) return undefined;
    const listed = listingOf(saved);
    const runsElsewhere = listed !== saved.workspacePath;
    // Its own folder is Synchord's: said whole, not by a name it never chose.
    const runs = saved.projectless ? uiText.sidebar.ownFolder(saved.workspacePath) : uiText.sidebar.runsIn(workspaceName(saved.workspacePath));
    if (sectionId !== undefined) return runsElsewhere ? `${projectNameAt(listed)} · ${runs}` : projectNameAt(listed);
    return runsElsewhere && sessionGrouping === "workspace" ? runs : undefined;
  };
  /** The rows as drawn, for Shift's run and a drag of the chosen. */
  const drawnOrder = [...filedSessions.sections.flatMap((group) => group.sessions), ...groupedSavedSessions.flatMap((group) => group.sessions)].map((saved) => saved.sessionId);
  const chosenIds = () => [...drawnOrder.filter((id) => organize.chosen.has(id)), ...[...organize.chosen].filter((id) => !drawnOrder.includes(id))];
  const openRow = (saved: DurableSession, event: ReactMouseEvent) => {
    if (sectionsOn && (event.ctrlKey || event.metaKey || event.shiftKey)) {
      event.preventDefault();
      organize.choose(saved.sessionId, event.shiftKey, drawnOrder);
      return;
    }
    if (organize.chosen.size > 0) organize.clearChoice();
    void openSavedSession(saved);
  };
  const leaves = (event: ReactDragEvent) => !event.currentTarget.contains(event.relatedTarget as Node | null);
  const rowDrag = (saved: DurableSession, sectionId?: string) => !filingLive ? undefined : {
    onDragStart: (event: ReactDragEvent) => dragSessions(event, saved.sessionId, organize.chosen, drawnOrder),
    onDragEnd: () => setDropAt(undefined),
    ...(sectionId === undefined ? {} : {
      before: dropAt === `row:${saved.sessionId}`,
      onDragOver: (event: ReactDragEvent) => {
        if (!carries(event, DRAG_SESSIONS)) return;
        event.preventDefault(); event.stopPropagation();
        setDropAt(`row:${saved.sessionId}`);
      },
      onDrop: (event: ReactDragEvent) => {
        const ids = draggedSessions(event);
        if (!ids) return;
        event.preventDefault(); event.stopPropagation();
        setDropAt(undefined);
        void organize.intoSection(sectionId, ids, saved.sessionId);
      },
    }),
  };
  const sectionDrag = (section: SidebarSection): GroupDrag | undefined => !filingLive ? undefined : {
    over: dropAt === `section:${section.id}`,
    before: dropAt === `before:${section.id}`,
    onDragStart: (event) => { event.dataTransfer.effectAllowed = "move"; event.dataTransfer.setData(DRAG_SECTION, section.id); },
    onDragEnd: () => setDropAt(undefined),
    onDragOver: (event) => {
      if (carries(event, DRAG_SESSIONS)) { event.preventDefault(); setDropAt(`section:${section.id}`); } else if (carries(event, DRAG_SECTION)) { event.preventDefault(); setDropAt(`before:${section.id}`); }
    },
    onDragLeave: (event) => { if (leaves(event)) setDropAt(undefined); },
    onDrop: (event) => {
      event.preventDefault();
      setDropAt(undefined);
      const moving = event.dataTransfer.getData(DRAG_SECTION);
      if (moving) { void organize.placeSection(moving, section.id); return; }
      const ids = draggedSessions(event);
      if (ids) void organize.intoSection(section.id, ids);
    },
    onKeyDown: (event) => {
      if (!event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
      event.preventDefault();
      organize.shiftSection(section.id, event.key === "ArrowUp" ? -1 : 1);
    },
  };
  /** Dropped on a project's heading, conversations are listed there, out of any section. */
  const projectDrag = (path: string): GroupDrag | undefined => {
    const project = projectAt(path);
    return !filingLive || !project ? undefined : {
      over: dropAt === `project:${path}`,
      onDragOver: (event) => { if (!carries(event, DRAG_SESSIONS)) return; event.preventDefault(); setDropAt(`project:${path}`); },
      onDragLeave: (event) => { if (leaves(event)) setDropAt(undefined); },
      onDrop: (event) => {
        const ids = draggedSessions(event);
        setDropAt(undefined);
        if (!ids) return;
        event.preventDefault();
        void organize.file(ids, { projectId: project.workspaceRoot, clearSection: true });
      },
    };
  };
  const fileChosen = (change: Parameters<typeof organize.file>[1]) => {
    const ids = chosenIds();
    void organize.file(ids, change).then((filed) => { if (filed) organize.keepChosen(ids.filter((id) => !filed.includes(id))); });
  };

  /**
   * A group's rows: a lead's heads folded under it, each row with its menu,
   * and, with sections, chosen with Ctrl or Shift and dragged to file;
   * a section's rows also take drops before them.
   */
  const groupRows = (group: SessionGroup, sectionId?: string) => {
    // A lead's heads sit under it, folded, rather than beside
    // it: a lead that delegates in every turn would otherwise
    // fill the project with its heads. A search lists them all.
    const nested = new Map<string, DurableSession[]>();
    if (!sessionQuery.trim()) {
      const here = new Set(group.sessions.map((entry) => entry.sessionId));
      for (const entry of group.sessions) {
        const lead = entry.teamLead?.leadSessionId;
        if (lead && here.has(lead)) nested.set(lead, [...(nested.get(lead) ?? []), entry]);
      }
    }
    const nestedIds = new Set([...nested.values()].flat().map((entry) => entry.sessionId));
    const row = (saved: DurableSession) => {
    const active = session?.snapshot.sessionId === saved.sessionId;
    const live = liveSessionIds.has(saved.sessionId);
    const activity = interactionActivity[saved.sessionId];
    const awaitingInput = userInputs.queue.some((pending) => pending.request.sessionId === saved.sessionId);
    const attentionLabel = awaitingInput ? uiText.userInput.title : uiText.sessionState.approval;
    const unnamed = saved.projectless ? uiText.sidebar.untitled : workspaceName(saved.workspacePath);
    const label = saved.title || (active ? latestPrompt || unnamed : unnamed);
    const sessionSummary = `${displayAgents.find((agent) => agent.id === saved.agent)?.name ?? saved.agent}${namesItsTransport(saved.agent) ? ` · ${sessionTransportTag(saved.transport)}` : ""}${active ? ` · active${activity === "waiting_approval" ? ` · ${attentionLabel}` : activity === "running" ? " · running" : ""} · seq ${events.at(-1)?.seq ?? 0}` : live ? ` · live${activity === "waiting_approval" ? ` · ${attentionLabel}` : activity === "running" ? " · running" : activity === "exited" ? " · exited" : ""}` : saved.archived ? " · archived" : ""}`;
    const rowState: SessionRowState = activity === "waiting_approval" ? "approval"
      : activity === "running" ? "running"
      : activity === "exited" ? "exited"
      : live ? "live" : saved.archived ? "archived" : "idle";
    const queuedCount = promptQueues[saved.sessionId]?.length ?? 0;
    return <SessionRow
        active={active && !showNewConversation}
        avatar={<AgentAvatar agent={saved.agent} bitmapSrc={avatarFor(agentAvatars, saved.agent)?.dataUrl} presentation={presentationFor(agentPresentation, saved.agent)} size={16} />}
        detail={sessionSummary}
        disabled={connection !== "connected" || Boolean(openingSessionId)}
        favorite={Boolean(saved.favorite)}
        identity={`${displayAgents.find((agent) => agent.id === saved.agent)?.name ?? saved.agent}${saved.nativeOrigin ? ` · ${uiText.nativeHistory.cliSource}` : ""}${teamLeadLabel(saved)}`}
        key={saved.sessionId}
        menuLabel={`Session actions for ${label}`}
        queuedLabel={queuedCount ? uiText.workbench.queuedCount(queuedCount) : undefined}
        queuedPrompts={queuedCount}
        menuOpen={sessionMenuId === saved.sessionId}
        onMenu={(event) => { const box = event.currentTarget.getBoundingClientRect(); const right = Math.max(8, window.innerWidth - box.right); const room = window.innerHeight - box.bottom; setSessionMenuAt(room < 260 ? { right, bottom: Math.max(8, window.innerHeight - box.top + 4) } : { right, top: box.bottom + 4 }); setSessionMenuId((current) => current === saved.sessionId ? undefined : saved.sessionId); }}
        onOpen={(event) => openRow(saved, event)}
        opening={openingSessionId === saved.sessionId}
        drag={rowDrag(saved, sectionId)}
        place={placeOf(saved, sectionId)}
        selected={sectionsOn ? organize.chosen.has(saved.sessionId) : undefined}
        selectedLabel={uiText.sidebar.chosen}
        openingLabel={uiText.workbench.openingConversation}
        state={rowState}
        stateLabel={awaitingInput ? uiText.userInput.title : uiText.sessionState[rowState]}
        title={label}
        transcriptHit={transcriptHits[saved.sessionId]?.[0]?.snippet}
        transcriptHits={transcriptHits[saved.sessionId]?.length}
      />;

    };
    return group.sessions.filter((saved) => !nestedIds.has(saved.sessionId)).map((saved) => {
      const heads = nested.get(saved.sessionId) ?? [];
      if (heads.length === 0) return row(saved);
      const open = expandedLeads.has(saved.sessionId) || heads.some((head) => head.sessionId === session?.snapshot.sessionId);
      return <Fragment key={saved.sessionId}>
        {row(saved)}
        <button aria-expanded={open} className="session-heads-toggle" onClick={() => setExpandedLeads((current) => { const next = new Set(current); if (next.has(saved.sessionId)) next.delete(saved.sessionId); else next.add(saved.sessionId); return next; })} type="button">
          <Icon name="team" size={12} /><span>{uiText.team.heads(heads.length)}</span><Icon name="chevron" size={11} />
        </button>
        {open && <div className="session-heads">{heads.map(row)}</div>}
      </Fragment>;
    });
  };

  return (
    <LocaleProvider locale={locale}>
    <TranscriptViewContext.Provider value={appearance.transcriptView}>
    <LinkOpener.Provider value={openLink}>
    <main
      className={`workbench-shell ${leftRailCollapsed ? "left-rail-collapsed" : ""} ${effectiveRightRailCollapsed ? "right-rail-collapsed" : ""} ${panelBesideTitle ? "panel-beside-title" : ""} ${fullViewActive ? `full-view ${conversationTab ? "full-view-conversation" : "full-view-panel"}` : ""}`}
      style={workbenchStyle}
    >
      <aside className="navigation-panel">
        <div className="rail-top">
          <span className="rail-brand">Synchord</span>
          <button aria-label={uiText.workbench.hideNavigation} className="icon-button" onClick={() => setLeftRailCollapsed(true)} title={uiText.workbench.hideNavigation} type="button"><Icon name="panelLeft" size={17} /></button>
        </div>
        <div className="navigation-primary-actions">
          <button className="navigation-new-session" disabled={creatingSession || Boolean(openingSessionId)} onClick={() => openNewConversation()} type="button"><Icon name="plus" size={17} /><span>{uiText.workbench.newSession}</span><kbd>{shortcuts.new_session.replaceAll("Mod", "Ctrl")}</kbd></button>
        </div>
        <div className="navigation-content">
          <section className="navigation-section sessions-section">
            <div className="section-heading">
              <span className="section-label">{sessionGrouping === "workspace" ? uiText.workspaceHome.projects : uiText.workspaceHome.conversations}</span>
              <span className="session-count">{sessionGrouping === "workspace" ? groupedSavedSessions.filter((group) => group.key !== NO_PROJECT).length : visibleSavedSessions.length}</span>
              <AddProjectButton disabled={connection !== "connected"} onAdd={() => setNewProjectSide(startSide ?? projectSideChoices[0].environment)} />
            </div>
            {durableState && (durableState.sessions.length > 0 || durableState.projects.length > 0) ? (
              <div className="saved-session-list">
                {/* The shape a session list is browsed with: a filter, and a
                    way to reshape the list when there are more sessions than
                    one glance holds. Reported from use -- three Codex sessions
                    in one workspace were three identical rows. */}
                <div className="session-list-controls">
                <input aria-label={uiText.workbench.searchSessions} className="session-search" onChange={(event) => setSessionQuery(event.target.value)} placeholder={uiText.workbench.search} value={sessionQuery} />
                <div className="session-view-picker" ref={sessionViewRef}>
                  <button aria-expanded={sessionViewOpen} aria-label={uiText.workbench.sessionView} className={`icon-button small ${sessionGrouping === "workspace" && sessionOrder === "recency" ? "" : "active"}`} onClick={() => setSessionViewOpen((open) => !open)} title={uiText.workbench.sessionView} type="button"><Icon name="sliders" size={15} /></button>
                  {sessionViewOpen && <div className="session-view-popover" role="group" aria-label={uiText.workbench.sessionView}>
                    <div className="session-view-section"><strong>{uiText.workbench.groupBy}</strong>
                      {SESSION_GROUPINGS.map((value) => <button aria-pressed={sessionGrouping === value} key={value} onClick={() => { setSessionGrouping(value); setSessionViewOpen(false); }} type="button">{uiText.workbench[`group${value.charAt(0).toUpperCase()}${value.slice(1)}` as "groupNone"]}</button>)}
                    </div>
                    <div className="session-view-section"><strong>{uiText.workbench.sortBy}</strong>
                      {SESSION_ORDERS.map((value) => <button aria-pressed={sessionOrder === value} key={value} onClick={() => { setSessionOrder(value); setSessionViewOpen(false); }} type="button">{uiText.workbench[`order${value.charAt(0).toUpperCase()}${value.slice(1)}` as "orderName"]}</button>)}
                    </div>
                    {sectionsOn && <div className="session-view-section"><strong>{uiText.sidebar.sections}</strong>
                      <button disabled={connection !== "connected" || organize.sections.length >= MAX_SECTIONS} onClick={() => { setSessionViewOpen(false); setSectionDialog({}); }} title={organize.sections.length >= MAX_SECTIONS ? uiText.sidebar.full(MAX_SECTIONS) : undefined} type="button">{uiText.sidebar.newSection}</button>
                    </div>}
                  </div>}
                </div>
                </div>
                <div className="session-list-scroll">
                  {filedSessions.sections.filter((group) => !searchingSessions || group.sessions.length > 0).map(({ section, sessions: members }) => <ConversationProjectGroup
                    count={members.length} disabled={connection !== "connected"} drag={sectionDrag(section)}
                    editLabel={uiText.sidebar.rename(section.name)} emptyText={uiText.sidebar.empty} icon="tray" key={`section:${section.id}`} label={section.name}
                    onEdit={connection === "connected" ? () => setSectionDialog({ section }) : undefined}
                    onRemove={connection === "connected" ? () => setRemovingSection(section) : undefined}
                    removeLabel={uiText.sidebar.remove(section.name)} searching={searchingSessions}
                  >
                  {groupRows({ key: section.id, label: section.name, sessions: members }, section.id)}
                  </ConversationProjectGroup>)}
                  {groupedSavedSessions.map((group) => {
                    const byProject = sessionGrouping === "workspace" && group.key !== NO_PROJECT;
                    return <ConversationProjectGroup
                    count={group.sessions.length} disabled={creatingSession || Boolean(openingSessionId)}
                    drag={byProject ? projectDrag(group.key) : undefined}
                    icon={group.key === NO_PROJECT ? "message" : undefined}
                    key={group.key} label={group.label || uiText.workspaceHome.conversations}
                    extraFolders={byProject ? projectFolders(group.key) : undefined}
                    onCreate={group.key === NO_PROJECT ? () => { setStartProjectless(true); openNewConversation({ nudge: false }); }
                      : byProject ? () => { chooseStartFolder(group.key); openNewConversation({ nudge: false }); } : undefined}
                    onEdit={byProject && connection === "connected" && projectAt(group.key) ? () => setProjectEditing(group.key) : undefined}
                    onRemove={byProject && connection === "connected" ? () => removeProject(group.key) : undefined}
                    path={byProject ? group.key : undefined} place={byProject ? projectPlaces.get(group.key) : undefined} searching={Boolean(sessionQuery.trim())}
                  >
                  {groupRows(group)}
                  </ConversationProjectGroup>;
                  })}
                  {visibleSavedSessions.length === 0 && sessionQuery.trim() && <div className="tree-note">{uiText.workbench.noSessionMatches}</div>}
                </div>
                {organize.filingReport && <FilingNotice onDismiss={organize.dismissReport} report={organize.filingReport} />}
                {sectionsOn && organize.chosen.size > 0 && <ChosenBar count={organize.chosen.size}
                  onArchive={() => fileChosen({ archived: true })} onClear={organize.clearChoice}
                  onLeaveSection={chosenIds().some((id) => durableState?.sessions.find((saved) => saved.sessionId === id)?.sectionId !== undefined) ? () => fileChosen({ clearSection: true }) : undefined}
                  onNewSection={() => setSectionDialog({ file: chosenIds() })} onProject={(projectId) => fileChosen({ projectId })} onSection={(sectionId) => fileChosen({ sectionId })}
                  projectName={projectDisplayName} projects={durableState?.projects ?? []} sections={organize.sections} />}
                {/* Portalled to the body, not merely hoisted out of the scroller.
                    Hoisting is what TurnNavigator does and it is enough for a short
                    tooltip in a tall container, but this menu opens next to the last
                    row of a full rail, where it needs to escape every bound and flip
                    upward. The rail also carries backdrop-filter in the redesign
                    shell, which would make it the containing block for a fixed child,
                    so leaving the panel in the tree cannot work either. */}
                {sessionMenuId && (() => {
                  const saved = visibleSavedSessions.find((entry) => entry.sessionId === sessionMenuId);
                  if (!saved) return undefined;
                  const active = session?.snapshot.sessionId === saved.sessionId;
                  const live = liveSessionIds.has(saved.sessionId);
                  return createPortal(
                            <div className="session-menu-panel floating" style={sessionMenuAt}>
                              {sessionMenuPanel === "view" ? <TranscriptViewChoices current={transcriptViews.viewOf(saved.sessionId)} onBack={() => setSessionMenuPanel(undefined)}
                                onChoose={(view) => { setSessionMenuId(undefined); transcriptViews.choose(saved.sessionId, view); }} />
                              : sessionMenuPanel === "place" && active && movablePlace?.kind === "primary" ? <MoveChoices onBack={() => setSessionMenuPanel(undefined)}
                                onMove={(destination) => { setSessionMenuId(undefined); setMoveDestination(destination); }} place={movablePlace} />
                              : sessionMenuPanel === "section" || sessionMenuPanel === "project" ? <FilingChoices currentProject={projectAt(listingOf(saved))?.workspaceRoot} currentSection={saved.sectionId} kind={sessionMenuPanel}
                                onBack={() => setSessionMenuPanel(undefined)}
                                onLeaveSection={saved.sectionId === undefined ? undefined : () => { setSessionMenuId(undefined); void organize.file([saved.sessionId], { clearSection: true }); }}
                                onNewSection={() => { setSessionMenuId(undefined); setSectionDialog({ file: [saved.sessionId] }); }}
                                onProject={(projectId) => { setSessionMenuId(undefined); void organize.file([saved.sessionId], { projectId }); }}
                                onSection={(sectionId) => { setSessionMenuId(undefined); void organize.file([saved.sessionId], { sectionId }); }}
                                projectName={projectDisplayName} projects={durableState?.projects ?? []} sections={organize.sections} /> : <>
                              <button type="button" onClick={() => { setSessionMenuId(undefined); void updateSavedSession({ sessionId: saved.sessionId, favorite: !saved.favorite }); }}>{saved.favorite ? uiText.workbench.unfavorite : uiText.workbench.favorite}</button>
                              <button type="button" onClick={() => { setSessionMenuId(undefined); setSessionDialog({ mode: "rename", session: saved, title: saved.title || (saved.projectless ? uiText.sidebar.untitled : workspaceName(saved.workspacePath)) }); }}>{uiText.workbench.rename}</button>
                              <button type="button" onClick={() => { setSessionMenuId(undefined); void updateSavedSession({ sessionId: saved.sessionId, archived: !saved.archived }); }}>{saved.archived ? uiText.workbench.unarchive : uiText.workbench.archive}</button>
                              {sectionsOn && connection === "connected" && (() => {
                                const members = saved.sectionId === undefined ? [] : sectionMembers(durableState?.sessions ?? [], saved.sectionId);
                                const at = members.indexOf(saved.sessionId);
                                return <>
                                  <button className="menu-more" type="button" onClick={() => setSessionMenuPanel("section")}>{uiText.sidebar.moveToSection}<Icon name="chevron" size={12} /></button>
                                  <button className="menu-more" type="button" onClick={() => setSessionMenuPanel("project")}>{uiText.sidebar.moveToProject}<Icon name="chevron" size={12} /></button>
                                  {at > 0 && <button type="button" onClick={() => { setSessionMenuId(undefined); organize.shiftInSection(saved.sessionId, -1); }}>{uiText.sidebar.moveUp}</button>}
                                  {at >= 0 && at < members.length - 1 && <button type="button" onClick={() => { setSessionMenuId(undefined); organize.shiftInSection(saved.sessionId, 1); }}>{uiText.sidebar.moveDown}</button>}
                                </>;
                              })()}
                              {active && movablePlace && (movablePlace.kind === "primary"
                                ? <button className="menu-more" type="button" onClick={() => setSessionMenuPanel("place")}>{relocationText.moveToWorktree}<Icon name="chevron" size={12} /></button>
                                : <button type="button" onClick={() => { setSessionMenuId(undefined); setMoveDestination({ kind: "primary" }); }}>{relocationText.moveBack}</button>)}
                              <button className="menu-more" type="button" onClick={() => setSessionMenuPanel("view")}>{uiText.transcriptView.menu}<Icon name="chevron" size={12} /></button>
                              <button type="button" onClick={() => { setSessionMenuId(undefined); void exportSavedSession(saved, "file"); }}>{uiText.workbench.exportFile}</button>
                              <button type="button" onClick={() => { setSessionMenuId(undefined); void exportSavedSession(saved, "clipboard"); }}>{uiText.workbench.copyExport}</button>
                              {live && READS_SESSION_MEMORY.has(saved.agent) && <button type="button" onClick={() => { setSessionMenuId(undefined); setMemoryFor({ sessionId: saved.sessionId, agentName: agentDisplayName(saved.agent) }); }}>{uiText.sessionMemory.menu}</button>}
                              <button type="button" onClick={() => { setSessionMenuId(undefined); setScheduleFor({ sessionId: saved.sessionId, title: saved.title || workspaceName(saved.workspacePath), agent: saved.agent, workspacePath: saved.workspacePath }); }}>{uiText.scheduled.menuItem}</button>
                              {session && !active && <button type="button" onClick={() => { setSessionMenuId(undefined); void compareWithActive(saved); }}>{uiText.workbench.compareActive}</button>}
                              {session && !active && <button type="button" onClick={() => { setSessionMenuId(undefined); setReviewRequest({ reviewerId: saved.sessionId }); }}>{reviewText.askToReview}</button>}
                              {live && <button type="button" onClick={() => { setSessionMenuId(undefined); void closeLiveSession(saved.sessionId); }}>{uiText.workbench.closeLive}</button>}
                              <button className="danger" type="button" onClick={() => { setSessionMenuId(undefined); setSessionDialog({ mode: "delete", session: saved, title: saved.title || (saved.projectless ? uiText.sidebar.untitled : workspaceName(saved.workspacePath)) }); }}>{uiText.workbench.deletePermanently}</button>
                              </>}
                            </div>
                  , document.body);
                })()}
                <div className="sidebar-empty">
                  <button className="text-button" onClick={() => setShowArchived((current) => !current)} type="button">{showArchived ? uiText.workbench.hideArchived : uiText.workbench.showArchived}</button>
                  
                </div>
              </div>
            ) : (
              <div className="sidebar-empty sidebar-start">
                <span>{uiText.workbench.noSavedSessions}</span>
                {otherSideNote && <p className="sidebar-environment-note">{otherSideNote}</p>}
                <div className="sidebar-start-actions">
                  <button className="text-button" disabled={connection !== "connected"} onClick={() => setNewProjectSide(startSide ?? projectSideChoices[0].environment)} type="button">{uiText.workspaceHome.newProject.title}</button>
                  <button className="text-button" disabled={connection !== "connected" || Boolean(openingSessionId)} onClick={() => openNewConversation()} type="button">{uiText.workbench.createOne}</button>
                </div>
              </div>
            )}
          </section>

        </div>

        {/* The corner says nothing while every service answers. */}
        {!askEnvironment && <ServiceNotice
          busy={Boolean(openingSessionId) || switchingEnvironment}
          connection={connection}
          label={connectionLabel}
          onConnect={() => void connect()}
          onConnectSide={environmentControls?.both?.onConnect}
          onOpenSettings={() => { setSettingsSection("connection"); setAgentSettingsOpen(true); }}
          sides={noticeSides}
        />}
        <div className="navigation-footer">
          <WorkbenchMenu connected={connection === "connected"}
            attention={!askEnvironment && serviceNeedsAttention(connection, noticeSides)}
            name={userName}
            onEditProfile={() => { setSettingsSection("general"); setAgentSettingsOpen(true); }}
            profile={userProfile}
            onAgentUpdates={() => openAgentPage("updates")}
            onUsage={() => openAgentPage("usage")}
            onUsageStats={() => setUsageStatsOpen(true)}
            onScheduled={() => setScheduledOpen(true)}
            onToolsExtensions={() => setToolsExtensionsOpen(true)}
            onSettings={() => { setSettingsSection(SETTINGS_SECTIONS[0]); setAgentSettingsOpen(true); }}
            onHistory={() => setHistoryOpen({ kind: "saved", show: "all" })}
            dark={resolvedTheme === "dark"} onToggleTheme={() => setTheme(resolvedTheme === "dark" ? "light" : "dark")}
            settingsShortcut={shortcuts.settings.replaceAll("Mod", "Ctrl").replaceAll("Comma", ",")} />

        </div>
      </aside>

      {!leftRailCollapsed && (
        <RailSeparator
          onKeyboardResize={resizeRailFromKeyboard}
          onPointerResize={beginRailResize}
          rail="left"
          width={leftRailWidth}
        />
      )}

      <section className="workspace-panel">
        <header className="workbench-header">
          <div className="header-leading">
            {/* With the sidebar away, its two controls stand here as bare
                icons: the one that brings it back and "New conversation",
                where Claude's and ChatGPT's desktops keep theirs. The second
                was a filled button at the header's far end, against the
                window's own three, and showed on the new-conversation page
                itself. */}
            {leftRailCollapsed && <div className="header-rail-buttons">
              <button aria-label={uiText.workbench.showNavigation} className="icon-button" onClick={() => setLeftRailCollapsed(false)} title={uiText.workbench.showNavigation} type="button"><Icon name="panelLeft" size={17} /></button>
              {!showNewConversation && <button aria-label={uiText.workbench.newSession} className="icon-button" disabled={connection !== "connected" || Boolean(openingSessionId)} onClick={() => openNewConversation()} title={`${uiText.workbench.newSession} (${shortcuts.new_session.replaceAll("Mod", "Ctrl")})`} type="button"><Icon name="compose" size={17} /></button>}
            </div>}
            <div className="workbench-heading">
              {/* No project yet on a first start: nothing is named before the page's own title. */}
              {(() => {
                // A conversation that chose no project is under none, or the
                // project it was filed in; its folder is Synchord's.
                const saved = session && !showNewConversation ? durableState?.sessions.find((item) => item.sessionId === session.snapshot.sessionId) : undefined;
                const listed = saved?.projectless ? listingPath(saved, durableState?.projects ?? []) : undefined;
                // A run's member, judge or gatherer runs in a folder of the run's, which no
                // project names: the header says the project it is listed under, not "m3".
                const listedProject = saved && !saved.projectless && !projectAt(activeWorkspacePath) ? listingPath(saved, durableState?.projects ?? []) : undefined;
                const place = showNewConversation
                  ? startProjectless ? { name: uiText.sidebar.noProject, title: uiText.workspacePicker.withoutProjectHelp } : workspacePath.trim() ? { name: projectName(workspacePath), title: workspacePath } : undefined
                  : listed !== undefined ? { name: listed === NO_PROJECT ? uiText.sidebar.noProject : projectName(listed), title: uiText.sidebar.ownFolder(activeWorkspacePath) }
                  : listedProject && listedProject !== activeWorkspacePath && projectAt(listedProject) ? { name: projectName(listedProject), title: activeWorkspacePath }
                  : activeWorkspacePath.trim() ? { name: projectName(activeWorkspacePath), title: activeWorkspacePath } : undefined;
                // The folder as Codex's desktop shows it: an icon, its name when
                // the pointer rests on it.
                const named = place && (place.title && place.title !== place.name ? `${place.name}\n${place.title}` : place.name);
                return place && <span aria-label={place.name} className="header-project" role="img" title={named}>
                  <Icon name="folder" size={15} />
                </span>;
              })()}
              <strong title={session && !showNewConversation ? durableState?.sessions.find((item) => item.sessionId === session.snapshot.sessionId)?.title : undefined}>{discussionRun ? collabText.discussion : showNewConversation ? uiText.workbench.newSession : view === "compare" ? uiText.workbench.comparison : durableState?.sessions.find((item) => item.sessionId === session?.snapshot.sessionId)?.title || uiText.workbench.conversation}</strong>
              {session && !showNewConversation && view === "conversation" && (() => {
                const agent = chosenAgent(session.snapshot.configOptions);
                return agent && <span className="header-agent" title={agent.description}>{uiText.workbench.namedAgent(agent.name)}</span>;
              })()}
              {/* What it was started with and keeps, the words or the tools on hover. */}
              {session && !showNewConversation && view === "conversation" && launchOptions?.appendSystemPrompt && <span aria-label={uiText.workbench.appendPromptCarriedAbout} className="header-agent header-launch" role="img"
                title={`${uiText.workbench.appendPromptCarriedAbout}\n\n${promptPreview(launchOptions.appendSystemPrompt)}`}>{uiText.workbench.appendPromptCarried}</span>}
              {session && !showNewConversation && view === "conversation" && sessionLimitCount > 0 && <span aria-label={uiText.toolLimits.carriedAbout} className="header-agent header-launch" role="img"
                title={`${uiText.toolLimits.carriedAbout}\n${sessionLimitWords.join("\n")}`}>{uiText.toolLimits.chosen(sessionLimitCount)}</span>}
              {memberOf && !showNewConversation && view === "conversation" && <button className="header-member-of" onClick={memberOf.onOpen} title={uiText.team.openLead} type="button"><Icon name="team" size={12} /><span>{uiText.team.headOf(memberOf.title)}</span></button>}
              {session && durableState && !showNewConversation && view === "conversation" && <ReviewLinks agentName={agentDisplayName} onOpen={openTeamConversation} onShowReviews={() => openDock("review")} reviews={reviews.reviews} sessionId={session.snapshot.sessionId} sessions={durableState.sessions} />}
            </div>
          </div>
          <div className="header-actions">
            {!panelBesideTitle && panelToggle}
          </div>
        </header>

        <div className="workbench-stage">
          <div className={`center-workspace ${terminalTabs.length > 0 && !terminalCollapsed ? "terminal-open" : "terminal-collapsed"}`}>
          {discussionRun ? <DiscussionView agentName={agentDisplayName} connected={connection === "connected"} key={discussionRun.runId} onClose={() => setView("conversation")}
            onOpenConversation={(sessionId) => { setView("conversation"); openTeamConversation(sessionId); }} operations={runs} renderAvatar={renderTeamAvatar}
            renderReply={(words) => <RichMessage onOpenReference={onOpenReference} workspacePath={discussionRun.workspacePath}>{words}</RichMessage>} run={discussionRun} />
          : askEnvironment ? <EnvironmentChoice busy={switchingEnvironment} onChoose={(next) => void switchAgentEnvironment(next, true)} wslName={wslName} />
          : showNewConversation && !openingSessionId ? <NewConversation
            userName={userName}
            agentPicker={<AgentPicker
                agents={selectableAgents}
                avatars={Object.fromEntries(agentAvatars.map((item) => [item.agent, item.dataUrl]))}
                disabled={connection !== "connected" || creatingSession}
                onSelect={(agent) => {
                  chooseLaunchAgent(agent.id);
                  setSessionStartError(undefined);
                }}
                selected={selectedAgent}
                // Each Agent's own start choices beside its row (startSettingsOf).
                settingsOf={startSettingsOf}
                onOpenChange={setAgentMenuOpen}
                footer={selectedAgentDescriptor?.transports && selectedAgentDescriptor.transports.length > 1 && <details className="new-session-connection" open={!selectedTransportAvailable} key={selectedAgentDescriptor.id}><summary><span>{uiText.daily.connectionDetails}</span><strong>{selectedAgentDescriptor.transports.find((item) => item.id === selectedTransport)?.name}</strong></summary><fieldset className="transport-selector">
              <legend>{uiText.workbench.conversationTransport}</legend>
              {selectedAgentDescriptor.transports.map((transport) => <label className={`transport-choice ${selectedTransport === transport.id ? "selected" : ""} ${transport.available ? "" : "unavailable"}`} key={transport.id}>
                <input checked={selectedTransport === transport.id} disabled={creatingSession || !transport.available} name="conversation-transport" onChange={() => {
                  setSelectedTransport(transport.id);
                  setSelectedModel("");
                  setSelectedReasoningEffort("");
                  setSessionStartError(undefined);
                }} type="radio" />
                {/* `transport.name` stays as agentd sends it -- "Official ACP",
                    "Codex app-server" are identifiers, and an earlier decision keeps those
                    exact. The description is prose addressed to a reader, so it
                    is localised, falling back to the backend's English for any
                    transport the resource layer has not covered. */}
                <span><strong>{transport.name}{transport.preferred ? ` · ${uiText.workbench.transportPreferred}` : ""}</strong><small>{(uiText.workbench.transportCopy[`${selectedAgentDescriptor.id}:${transport.id}`] ?? transport.description) + (transport.available ? "" : ` ${uiText.workbench.transportUnavailable}`)}</small></span>
              </label>)}
              <p>{uiText.workbench.transportOwnership}</p>
            </fieldset></details>}
                presentations={agentPresentation}
              />}
            startTags={<StartSettingTags disabled={creatingSession} settings={startSettingsOf(selectedAgent) ?? []} />}
            workspacePicker={<>
              {/* A question under the greeting; the folder is chosen above the composer. */}
              <div className="new-conversation-sentence">{uiText.workspaceHome.startAsk}</div>
            </>}
            placePicker={startChips()}
            busyLabel={startStep === "worktree" ? uiText.startPlace.creating : undefined}
            configuration={<ComposerConfigPicker key={`${selectedAgent}:${selectedTransport}`} disabled={creatingSession} options={launchConfigOptions} onChange={(id, value) => {
              if (id === "model") { setSelectedModel(String(value)); setSelectedReasoningEffort(""); setOrchestratorChoices({}); }
              else if (id.startsWith("orchestrator_")) setOrchestratorChoices((current) =>
                chooseOrchestrator(current, id, String(value), (model) => launchReasoningEfforts(selectedAgentDescriptor, model, selectedTransport)));
              else if (id === "ultracode") { setSelectedUltracode(value === "on"); if (selectedReasoningEffort === ULTRACODE) setSelectedReasoningEffort("xhigh"); }
              else if (id === "fast_mode") setSelectedFast(value === "on");
              else if (id === STYLE_OPTION) startChoices.choose(id, String(value));
              else setSelectedReasoningEffort(String(value));
            }} onNewSession={() => undefined} refreshing={refreshingModels} onRefresh={() => void refreshLaunchModels()}
              // A model with no tiers of its own says so, but not Antigravity's Orchestrator, whose plan and
              // execution models carry theirs in rows of their own.
              notice={selectedLaunchCapabilities.includes("reasoning_effort") && !selectedReasoningEfforts.length && selectedModel
                && !launchConfigOptions.some((option) => option.id.startsWith("orchestrator_")) ? uiText.workbench.effortUnsupported(selectedModel) : undefined} />}
            modePicker={<>
              {/* Under the box every Agent has the same three: this, 协作 and the model menu. */}
              {launchModesShown && <ComposerModePicker disabled={creatingSession} onChange={(_id, value) => setSelectedPermissionMode(String(value))} onNewSession={() => undefined} options={[{ id: "permission_mode", name: uiText.workbench.permissionMode, currentValue: selectedPermissionMode || selectedLaunchPermissionModes[0].value, choices: selectedLaunchPermissionModes, changeBehavior: "live" }]} />}
            </>}
            teamPicker={<CollaborateMenu agents={teamAgentChoices} capabilities={runs.capabilities} connected={connection === "connected"} key="collaborate:start" projectless={startProjectless}
              conversation={{ sessionId: null, agent: selectedAgent, workspacePath, model: selectedModel || undefined, reasoningEffort: selectedReasoningEffort || undefined, permissionMode: selectedPermissionMode || undefined }}
              leadAgent={newConversationLeads ? selectedAgent : undefined}
              newTeam={{ settings: newConversationTeam, onChange: setNewConversationTeam, note: selectedAgent === "codex" && !newConversationTeam.enabled ? uiText.team.codexAtCreation : undefined, disabled: creatingSession }}
              onConfigureTeam={async () => false} onReviewThis={() => undefined} reviewThisAvailable={false}
              onStartCompetition={(params) => startRun(() => runs.createCompetition(params), () => setNewConversationPrompt(""))}
              onStartDiscussion={(params) => startDiscussion(params, () => setNewConversationPrompt(""))}
              onStartReviewLoop={(params) => startRun(() => runs.createReviewLoop(params), () => setNewConversationPrompt(""))}
              prompt={newConversationPrompt} promptBlocked={false} renderAvatar={renderTeamAvatar} />}
            connected={connection === "connected"} connecting={connection === "connecting"} busy={creatingSession}
            canCreate={Boolean((startProjectless || workspacePath.trim()) && selectedAgentDescriptor?.available && selectedTransportAvailable && !newConversationTeamProblem)}
            blocker={startBlocker} nudge={startNudge}
            onConnect={() => void connect()} onCreate={(draft) => void createSession(draft)}
            prompt={newConversationPrompt} onPromptChange={setNewConversationPrompt}
            notice={<>
              {pluginDirPicker.dialog}
              {guideStep && <SetupGuide busy={setupBusy || wslHostLoading || switchingEnvironment} failure={setupFailure} key={guideStep.kind} onChoose={(name) => { setDistro(name); setConnectAfterSetup(true); }}
                onInstall={(kind) => void startSetupInstall(kind)} onRecheck={() => void recheckSetup()} started={setupStarted} step={guideStep}
                onUseWindows={environmentSetting?.available && environmentSetting.windowsService ? () => void switchAgentEnvironment("windows", setupFirstTime) : undefined} />}
              {selectedAgent === "claude" && durableState && <ClaudeNameChoice connected={connection === "connected"} onDismissSaved={() => setClaudeNameSaved(false)} onSaved={() => setClaudeNameSaved(true)} onUpdateSettings={updateAgentSettings} saved={claudeNameSaved} settings={durableState.settings} />}
              {nextWorkspaceLivePeers.length > 0 && <p className="new-conversation-notice">{uiText.daily.sharedWorkspace}</p>}
              {session && <button className="text-button return-to-conversation" onClick={() => setNewConversationOpen(false)} type="button">{uiText.workspaceHome.returnToConversation}</button>}
            </>}
            error={sessionStartError && <AgentErrorNotice error={sessionStartError.actionable} message={sessionStartError.message} onCheckHealth={showAgentHealth} />}
          /> : view === "conversation" ? <section className={`conversation-panel${findOpen ? " finding" : ""}`}>
            {findOpen && session && <ConversationFind drawn={renderedTurns} focusRequest={findRequest} key={session.snapshot.sessionId} root={conversationScrollRef} sessionId={session.snapshot.sessionId}
              onClose={() => { setFindOpen(false); requestAnimationFrame(() => document.querySelector<HTMLTextAreaElement>(".conversation-panel .composer textarea")?.focus()); }} />}
            <div className="conversation-scroll" onScroll={(event) => {
              const container = event.currentTarget;
              const following = followsAfterScroll(conversationScrollTopRef.current, container);
              conversationScrollTopRef.current = container.scrollTop;
              followConversationRef.current = following;
              setShowConversationJump(!following);
              updateActiveVisibleTurn(container);
            }} ref={conversationScrollRef}>
              {openingSessionId && <ConversationLoadingState />}
              {recoveryNotice && (
                // Dismissible, unlike the composer's alerts, because this
                // describes something that already happened rather than a
                // condition that is still true. Reported as not worth keeping
                // on screen for the life of the session.
                <p className="composer-note composer-alert composer-alert-info recovery-banner" role="status">
                  <span>{recoveryNotice}</span>
                  <button className="button secondary compact composer-alert-ack" onClick={() => setRecoveryNotice(undefined)} type="button">{uiText.recovery.dismiss}</button>
                </p>
              )}
              {session && !openingSessionId && renderedTurns.length === 0 && (
                // The start page's quiet centre:
                // its faint mark, its type and its question, not its greeting,
                // since the conversation has begun; and, the chips that chose
                // them being gone, which Agent and project this one is.
                <div className="conversation-empty">
                  <img alt="" aria-hidden="true" className="conversation-empty-mark" draggable={false} src={synchordMark} />
                  <h2>{uiText.workspaceHome.startAsk}</h2>
                  <p>{[sessionDisplayName, activeListing && activeListing !== NO_PROJECT ? projectName(activeListing) : undefined].filter(Boolean).join(" · ")}</p>
                </div>
              )}
              <FeedbackContext.Provider value={feedbackDrafts}>
              {/* This conversation's own view, or the default. */}
              <TranscriptViewContext.Provider value={transcriptViews.viewOf(session?.snapshot.sessionId)}>
              <ArtifactReviewContext.Provider value={artifactReview}>
              <ConversationTranscript
                historical={Boolean(durableState?.sessions.find((saved) => saved.sessionId === session?.snapshot.sessionId)?.nativeOrigin)}
                sessionId={session?.snapshot.sessionId}
                activeTurnId={turn?.turnId}
                agent={session?.agent.id ?? selectedAgent}
                agentAccent={accentColors[presentationFor(agentPresentation, session?.agent.id ?? selectedAgent)?.accent ?? "default"]}
                agentName={sessionDisplayName}
                avatar={<AgentAvatar agent={session?.agent.id ?? selectedAgent} bitmapSrc={avatarFor(agentAvatars, session?.agent.id ?? selectedAgent)?.dataUrl} className="message-avatar agent-avatar" label={sessionDisplayName ?? selectedAgentDescriptor?.name} presentation={presentationFor(agentPresentation, session?.agent.id ?? selectedAgent)} size={20} />}
                allowanceResets={session ? sessionHealth.find((health) => health.id === session.agent.id)?.allowanceResets?.available : undefined}
                copiedMessage={copiedMessage}
                onCheckHealth={showAgentHealth}
                onCopy={(key, content) => void copyMessage(key, content)}
                onFork={canFork ? (turnId) => void forkConversation(turnId) : undefined}
                onOpenInsights={session?.agent.id === "claude" ? () => void openInsights() : undefined}
                onRewind={canRewind ? (turnId) => void openRewind(turnId) : undefined}
                onReply={replyFromTranscript}
                onOpenReference={onOpenReference}
                turns={transcriptTurns}
                teamBlocks={teamBlocks}
                taskControls={taskControls}
                // What is found may lie in a finished turn's folded work.
                unfolded={findOpen}
                workspacePath={activeWorkspacePath}
              />
              </ArtifactReviewContext.Provider>
              </TranscriptViewContext.Provider>
              </FeedbackContext.Provider>
            </div>

            {session && <SessionGoalStrip key={`goal:${session.snapshot.sessionId}`} sessionId={session.snapshot.sessionId} goal={session.snapshot.goal} running={Boolean(turn)} connected={connection === "connected" && !session.unavailableReason}
              editable={session.agent.id === "codex" || session.agent.id === "muse"} pauses={session.agent.id !== "claude"} prepare={() => ensureLive(session.snapshot.sessionId)} onError={reportError} />}
            <TurnNavigator
              activeTurnId={activeVisibleTurnId}
              onNavigate={navigateToTurn}
              scroller={conversationScrollRef}
              turns={renderedTurns.map((conversationTurn) => ({
                turnId: conversationTurn.turnId,
                prompt: conversationTurn.prompt,
                assistantText: conversationTurn.assistantText,
                status: conversationTurn.terminalStatus,
                running: turn?.turnId === conversationTurn.turnId,
              }))}
            />

            {showConversationJump && <button className="conversation-jump" onClick={scrollConversationToLatest} type="button">{uiText.workbench.latest}</button>}

            {session?.unavailableReason ? <p className="composer-note composer-alert" ref={setBottomOfConversation} role="status" title={serviceMessage(locale, session.unavailableReason)}>{activeSaved?.teamLead ? uiText.team.mergedReadOnly : readOnlyReasonSaid(session.unavailableReason) ? serviceMessage(locale, session.unavailableReason) : uiText.agentErrors.transportRetired.action}</p>
              // The conversation takes no more messages, in the Agent's adapter's own words.
              : session?.snapshot.messagesClosed ? <p className="composer-note composer-alert" ref={setBottomOfConversation} role="status">{agentNotice(locale, session.snapshot.messagesClosed)}</p>
              // A move not finished, or a worktree archived since, before anything is sent.
              : session && unfinishedMove ? <div ref={setBottomOfConversation}><UnfinishedMoveNotice agentName={sessionDisplayName ?? session.agent.name} onError={reportError} onFinished={(operation) => void finishMove(operation)} operation={unfinishedMove} place={conversationPlace} sessions={durableState?.sessions ?? []} /></div>
              : session && conversationPlace?.kind === "archived" ? <div ref={setBottomOfConversation}><ArchivedWorktreeNotice onError={reportError} onRestored={() => setPlaceRefresh((count) => count + 1)} sessions={durableState?.sessions ?? []} worktree={conversationPlace.worktree} /></div>
              : <div className="composer-wrap" ref={setBottomOfConversation}>
            <div className="composer-stack">
              {session && mentionOpen && <FileMentionMenu activeIndex={mentionIndex} listId={FILE_MENTION_ID} loading={fileSuggestions.loading} onActivate={setMentionActive} onChoose={chooseMention} onChooseReference={chooseReference}
                references={offersReferences ? { candidates: contextReferences.candidates, loading: contextReferences.loading, warnBytes: contextReferences.limits?.conversationWarnBytes, maxBytes: contextReferences.limits?.conversationMaxBytes } : undefined}
                suggestions={fileSuggestions.suggestions} />}
              {presetsShown && <PresetSlotsMenu active={presetActive} listId={COMPOSER_MENU_ID} onActivate={setPresetActive} onChoose={choosePreset} onEdit={setEditingPreset} slots={promptSlots} />}
              {session && !presetsShown && menuOpen && menuQuery && <ComposerCommandMenu agentName={session.agent.name} entries={menuItems} query={menuQuery.text} activeKey={menuActive?.key} listId={COMPOSER_MENU_ID} skills={menuSkills} onActivate={setMenuActiveKey} onChoose={(entry) => chooseMenuEntry(entry, "run")} />}
              {session && announcements.length > 0 && <div className="conversation-announcements">{announcements.map((announcement) => {
                const message = announcement.service ? serviceMessage(locale, announcement.message) : announcement.message;
                const dismiss = uiText.workbench.dismissAnnouncement(announcement.title || message);
                return <p className={`conversation-announcement severity-${announcement.severity}`} key={announcement.id} role="status"><span>{announcement.title && <strong>{announcement.title}</strong>}{message && <span>{message}</span>}</span>{announcement.dismissible && <button aria-label={dismiss} className="icon-button small" onClick={() => setDismissedIds(rememberDismissed(announcement.id))} title={dismiss} type="button"><Icon name="close" size={12} /></button>}</p>;
              })}</div>}
              {session && <FeedbackTray feedback={feedbackDrafts} />}
              {artifactReview && reviewComments.length > 0 && <ArtifactReviewTray comments={reviewComments}
                onClear={() => { const sessionId = session!.snapshot.sessionId; setArtifactComments((all) => { const rest = { ...all }; delete rest[sessionId]; return rest; }); }}
                onRemove={(id) => { const sessionId = session!.snapshot.sessionId; setArtifactComments((all) => ({ ...all, [sessionId]: (all[sessionId] ?? []).filter((each) => each.id !== id) })); }} />}
              {session?.agent.id === "claude" && session.snapshot.transport === "native" && durableState && <ClaudeNameChoice connected={connection === "connected"} onDismissSaved={() => setClaudeNameSaved(false)} onSaved={() => setClaudeNameSaved(true)} onUpdateSettings={updateAgentSettings} saved={claudeNameSaved} settings={durableState.settings} />}
              {session?.snapshot.pendingPlan && liveSessionIds.has(session.snapshot.sessionId) && !turn && <PlanDecision
                deciding={planDeciding?.sessionId === session.snapshot.sessionId ? planDeciding.decision : undefined}
                failure={planFailure?.sessionId === session.snapshot.sessionId ? planFailure.message : undefined}
                freshUnavailable={Boolean(activeSaved?.projectless)}
                onDecide={(decision) => void decidePlan(decision)}
                onOpenPrepared={planFailure?.sessionId === session.snapshot.sessionId && planFailure.made.length > 0 ? () => {
                  const made = durableState?.sessions.find((saved) => saved.sessionId === planFailure.made[0]);
                  if (made) void openSavedSession(made);
                } : undefined} />}
              <div className={`composer ${turn ? "is-running" : ""}`} onDragOver={(event) => { if (session && !submittingPrompt && event.dataTransfer.types.includes("Files")) event.preventDefault(); }} onDrop={(event) => { if (!session || submittingPrompt || event.dataTransfer.files.length === 0) return; event.preventDefault(); void addAttachmentFiles(event.dataTransfer.files); }}>
                {/* The box holds the draft and its send; what is chosen for it sits under the box (a flat box that grows, as Claude's desktop has). */}
                <div className="composer-box">
                {sessionQueue.length > 0 && <div className="composer-queue"><span className="composer-queue-label">{uiText.composer.queued}</span>{sessionQueue.map((queued, queuedIndex) => {
                  // Its pictures and files ride with it; one sent as pictures alone is named by them.
                  const attached = queued.attachments?.map((attachment) => attachment.summary.name) ?? [];
                  const referred = queued.mentions?.map((mention) => mention.summary.label) ?? [];
                  const label = queued.prompt || attached.join(", ");
                  return <span className="composer-queue-item" key={queued.id}><SkillBadge skill={queued.skill} />{editingQueued?.id === queued.id
                    ? <textarea aria-label={uiText.composer.editQueued} autoFocus className="composer-queue-edit" onBlur={() => finishQueuedEdit(true)} onChange={(event) => setEditingQueued({ id: queued.id, text: event.target.value })}
                        onKeyDown={(event) => { if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) { event.preventDefault(); finishQueuedEdit(true); } else if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); finishQueuedEdit(false); } }}
                        rows={Math.min(4, editingQueued.text.split("\n").length)} value={editingQueued.text} />
                    : <span onDoubleClick={() => setEditingQueued({ id: queued.id, text: queued.prompt })} title={uiText.composer.editQueued}>{label}</span>}{attached.length > 0 && <span className="composer-queue-attachments" title={attached.join("\n")}><Icon name="paperclip" size={11} />{attached.length}</span>}{referred.length > 0 && <span aria-label={uiText.fileMentions.queued(referred.length)} className="composer-queue-attachments" role="img" title={referred.join("\n")}><Icon name="link" size={11} />{referred.length}</span>}{!turn && queuedIndex === 0 && connection === "connected" && !session?.unavailableReason && <button aria-label={`${uiText.composer.sendQueued}: ${label}`} className="composer-queue-now" onClick={() => void sendQueuedNow()} title={uiText.composer.sendQueued} type="button">{uiText.composer.sendNow}</button>}{canSteerTurn(session?.snapshot, steerableTurn) && (!queued.skill || skillCanSteer) && !(attached.length > 0 && session?.snapshot.transport === "acp") && <button aria-label={`${uiText.composer.sendNow}: ${label}`} className="composer-queue-now" onClick={() => void steerQueuedPrompt(queued.id)} title={uiText.composer.steerQueued} type="button">{uiText.composer.sendNow}</button>}<button aria-label={uiText.composer.moveQueuedUp} disabled={queuedIndex === 0} onClick={() => void moveQueuedPrompt(queued.id, "up")} title={uiText.composer.moveQueuedUp} type="button">↑</button><button aria-label={uiText.composer.moveQueuedDown} disabled={queuedIndex === sessionQueue.length - 1} onClick={() => void moveQueuedPrompt(queued.id, "down")} title={uiText.composer.moveQueuedDown} type="button">↓</button><button aria-label={`${uiText.composer.removeQueued}: ${label}`} onClick={() => void unqueuePrompt(queued.id)} title={uiText.composer.removeQueued} type="button">×</button></span>;
                })}</div>}
                {pendingAttachments.length > 0 && <div className="composer-attachments">{pendingAttachments.map((attachment) => <span key={attachment.id}><Icon name="paperclip" size={12} /><span><strong>{attachment.summary.name}</strong><small>{formatAttachmentSize(attachment.summary.sizeBytes)}</small>{attachment.summary.readAsText && <small className="attachment-as-text" title={uiText.workbench.sentAsTextHelp}>{uiText.workbench.sentAsText}</small>}{attachment.summary.mediaType.startsWith("image/") && session?.snapshot.imageInputSupported === false && <small className="attachment-as-text" title={uiText.workbench.pictureAsFileHelp}>{uiText.workbench.pictureAsFile}</small>}</span><button aria-label={uiText.workbench.removeAttachment(attachment.summary.name)} onClick={() => setPendingAttachments((current) => current.filter((item) => item.id !== attachment.id))} type="button">×</button></span>)}</div>}
                {session && references.length > 0 && <div className="composer-attachments composer-references">{references.map((reference) => <span key={reference.key}><Icon name={referenceIcon(reference.kind)} size={12} /><span><strong>{reference.label}</strong><small>{uiText.fileMentions.kinds[reference.kind] ?? reference.kind}</small></span><button aria-label={uiText.fileMentions.remove(reference.label)} onClick={() => setReferences(session.snapshot.sessionId, references.filter((each) => each.key !== reference.key))} type="button">×</button></span>)}</div>}
                {/* `!` and a command: Synchord runs it in the conversation's folder (as Codex's and Muse Code's own terminals do). */}
                {shellDraft && <div className="composer-skill composer-one-turn" role="note"><small>{uiText.shellCommand.hint}</small></div>}
                {oneTurnDraft?.live && !oneTurnDraft.sameAsCurrent && <div className="composer-skill composer-one-turn" role="note">
                  <span className="one-turn-model">{uiText.oneTurnModel.chip(oneTurnDraft.name, oneTurnDraft.current)}</span><small>{uiText.oneTurnModel.cost}</small></div>}
                {selectedSkill && <div className="composer-skill"><SkillBadge skill={selectedSkill.invocation} onRemove={() => setSelectedSkill(undefined)} />{turn && !skillCanSteer && <small>{uiText.skills.queueOnly}</small>}</div>}
                <div className="composer-entry">
                <ComposerInput aria-activedescendant={mentionOpen && mentionList.length ? mentionOptionId(FILE_MENTION_ID, mentionIndex) : presetsShown ? presetOptionId(COMPOSER_MENU_ID, presetActive) : menuOpen && menuActive ? composerMenuOptionId(COMPOSER_MENU_ID, menuItems.indexOf(menuActive)) : undefined} aria-autocomplete="list" aria-controls={mentionOpen ? FILE_MENTION_ID : menuOpen || presetsShown ? COMPOSER_MENU_ID : undefined} aria-label={uiText.composer.ask} disabled={!session || submittingPrompt} onChange={(event) => { setPrompt(event.target.value); setComposerCaret(event.target.selectionStart); warmActiveConversation(event.target.value); }} onSelect={(event) => { composerFieldRef.current = event.currentTarget; setComposerCaret(event.currentTarget.selectionStart); }} onKeyDown={handleComposerKeyDown} onPaste={(event) => { if (event.clipboardData.files.length > 0) { event.preventDefault(); void addAttachmentFiles(event.clipboardData.files); } }} placeholder={selectedSkill ? selectedSkill.inputHint ?? uiText.skills.arguments : !session ? uiText.composer.noSession : artifactReview && reviewComments.length > 0 && !turn ? uiText.artifactReview.placeholder : submitMode === "steer" ? uiText.composer.steer : submitMode === "queue" ? uiText.composer.queue : uiText.composer.ask} value={prompt} />
                  <div className="composer-actions">
                    {turn ? (
                      <span className="turn-actions">
                        {canSteer && <button aria-label={uiText.workbench.steer} className="button secondary compact composer-overflow-action" disabled={(!prompt.trim() && !selectedSkill && pendingAttachments.length === 0) || picturesWait} onClick={() => void submitComposer(true)} title={uiText.composer.steer}><Icon name="send" size={15} /><span>{uiText.workbench.steer}</span></button>}
                        <button aria-label={uiText.workbench.queue} className="button secondary compact composer-overflow-action" disabled={!prompt.trim() && !selectedSkill && pendingAttachments.length === 0} onClick={() => void enqueuePrompt()} title={uiText.composer.queue}><Icon name="queue" size={15} /><span>{uiText.workbench.queue}</span></button>
                        <button aria-label={uiText.daily.stop} className="send-button stop-button" onClick={() => void cancelTurn()} title={uiText.daily.stop}><Icon name="stop" size={16} /></button>
                      </span>
                    ) : submittingPrompt && session ? (
                      // The message is starting (its Agent first): no
                      // turn to stop yet, but the stop is kept for it.
                      <button aria-label={pendingStop.stopping === session.snapshot.sessionId ? uiText.daily.stopping : uiText.daily.stop} className="send-button stop-button" disabled={pendingStop.stopping === session.snapshot.sessionId} onClick={() => pendingStop.request(session.snapshot.sessionId)} title={uiText.daily.stopStarting} type="button"><Icon name="stop" size={16} /></button>
                    ) : (
                      <button aria-label={uiText.workbench.sendPrompt} className="send-button" disabled={!session || (!prompt.trim() && pendingAttachments.length === 0 && !selectedSkill && !(artifactReview && reviewComments.length > 0 && !turn)) || Boolean(configChanging)} onClick={() => void submitComposer(false)} title={configChanging ? uiText.workbench.configPending : uiText.workbench.sendPrompt}><Icon name="send" size={17} /></button>
                    )}
                  </div>
                </div>
                </div>
                <div className="composer-footer">
                  <div className="composer-leading-actions">
                    <input accept={attachmentAccept(session?.snapshot)} hidden multiple onChange={(event) => { if (event.target.files) void addAttachmentFiles(event.target.files); event.target.value = ""; }} ref={attachmentInputRef} type="file" />
                    <button aria-label={uiText.daily.attach} className="composer-attach" disabled={!session || submittingPrompt} onClick={() => attachmentInputRef.current?.click()} title={!session?.snapshot.acceptsImagePrompts ? uiText.daily.attachText : session.snapshot.imageInputSupported === false ? uiText.daily.attachPicturesAsFiles : uiText.daily.attachImages} type="button"><Icon name="paperclip" size={15} /></button>
                    {activePreviewTab && (activePreviewTab.file || activePreviewTab.image) && <button aria-label={uiText.workbench.referenceFile(activePreviewTab.path)} className="composer-workspace-reference" disabled={!session || submittingPrompt} onClick={addActiveWorkspaceReference} title={uiText.workbench.attachOpenFile} type="button"><Icon name="file" size={14} /><span>{uiText.daily.openFile}</span></button>}
                    {/* Claude Code's output style is in the model menu; the agent it began with is beside its title, not offered here. */}
                    {session && <div className="composer-configuration-mode"><ComposerModePicker changing={configChanging} disabled={Boolean(turn)} held={sessionHeldModes} onChange={(configId, value) => void setSessionConfigOption(configId, value)} onNewSession={configureNewSessionFromActive} openRequest={pickerRequest?.target === "mode" && !AGENT_CHOICE_IDS.has(pickerRequest.configId) ? pickerRequest.serial : undefined} options={session.snapshot.configOptions.filter((option) => !AGENT_CHOICE_IDS.has(option.id))} /></div>}
                    {session && <CollaborateMenu agents={teamAgentChoices} capabilities={runs.capabilities} connected={connection === "connected"} key={`collaborate:${session.snapshot.sessionId}`}
                      conversation={{ sessionId: session.snapshot.sessionId, agent: session.agent.id, workspacePath: session.snapshot.workspacePath,
                        model: configValue(session.snapshot.configOptions, "model"), reasoningEffort: configValue(session.snapshot.configOptions, "thought_level"), permissionMode: configValue(session.snapshot.configOptions, "mode") }}
                      fanout={{ available: !turn && !selectedSkill && Boolean(prompt.trim()) && pendingAttachments.length === 0 && fanoutAvailable, open: () => setFanoutOpen(true) }}
                      leadAgent={activeLeadAgent} onConfigureTeam={(settings) => configureTeam(session.snapshot.sessionId, settings)} onOpenHead={openTeamConversation}
                      onReviewThis={() => setReviewRequest({})} onStartCompetition={(params) => startRun(() => runs.createCompetition(params))} onStartDiscussion={(params) => startDiscussion(params)}
                      onStartReviewLoop={(params) => startRun(() => runs.createReviewLoop(params))}
                      prompt={prompt} promptBlocked={Boolean(selectedSkill) || pendingAttachments.length > 0} renderAvatar={renderTeamAvatar}
                      reviewThisAvailable={connection === "connected" && !turn && !openingSessionId}
                      sequential={{ available: !turn && connection === "connected" && (durableState?.sessions.length ?? 0) >= 2, active: Boolean(sequentialRun && sequentialRun.status !== "completed" && sequentialRun.status !== "stopped"), open: () => setSequentialOpen(true) }}
                      team={teams[session.snapshot.sessionId]} />}
                    {session && <RunChip agentName={agentDisplayName} onOpen={() => openDock("collaboration")} onOpenDiscussion={openDiscussion} runs={chipRuns(runs.runs, session.snapshot.sessionId)} />}
                    {session && <BackgroundMark onToggle={toggleBackgroundView} open={backgroundViewOpen} summary={backgroundSummary} />}
                    <div className="composer-context"><span>{uiText.daily.newLine}</span><kbd>{shortcuts.insert_newline.replaceAll("Mod", "Ctrl").replaceAll("Enter", "↵")}</kbd></div>
                  </div>
                  <div className="composer-trailing-actions">
                    {session && <ComposerConfigPicker key={session.snapshot.sessionId} changing={configChanging} disabled={Boolean(turn)} openRequest={pickerRequest?.target === "config" ? pickerRequest.serial : undefined} openTarget={pickerRequest?.configId} modelNote={museContributorNote(session.agent.id, museContributor?.sessionId === session.snapshot.sessionId ? museContributor.on : undefined, activeComposerConfigOptions, uiText.agentOwnSettings.contributorNote)} notice={museReasoningNotice(session.agent.id, activeComposerConfigOptions)} onChange={(configId, value) => void setSessionConfigOption(configId, value)} onNewSession={configureNewSessionFromActive} options={activeComposerConfigOptions} />}
                    {session && <ContextControl
                agentName={session.agent.name}
                // A live Antigravity conversation reads its own meter: its model's group,
                // or the model's own week (Gemini 4 Argon); the account's otherwise.
                allowance={(session.agent.id === "claude" && session.snapshot.transport === "native") || (session.agent.id === "muse" && session.snapshot.transport === "msp" && liveSessionIds.has(session.snapshot.sessionId))
                  || (session.agent.id === "antigravity" && session.snapshot.transport === "antigravity_server" && liveSessionIds.has(session.snapshot.sessionId))
                  ? { kind: "live", sessionId: session.snapshot.sessionId, connected: connection === "connected" && liveSessionIds.has(session.snapshot.sessionId), readOnOpen: session.agent.id === "antigravity" }
                  : { kind: "account", quotas: sessionHealth.find((health) => health.id === session.agent.id)?.quotas, observedAtMs: sessionHealth.find((health) => health.id === session.agent.id)?.quotasObservedAtMs, reading: (sessionOnBack ? backSide.checkingAgents : checkingAgents).has(session.agent.id), onRead: connection === "connected" ? () => readSessionHealth(session.agent.id) : undefined,
                    model: String(session.snapshot.configOptions.find((option) => option.id === "model")?.currentValue ?? "") || undefined }}
                busy={Boolean(turn) || session.snapshot.runtime !== "ready" || connection !== "connected"}
                canCompact={sessionContext.reading ? sessionContext.reading.compactSupported : session.snapshot.commands.some((command) => command.name === "compact")}
                context={sessionContext}
                canShowDetails={session.snapshot.commands.some((command) => command.name === "context")}
                // The service's own compaction where it reads the context (all five Agents);
                // admission only -- completion comes back as contextChanged.
                onCompact={() => sessionContext.reading
                  ? void callAgentd("session.compact", { sessionId: session.snapshot.sessionId }).catch(reportError)
                  : void startTurn({ sessionId: session.snapshot.sessionId, prompt: "/compact" })}
                onOpenUsage={() => openAgentPage("usage")}
                onShowDetails={() => void startTurn({ sessionId: session.snapshot.sessionId, prompt: "/context" })}
                reading={contextReading} />}
                  </div>
                </div>
              </div>
            </div>
              {startingAgentSessionId && startingAgentSessionId === session?.snapshot.sessionId ? <p className="composer-note" role="status">{uiText.composer.startingAgent}</p> : sharedWorkspacePeers.length > 0 ? <p className="composer-note shared-workspace-note" title={`${uiText.workbench.sharedWorkspace(sharedWorkspacePeers.length)} ${uiText.workbench.sharedWorkspaceHint}`}>{uiText.workbench.sharedWorkspaceShort}</p> : <p className="composer-note">{uiText.daily.newLine} <kbd>{shortcuts.insert_newline.replaceAll("Mod", "Ctrl").replaceAll("Enter", "↵")}</kbd></p>}
            </div>}
          </section> : view === "compare" && comparison ? <ComparisonPanel onClose={() => setView("conversation")} sides={comparison.sides} subtitle={comparison.subtitle} title={comparison.title} /> : null}

          {terminalTabs.length > 0 && <>
            <div aria-label={uiText.workbench.resizeTerminal} aria-orientation="horizontal" aria-valuemax={TERMINAL_MAX_HEIGHT} aria-valuemin={TERMINAL_MIN_HEIGHT} aria-valuenow={terminalHeight} className="terminal-separator" onDoubleClick={() => { setTerminalHeight(DEFAULT_LAYOUT_VIEW.terminalHeight); setTerminalCollapsed(false); }} onKeyDown={(event) => { if (!["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return; event.preventDefault(); if (event.key === "Home") { setTerminalCollapsed(true); return; } const result = event.key === "End" ? { collapsed: false, height: TERMINAL_MAX_HEIGHT } : resizeTerminal(terminalHeight, event.key === "ArrowUp" ? -16 : 16); setTerminalHeight(result.height); setTerminalCollapsed(result.collapsed); }} onPointerDown={(event) => { event.preventDefault(); beginTerminalResize(event.clientY); }} role="separator" tabIndex={terminalCollapsed ? -1 : 0} title={uiText.workbench.resizeTerminalHint} />
            <section aria-hidden={terminalCollapsed} className="bottom-terminal-panel">
              <div className="terminal-tab-row"><div className="terminal-tabs">{terminalTabs.map((tab, index) => {
                const title = terminalTitles[index];
                return <div className={`terminal-tab ${tab.id === activeTerminalTabId ? "active" : ""} ${tab.id === splitTerminalTabId ? "split" : ""}`} key={tab.id}><button className="terminal-tab-select" onClick={() => { setActiveTerminalTabId(tab.id); setTerminalCollapsed(false); }} type="button"><Icon name="command" size={13} /><span>{title}</span></button><button aria-label={uiText.terminal.close(title)} className="terminal-tab-close" onClick={() => closeTerminalTab(tab.id)} type="button">×</button></div>;
              })}</div><select aria-label={uiText.terminal.profile} className="terminal-launch-choice" onChange={(event) => setTerminalLaunchChoice(event.target.value as TerminalProfile)} value={terminalShells.includes(terminalLaunchChoice) ? terminalLaunchChoice : "default_shell"}>{terminalShells.map((shell) => <option key={shell} value={shell}>{shell === "default_shell" ? uiText.terminal.defaultShell : TERMINAL_SHELL_NAMES[shell]}</option>)}</select><button aria-label={uiText.terminal.add} className="terminal-add" disabled={terminalTabs.length >= 4} onClick={addTerminal} title={uiText.terminal.add} type="button"><Icon name="plus" size={14} /></button><button aria-label={splitTerminalTabId ? uiText.terminal.unsplit : uiText.terminal.split} className="terminal-split" disabled={terminalTabs.length < 2} onClick={() => setSplitTerminalTabId((current) => current ? undefined : terminalTabs.find((tab) => tab.id !== activeTerminalTabId)?.id)} title={splitTerminalTabId ? uiText.terminal.unsplit : uiText.terminal.split} type="button"><Icon name="split" size={14} /></button><button aria-label={uiText.terminal.hide} className="terminal-hide" onClick={() => setTerminalCollapsed(true)} title={uiText.terminal.hide} type="button"><Icon name="chevron" size={14} /></button></div>
              <div className={`terminal-stack ${splitTerminalTabId ? "split" : ""}`}>{terminalHost && terminalTabs.map((tab) => { const visible = tab.id === activeTerminalTabId || tab.id === splitTerminalTabId; return <div className={`terminal-instance ${visible ? "active" : ""}`} key={tab.id}><Suspense fallback={<div className="file-state">{uiText.terminal.loading}</div>}><TerminalView active={!fullViewPanel && !terminalCollapsed && visible} deferred={tab.restored} fontFamily={appearance.terminalFontFamily} fontSize={appearance.terminalFontSize} onError={reportError} onTitle={(title) => renameTerminalTab(tab.id, title)} place={environmentSetting?.available ? (terminalOnWindows ? "Windows" : "WSL") : undefined} profile={tab.profile} sessionId={session?.snapshot.sessionId} workspacePath={session ? undefined : terminalWorkspacePath} theme={resolvedTheme} /></Suspense></div>; })}</div>
            </section>
          </>}
          </div>

          {!effectiveRightRailCollapsed && (
            <RailSeparator
              onKeyboardResize={resizeRailFromKeyboard}
              onPointerResize={beginRailResize}
              rail="right"
              width={rightRailWidth}
            />
          )}

          <aside className="inspector-panel" aria-hidden={effectiveRightRailCollapsed} inert={effectiveRightRailCollapsed}>
            <div className="dock-header">
              <button className="dock-return-conversation text-button" onClick={toggleRightRail} type="button"><Icon name="chevron" size={13} />{uiText.workbench.conversation}</button>
              <DockTabs active={fullViewActive && conversationTab ? "conversation" : dockView} closeLabel={uiText.tabs.close} label={uiText.workbench.panelViews} newLabel={uiText.tabs.newTabHint} onClose={closeDockTab} onNew={() => openDock("new")}
                onSelect={(tab) => tab === "conversation" ? setPanelTabChosenFor(undefined) : openDock(tab)}
                tabs={fullViewActive ? [{ view: "conversation", label: uiText.workbench.conversation, icon: "message", fixed: true }, ...dockTabs] : dockTabs} />
              <button aria-label={fullViewActive ? uiText.tabs.splitView : uiText.tabs.fullView} aria-pressed={fullViewActive} className="icon-button small dock-full-view" onClick={toggleFullView} title={fullViewActive ? uiText.tabs.splitView : uiText.tabs.fullView} type="button"><Icon name={fullViewActive ? "split" : "expand"} size={15} /></button>
              {panelBesideTitle && panelToggle}
            </div>

            {/* Hidden, not unmounted, behind the conversation's tab: a page drawn
                natively hides with it, and the files keep their place. */}
            <div aria-labelledby={dockView ? dockTabId(dockView) : undefined} className={`inspector-content dock-view-${dockView?.startsWith("web:") || dockView?.startsWith("page:") ? "web" : dockView}`} hidden={fullViewActive && conversationTab} id="inspector-panel" role="tabpanel">
              {dockView === "new" && <NewTabPage onAddress={(url) => void openWebAddress(url)} onClearData={() => setClearingBrowsingData(true)} onOpen={chooseFromNewTab} tools={newTabTools}
                terminal={{ label: uiText.workbench.terminal, shortcut: chord(shortcuts.toggle_terminal), count: terminalTabs.length, disabled: !terminalHost, onPress: showTerminal }} />}
              {dockView?.startsWith("web:") && <WebAppPane app={dockView.slice(4) as WebAppId} key={dockView} />}
              {dockView?.startsWith("page:") && <WebPagePane key={dockView} lendTo={session && hasConversation ? sessionDisplayName ?? session.agent.name : undefined} lent={lentPages[dockView.slice(5)]}
                onClearData={() => setClearingBrowsingData(true)} onLend={() => void lendPage(dockView.slice(5))} onManageSites={() => { setSettingsSection("general"); setSettingsCard("web-browser"); setAgentSettingsOpen(true); }} onOpenDownloads={() => openDock("downloads")} onOpenHistory={() => openDock("history")} onPointOut={appendToComposer} onTakeBack={() => takePageBack(dockView.slice(5))} page={dockView.slice(5)} />}
              {dockView === "history" && <WebHistoryView onOpen={(url) => void openWebAddress(url, false)} />}
              {dockView === "subagents" && (session && hasConversation
                ? <SubagentsPanel agentName={sessionDisplayName ?? session.agent.name} connected={connection === "connected" && liveSessionIds.has(session.snapshot.sessionId)} key={session.snapshot.sessionId} onOpenReference={onOpenReference} sessionId={session.snapshot.sessionId} tasks={observedTasks} workspacePath={activeWorkspacePath} />
                : <div className="inspector-empty inspector-tab-empty">{uiText.workbench.createToInspect}</div>)}
              {dockView === "downloads" && <WebDownloadsView downloads={downloads} onCleared={() => void invokeHost("webDownloadList", undefined).then(setDownloads).catch(reportError)} onError={reportError} />}
              {dockView === "files" && <section className={`file-dock ${fileTreeCollapsed ? "tree-collapsed" : ""}`}>
                <div className="file-dock-preview">
                  <div className="file-dock-tabbar">
                    <PreviewTabs activeId={activePreviewTabId} onClose={closePreviewTab} onMove={reorderPreviewTabs} onSelect={selectPreviewTab} tabs={previewTabs} />
                    <button aria-label={fileTreeCollapsed ? uiText.workspaceBrowser.showTree : uiText.workspaceBrowser.hideTree} className={`icon-button small ${fileTreeCollapsed ? "panel-hidden" : ""}`} onClick={() => setFileTreeCollapsed((collapsed) => !collapsed)} title={fileTreeCollapsed ? uiText.workspaceBrowser.showTree : uiText.workspaceBrowser.hideTree} type="button"><Icon name="tree" size={15} /></button>
                  </div>
                  {!activePreviewTab ? <div className="file-dock-empty"><Icon name="file" size={32} /><strong>{uiText.workbench.openFile}</strong><span>{uiText.workbench.openFileHelp}</span></div> : <>
                    <div className="file-toolbar">
                      <div><span className="section-label">{activePreviewTab.kind === "diff" ? uiText.workspaceBrowser.readOnlyDiff : uiText.workspaceBrowser.readOnlyPreview}</span><strong>{activePreviewTab.path}</strong></div>
                      <button className="button ghost" disabled={activePreviewTab.loading} onClick={reloadActivePreview} type="button">{uiText.workbench.reload}</button>
                    </div>
                    <div className="file-viewer">
                      {activePreviewTab.staleReason && <div className="file-warning stale-preview-warning" role="status">{previewStaleMessage(activePreviewTab.staleReason)}</div>}
                      {activePreviewTab.error && (activePreviewTab.file || activePreviewTab.image || activePreviewTab.document || activePreviewTab.diff) && <div className="file-warning preview-reload-error">{uiText.workspaceBrowser.reloadFailed(documentPreviewError(locale, activePreviewTab.error))}</div>}
                      {/* A document or a diff already drawn stays while it is read again: a diff's
                          review holds the undo of the hunk it reverted, which went with it when
                          the reading replaced it (seen in a build). */}
                      {activePreviewTab.loading && !activePreviewTab.document && !activePreviewTab.diff ? <div className="file-state">{uiText.workspaceBrowser.readingPreview}</div> : activePreviewTab.error && !activePreviewTab.file && !activePreviewTab.image && !activePreviewTab.document && !activePreviewTab.diff ? <div className="file-state error">{documentPreviewError(locale, activePreviewTab.error)}</div> : activePreviewTab.kind !== "diff" && (activePreviewTab.file || activePreviewTab.image || activePreviewTab.document) ? <><WorkspaceFilePreview document={activePreviewTab.document} file={activePreviewTab.file} image={activePreviewTab.image} line={activePreviewTab.line} onLoadWindow={loadPreviewWindow} onOpenReference={openWorkspaceReference} onSelectSheet={selectPreviewSheet} path={activePreviewTab.path} workspacePath={activeWorkspacePath} /></> : activePreviewTab.kind === "diff" && activePreviewTab.diff ? session ? <GitDiffReview diff={activePreviewTab.diff} feedback={feedbackDrafts} onError={reportError} onMutated={reloadActivePreview} sessionId={session.snapshot.sessionId} workspacePath={activeWorkspacePath} /> : <div className="file-state">{uiText.workspaceBrowser.noTextDiff}</div> : <div className="file-state">{uiText.workspaceBrowser.previewUnavailable}</div>}
                    </div>
                  </>}
                </div>
                {!fileTreeCollapsed && <><div aria-label={uiText.workspaceBrowser.resizeTree} className="file-tree-separator" onPointerDown={(event) => { event.preventDefault(); beginFileTreeResize(event.clientX); }} role="separator" /><div className="file-dock-tree">{session ? <WorkspaceBrowser key={session.snapshot.sessionId} onClearRecent={() => setRecentFileState((current) => clearRecentFiles(current, session.snapshot.sessionId))} onError={reportError} onOpenFile={(path) => void openWorkspaceFile(path)} onRemoveRecent={(path) => setRecentFileState((current) => removeRecentFile(current, session.snapshot.sessionId, path))} onToggleRecent={() => setRecentFilesCollapsed((collapsed) => !collapsed)} recentCollapsed={recentFilesCollapsed} recentPaths={recentPaths(recentFileState, session.snapshot.sessionId)} selectedPath={activePreviewTab && activePreviewTab.kind !== "diff" ? activePreviewTab.path : undefined} sessionId={session.snapshot.sessionId} /> : <div className="inspector-empty">{uiText.workbench.createToBrowse}</div>}</div></>}
              </section>}

              {dockView === "browser" && <Suspense fallback={<div className="file-state">…</div>}><BrowserPane agentName={session?.agent.name} key={session?.snapshot.sessionId} locale={locale} onShowPage={(page) => openDock(`page:${page}`)} onTakeBack={takePageBack} sessionId={session?.snapshot.sessionId} /></Suspense>}
              {dockView === "background" && (session
                ? <BackgroundPanel key={session.snapshot.sessionId} agentName={agentDisplayName} modeName={(agent, mode) => choiceText(locale, permissionModeName(teamAgentChoices, agent, mode) ?? mode)} loadMember={(headSessionId) => callAgentd<TeamHeadDetail>("team.head", { sessionId: session.snapshot.sessionId, headSessionId })}
                    memberOf={memberOf} onMergeMember={(headSessionId) => mergeTeamHead(session.snapshot.sessionId, headSessionId)} onOpenMember={openTeamConversation} onStopMembers={(headSessionId) => stopTeamHeads(session.snapshot.sessionId, headSessionId)}
                    renderAvatar={renderTeamAvatar} sessionId={session.snapshot.sessionId} shelf={backgroundShelf} tasks={observedTasks}
                    roster={session.agent.id === "grok" ? <ResidentRoster connected={connection === "connected"} onOpen={openTeamConversation} onOpenHistory={() => setHistoryOpen({ kind: "agent", agent: "grok" })}
                      placeName={projectName} rows={session.snapshot.residentSessions} sessionId={session.snapshot.sessionId} sessions={durableState?.sessions ?? []} /> : undefined}
                    tasksConnected={connection === "connected" && liveSessionIds.has(session.snapshot.sessionId)}
                    team={activeLeadAgent ? teams[session.snapshot.sessionId] : undefined} teamConnected={connection === "connected"} waiting={waitingSessions} />
                : <div className="inspector-empty inspector-tab-empty">{uiText.workbench.createToInspect}</div>)}
              {dockView === "side" && (session && activeSide
                ? <SideConversationPanel agent={session.agent.id} agentAccent={accentColors[presentationFor(agentPresentation, session.agent.id)?.accent ?? "default"]} agentName={sessionDisplayName ?? session.agent.name} copiedMessage={copiedMessage} key={activeSide.sideSessionId}
                    avatar={<AgentAvatar agent={session.agent.id} bitmapSrc={avatarFor(agentAvatars, session.agent.id)?.dataUrl} className="message-avatar agent-avatar" label={sessionDisplayName} presentation={presentationFor(agentPresentation, session.agent.id)} size={20} />}
                    onAsk={(prompt) => sideConversations.ask(session.snapshot.sessionId, prompt)} onCopy={(key, content) => void copyMessage(key, content)}
                    onDelete={() => deleteSide(activeSide.sideSessionId)}
                    onEnd={() => {
                      const parent = session.snapshot.sessionId;
                      // A saved side is put away into the list; the tab stays for it.
                      if (activeSide.retention?.type === "saved") setSavedSides((current) => ({ parent, sides: current?.parent === parent ? current.sides : [], warnings: current?.parent === parent ? current.warnings : [], pending: true }));
                      void sideConversations.close(parent);
                      setRightRailCollapsed(true); setRightRailForcedOpen(false);
                    }}
                    onOpenReference={onOpenReference} onStop={() => void sideConversations.stop(session.snapshot.sessionId)} view={activeSide} workspacePath={activeWorkspacePath} />
                : session && sideParentId && savedHere
                  ? <SavedSidesList busy={sideBusy} failed={savedHere.failed} onDelete={(sideSessionId) => void deleteSide(sideSessionId)} onOpen={(sideSessionId) => void reopenSide(sideSessionId)} sides={savedHere.sides} warnings={savedHere.warnings} />
                  : <div className="inspector-empty inspector-tab-empty">{uiText.workbench.createToInspect}</div>)}
              {dockView === "review" && (session && durableState
                ? <ReviewPanel agentName={agentDisplayName} connected={connection === "connected"} key={session.snapshot.sessionId} loadFindings={reviews.findings}
                    loadFreshness={reviews.freshness} onNextRound={(review) => setReviewRequest({ nextOf: review })}
                    onOpen={openTeamConversation} onReturn={returnReviewFindings} onStop={reviews.stop} renderAvatar={renderTeamAvatar} reviews={reviews.reviews} sessionId={session.snapshot.sessionId} sessions={durableState.sessions} />
                : <div className="inspector-empty inspector-tab-empty">{uiText.workbench.createToInspect}</div>)}
              {dockView === "collaboration" && <CollaborationPanel agentName={agentDisplayName} agents={teamAgentChoices} connected={connection === "connected"} elsewhere={runsElsewhere} onOpenConversation={openTeamConversation}
                onOpenDiscussion={openDiscussion} operations={runs} placeName={projectName} readOnlyAgents={runs.capabilities?.readOnlyAgents ?? []} renderAvatar={renderTeamAvatar} runs={projectRuns} />}
              {dockView === "pulls" && (session && hasConversation
                ? pullRequestNumber === undefined
                  ? <PullRequestList key={session.snapshot.sessionId} onOpen={setPullRequestNumber} onRead={(listing) => setPullRequestViewer(listing.viewerLogin)} sessionId={session.snapshot.sessionId} />
                  : <PullRequestDetailView agentName={sessionDisplayName ?? session.agent.name} backLabel={prText.back} conversationTitle={activeSaved?.title || uiText.workbench.conversation}
                      key={`${session.snapshot.sessionId}:${pullRequestNumber}`} number={pullRequestNumber} onBack={() => setPullRequestNumber(undefined)} onSent={() => undefined}
                      renderMarkdown={(words) => <RichMessage onOpenReference={onOpenReference} workspacePath={activeWorkspacePath}>{words}</RichMessage>} sessionId={session.snapshot.sessionId} viewerLogin={pullRequestViewer} />
                : <div className="inspector-empty inspector-tab-empty">{prText.noConversation}</div>)}
              {dockView === "changes" && (
                <div>
                  {session
                    ? <GitPanel key={session.snapshot.sessionId} latestCompletedTurnId={lastCompletedTurn?.turnId} onError={reportError} onOpenDiff={(change, repository) => void openGitDiff(change, repository)} onOpenPullRequest={(number) => { setPullRequestNumber(number); openDock("pulls"); }} onStatus={changeCount.report} refreshKey={Math.max(lastCompletedTurn?.seq ?? 0, filesChangedSeq)} selectedPath={activePreviewTab?.kind === "diff" ? activePreviewTab.path : undefined} selectedRepository={activePreviewTab?.kind === "diff" ? activePreviewTab.repository : undefined} sessionId={session.snapshot.sessionId} />
                    : <div className="inspector-empty inspector-tab-empty">{uiText.workbench.createToInspect}</div>}
                </div>
              )}

              {dockView === "activity" && (
                <div>
                  <div aria-label={uiText.workbench.activityView} className="activity-tabs" role="tablist">
                    <button aria-selected={activityView === "session"} className={activityView === "session" ? "active" : ""} onClick={() => setActivityView("session")} role="tab" type="button">{uiText.workbench.session}</button>
                    <button aria-selected={activityView === "tools"} className={activityView === "tools" ? "active" : ""} onClick={() => setActivityView("tools")} role="tab" type="button">{uiText.workbench.tools}</button>
                    <button aria-selected={activityView === "logs"} className={activityView === "logs" ? "active" : ""} onClick={() => setActivityView("logs")} role="tab" type="button">{uiText.workbench.logs}</button>
                  </div>
                  {activityView === "session" && <section className="inspector-section current-session-settings">
                    {session && <div className="runtime-card">
                      {namesItsTransport(session.agent.id) && <div className="runtime-row"><span>{uiText.workbench.transport}</span><strong>{sessionTransportName(session.agent.id, session.snapshot.transport, uiText.workbench)}</strong></div>}
                      <div className="runtime-row"><span>{uiText.workbench.turnLabel}</span><strong>{turn ? uiText.workbench.running : session ? uiText.workbench.ready : "—"}</strong></div>
                    </div>}
                    {session?.agent.id === "antigravity" && <div className="transport-evidence-note">
                      <strong>{session.snapshot.transport === "acp" ? uiText.workbench.antigravityAcpOwner : session.snapshot.transport === "antigravity_server" ? uiText.workbench.antigravityServerOwner : uiText.workbench.antigravityNativeOwner}</strong>
                      <span>{session.snapshot.transport === "acp" ? uiText.workbench.antigravityAcpUsage : session.snapshot.transport === "antigravity_server" ? uiText.workbench.antigravityServerUsage : uiText.workbench.antigravityNativeUsage}</span>
                    </div>}
                    {(session?.agent.id === "codex" || session?.agent.id === "claude") && <div className="transport-evidence-note">
                      <strong>{session.snapshot.transport === "acp" ? uiText.workbench.acpOwner : session.agent.id === "codex" ? uiText.workbench.codexNativeOwner : uiText.workbench.claudeNativeOwner}</strong>
                      <span>{session.snapshot.transport === "acp" ? (session.agent.id === "codex" ? uiText.workbench.codexAcpDetail : uiText.workbench.claudeAcpDetail) : uiText.workbench.nativeTransportDetail}</span>
                    </div>}
                    {dangerousModeActive && <div className="dangerous-config-state"><strong>{uiText.workbench.bypassActive}</strong><span>{uiText.workbench.bypassStateDetail}</span></div>}
                    {session && activeSessionOtherOptions.length > 0 ? <SessionConfigFields changing={configChanging} disabled={Boolean(turn)} onChange={(configId, value) => void setSessionConfigOption(configId, value)} options={localizedOptions(locale, activeSessionOtherOptions)} /> : <div className="inspector-empty">{uiText.workbench.noLiveControls}</div>}
                  </section>}
                  {activityView === "tools" && <section className="inspector-section tools-section">
                    <div className="section-heading"><span className="section-label">{uiText.workbench.toolCalls}</span><span className="count-badge">{toolCalls.length}</span></div>
                    {toolCalls.length > 0 ? toolCalls.map((toolCall) => (
                      <div className="tool-card" key={toolCall.tool_call_id}>
                        <span className="tool-icon"><Icon name={toolKindIcon(toolCall.kind)} size={15} /></span>
                        <span><strong>{toolCall.title}</strong><small>{uiText.timeline.toolStatus[toolCall.status as keyof typeof uiText.timeline.toolStatus] ?? toolCall.status.replaceAll("_", " ")}</small></span>
                      </div>
                    )) : <div className="inspector-empty">{uiText.workbench.toolEmpty}</div>}
                  </section>}
                  {activityView === "logs" && <section className="activity-logs">
                    <div className="diagnostic-actions"><button className="text-button" onClick={() => void copyDiagnostics()} type="button">{uiText.workbench.copyReport}</button><small>{uiText.workbench.reportExcludes}</small></div>
                    <div className="activity-log-meta"><span>{uiText.workbench.redactedDiagnostics}</span><strong>{stderr.length}</strong><small>{uiText.workbench.eventSequence(events.at(-1)?.seq ?? 0)}</small></div>
                    <pre>{stderr.length > 0 ? stderr.join("\n") : uiText.workbench.noDiagnostics}</pre>
                  </section>}
                </div>
              )}
            </div>
          </aside>
        </div>
      </section>

      {agentSettingsOpen && (
        <AgentSettingsDialog
          agents={agents}
          connection={connection}
          environment={environmentControls}
          rescanning={rescanningAgents}
          rescanNotice={agentRescanNotice}
          liveSessions={String(liveSessionIds.size)}
          desktop={{ schemaVersion: 11, theme, distro, agentdPath, appearance, shortcuts, agentPresentation, layout: panelLayout, locale, companionVisible, companionOrder, companionPet, companionSize, sound, activeSkinId }}
          initialSection={settingsSection}
          initialCard={settingsCard}
          conversation={!showNewConversation && session && !session.unavailableReason ? {
            agent: session.agent.id, workspaceRoot: session.snapshot.workspaceRoot, workspacePath: session.snapshot.workspacePath, commands: session.snapshot.commands,
          } : undefined}
          projects={durableState?.projects}
          health={agentHealth}
          onOpenAgentSetting={openFromAgentSettings}
          onOpenStatusPage={openAgentPage}
          onProfileChange={setUserProfile}
          systemName={systemName}
          onClose={() => { setAgentSettingsOpen(false); setSettingsCard(undefined); }}
          onConnect={() => void connect()}
          onAssetsChange={() => {
            setAgentAvatars(readAgentAvatars());
            const background = readLocalBackground();
            applyLocalBackground(background);
            document.body.dataset.hasBackground = background ? "true" : "false";
            applySkinPalette(skinById(activeSkinId).palettes[resolvedTheme]);
            reportWindowChrome(skinById(activeSkinId).palettes[resolvedTheme]);
          }}
          onDesktopChange={(next) => {
            setTheme(next.theme);
            setDistro(next.distro);
            setAgentdPath(next.agentdPath);
            setAppearance(next.appearance);
            setShortcuts(next.shortcuts);
            setAgentPresentation(next.agentPresentation);
            setLocale(next.locale);
            setCompanionVisibleState(next.companionVisible);
            setCompanionPet(next.companionPet);
            setCompanionOrder(next.companionOrder);
            setCompanionSize(next.companionSize);
            setSound(next.sound);
            setActiveSkinId(next.activeSkinId);
          }}
          onDisconnect={() => void disconnect()}
          onRescan={() => void rescanAgents()}
          onResetLayout={resetWorkbenchLayout}
          onRefreshWslHost={(nextDistro, nextPath) => void refreshWslHost(nextDistro, nextPath)}
          onInstallEmbedded={() => void installEmbedded()}
          wslHost={wslHost}
          wslHostLoading={wslHostLoading}
          onUpdateSettings={async (next) => { if (connection === "connected") await updateAgentSettings(next); }}
          settings={durableState?.settings ?? { hiddenBuiltinAgents: [], builtinAgentOrder: normalizeBuiltinOrder([]) }}
        />
      )}

      {toolsExtensionsOpen && <ToolsExtensionsDialog
        skills={skills}
        onSelectSkill={selectSkill}
        // From an Agent's settings page: its tab, hidden or not, for the project chosen there.
        agents={selectableAgents.filter((agent) => agent.id === toolsExtensionsFrom?.agent || !durableState?.settings.hiddenBuiltinAgents.includes(agent.id))}
        initialAgent={toolsExtensionsFrom?.agent}
        connected={connection === "connected"}
        workspacePath={toolsExtensionsFrom?.workspacePath ?? (showNewConversation ? workspacePath : activeWorkspacePath)}
        liveSession={!showNewConversation && session && liveSessionIds.has(session.snapshot.sessionId) && !session.unavailableReason ? {
          agent: session.agent.id, id: session.snapshot.sessionId, commands: session.snapshot.commands, configOptions: session.snapshot.configOptions,
        } : undefined}
        commandsBusy={Boolean(turn || configChanging || session?.snapshot.runtime !== "ready")}
        onRunCommand={(sessionId, commandPrompt) => {
          setToolsExtensionsOpen(false);
          void startTurn({ sessionId, prompt: commandPrompt });
        }}
        onClose={() => { setToolsExtensionsOpen(false); setToolsExtensionsFrom(undefined); }}
        avatars={Object.fromEntries(agentAvatars.map((item) => [item.agent, item.dataUrl]))}
        presentations={agentPresentation}
      />}

      {scheduledOpen && <ScheduledTasksDialog agents={agents} connected={connection === "connected"} folders={(durableState?.projects ?? []).map((project) => project.workspacePath)}
        onClose={() => setScheduledOpen(false)} onOpenConversation={(sessionId) => {
          const saved = durableState?.sessions.find((entry) => entry.sessionId === sessionId);
          setScheduledOpen(false);
          if (saved) void openSavedSession(saved);
        }} sessions={durableState?.sessions ?? []} />}
      {scheduleFor && <ScheduledTaskEditor agents={agents} conversation={scheduleFor} folders={(durableState?.projects ?? []).map((project) => project.workspacePath)}
        onClose={() => setScheduleFor(undefined)} onSaved={() => { setScheduleFor(undefined); setScheduledOpen(true); }} />}
      {usageStatsOpen && <UsageStatsDialog
        agents={selectableAgents.filter((agent) => !durableState?.settings.hiddenBuiltinAgents.includes(agent.id))}
        avatars={Object.fromEntries(agentAvatars.map((item) => [item.agent, item.dataUrl]))}
        canReset={usageStatsReset}
        connected={connection === "connected"}
        onClose={() => setUsageStatsOpen(false)}
        presentations={agentPresentation}
      />}

      {agentPage && (() => {
        // With both running the page shows one side and acts on it; the side in front is read as before.
        const shownSide = dualServices ? agentPageSide ?? sidesNow.front : undefined;
        const onOther = Boolean(shownSide && backSide.side && shownSide === backSide.side);
        const notHidden = (agent: AgentDescriptor) => !durableState?.settings.hiddenBuiltinAgents.includes(agent.id);
        const frontAgents = presentedAgents(aliasedAgents(agents, agentPresentation), durableState?.settings).filter(notHidden);
        const otherAgents = presentedAgents(aliasedAgents(backSide.serviceId ? otherSideAgents[backSide.serviceId] ?? [] : [], agentPresentation), durableState?.settings).filter(notHidden);
        const otherHealth = backSide.health.filter((health) => !durableState?.settings.hiddenBuiltinAgents.includes(health.id));
        const sideOf = (side: AgentEnvironment) => side === backSide.side
          ? { agents: otherAgents, health: otherHealth, updates: backSide.updates, grok: backSide.grokUpdate, live: backSide.live }
          : { agents: frontAgents, health: visibleAgentHealth, updates: agentUpdates, grok: grokUpdate, live: connection === "connected" };
        // A dot on the other side's tab: its service is down, an update waits, an Agent is behind this side's, or an account is signed out.
        const attention = (side: AgentEnvironment) => {
          const there = sideOf(side);
          const here = sideOf(side === "windows" ? "wsl" : "windows");
          return !there.live || updateWaiting(there.updates, there.grok) || behindOther(there.agents, here.agents) || signedOutSomewhere(there.health);
        };
        // This computer, as the start page and the New project card name it.
        const sideName = (side: AgentEnvironment) => side === "windows" ? thisComputer.name : wslName;
        const liveOnShownSide = session && (!shownSide || (pathSide(session.snapshot.workspacePath) ?? sidesNow.front) === shownSide);
        return <AgentStatusDialog
          page={agentPage}
          agents={onOther ? otherAgents : frontAgents}
          avatars={Object.fromEntries(agentAvatars.map((item) => [item.agent, item.dataUrl]))}
          checking={onOther ? backSide.checking : checkingAgentHealth}
          checkingAgents={onOther ? backSide.checkingAgents : checkingAgents}
          windows={shownSide ? shownSide === "windows" : runningOnWindows}
          onReread={(agent) => void (onOther ? backSide.checkHealth([agent]) : checkAgentHealth([agent]))}
          liveSession={session && liveOnShownSide && session.agent.id === "claude" && session.snapshot.transport === "native" ? {
            agent: session.agent.id,
            id: session.snapshot.sessionId,
            connected: connection === "connected" && liveSessionIds.has(session.snapshot.sessionId),
          } : undefined}
          connected={onOther ? backSide.live : connection === "connected"}
          grokUpdate={onOther ? backSide.grokUpdate : grokUpdate}
          health={onOther ? otherHealth : visibleAgentHealth}
          onAction={(agent, action) => openAgentAuth(agent, action, onOther ? backSide.serviceId : undefined)}
          onCheck={() => void (onOther ? backSide.checkHealth(otherAgents.map((agent) => agent.id)) : checkAgentHealth())}
          onInstall={() => setAgentPage("updates")}
          onClose={() => setAgentPage(undefined)}
          presentations={agentPresentation}
          updates={onOther ? backSide.updates : agentUpdates}
          {...(onOther ? { rpc: backSide.rpc } : {})}
          sides={shownSide && backSide.side && sidesNow.front ? {
            current: shownSide,
            options: (["wsl", "windows"] as const).filter((side) => side === sidesNow.front || side === backSide.side).map((side) => ({ side, name: sideName(side), attention: attention(side) })),
            onChoose: chooseAgentPageSide,
          } : undefined}
        />;
      })()}

      {fanoutOpen && durableState && <FanoutDialog activity={interactionActivity} liveSessionIds={liveSessionIds} onAlign={(sessionIds) => void alignFanoutSessions(sessionIds)} onClose={() => setFanoutOpen(false)} onSent={() => setPrompt("")} prepare={ensureLive} prompt={prompt} sessions={durableState.sessions} />}
      {reviewRequestDialog()}
      {rewindDialog()}
      {museHealthFor && <MuseHealthDialog key={museHealthFor} onClose={() => setMuseHealthFor(undefined)} sessionId={museHealthFor} />}
      {museFeedbackFor && <MuseFeedbackDialog initialNote={museFeedbackFor.note} key={museFeedbackFor.sessionId} onClose={() => setMuseFeedbackFor(undefined)} sessionId={museFeedbackFor.sessionId} />}
      {grokFeedbackFor && <GrokFeedbackDialog initialText={grokFeedbackFor.text} key={grokFeedbackFor.sessionId} onClose={() => setGrokFeedbackFor(undefined)} sessionId={grokFeedbackFor.sessionId} />}
      {configImportFor && <ConfigImportDialog agent={configImportFor.agent} agentName={IMPORT_AGENT_NAMES[configImportFor.agent]}
        initialSource={configImportFor.source} key={configImportFor.sessionId} onClose={() => setConfigImportFor(undefined)} sessionId={configImportFor.sessionId} />}
      {codexTrustAsk && <CodexTrustDialog request={codexTrustAsk} onClose={() => setCodexTrustAsk(undefined)} onAnswer={(decision) => {
        const ask = codexTrustAsk;
        setCodexTrustAsk(undefined);
        void createSession(ask.prompt, ask.acknowledged, { workspacePath: ask.workspacePath, projectPaths: ask.projectPaths, decision });
      }} />}
      {directoryAsk && <DirectoryProjectDialog path={directoryAsk.path} onClose={() => setDirectoryAsk(undefined)}
        onConfirm={() => moveConversation(directoryAsk.sessionId, directoryAsk.path, true)} />}
      {batchAsked && <ClaudeBatchConfirm onCancel={() => setBatchAsked(undefined)}
        onRun={() => { const { steer } = batchAsked; setBatchAsked(undefined); batchAnswered.current = true; void submitComposer(steer); }} />}
      {editingPreset !== undefined && <PresetEditor index={editingPreset} key={editingPreset} onClose={() => setEditingPreset(undefined)}
        onDelete={() => keepPreset(editingPreset, null)} onSave={(slot) => keepPreset(editingPreset, slot)} slot={promptSlots[editingPreset]}
        // An empty slot starts from the last message sent here: the box holds `/presets`.
        start={[...conversationTurns].reverse().find((item) => !item.origin && item.prompt.trim() && !item.prompt.startsWith("/"))?.prompt ?? ""} />}
      {memoriesFor && memoriesFor === session?.snapshot.sessionId && <MemoriesDialog onClose={() => setMemoriesFor(undefined)} sessionId={memoriesFor} />}
      {memoryFor && <SessionMemoryDialog agentName={memoryFor.agentName} onClose={() => setMemoryFor(undefined)} sessionId={memoryFor.sessionId} />}
      {experimentalFor && experimentalFor === session?.snapshot.sessionId && <ExperimentalFeaturesDialog onClose={() => setExperimentalFor(undefined)} sessionId={experimentalFor} />}
      {privacyFor && privacyFor === session?.snapshot.sessionId && <PrivacyDialog onClose={() => setPrivacyFor(undefined)} sessionId={privacyFor} />}
      {agentSettingsFor && agentSettingsFor === session?.snapshot.sessionId && (session.agent.id === "claude"
        ? <ClaudeSettingsDialog initialQuery={agentSettingsQuery} onClose={() => setAgentSettingsFor(undefined)} sessionId={agentSettingsFor} />
        : session.agent.id === "antigravity"
          ? <AntigravitySettingsDialog agentName={session.agent.name} onClose={() => setAgentSettingsFor(undefined)} sessionId={agentSettingsFor} />
          : session.agent.id === "grok"
            ? <GrokSettingsDialog onClose={() => setAgentSettingsFor(undefined)} sessionId={agentSettingsFor} />
          : <AgentOwnSettingsDialog agentName={session.agent.name} onClose={() => setAgentSettingsFor(undefined)} onRead={(settings) => readMuseSettings(agentSettingsFor, settings)} sessionId={agentSettingsFor} />)}
      {importFor && importFor === session?.snapshot.sessionId && <ImportSetupDialog onClose={() => setImportFor(undefined)} sessionId={importFor} />}
      {permissionsFor && permissionsFor === session?.snapshot.sessionId && <PermissionRulesDialog agent={session.agent.id} agentName={session.agent.name} distro={distro} initialFolder={permissionsStart.folder} initialTab={permissionsStart.tab} onClose={() => setPermissionsFor(undefined)} sessionId={permissionsFor} workspacePath={session.snapshot.workspacePath} />}
      {rulesFromSettings && <PermissionRulesDialog agent={rulesFromSettings.agent} agentName={displayAgents.find((each) => each.id === rulesFromSettings.agent)?.name ?? AGENT_PRODUCT_NAMES[rulesFromSettings.agent]}
        distro={distro} onClose={() => setRulesFromSettings(undefined)} workspacePath={rulesFromSettings.workspacePath} />}
      {agentPageDialog()}
      {memoryFilesFor && memoryFilesFor === session?.snapshot.sessionId && <MemoryFilesDialog agentId={session.agent.id} agentName={session.agent.name} onClose={() => setMemoryFilesFor(undefined)} sessionId={memoryFilesFor} />}
      {clearingBrowsingData && <ClearBrowsingDataDialog onCancel={() => setClearingBrowsingData(false)} onConfirm={async () => {
        try {
          await invokeHost("webPagesClearData", undefined);
          setClearingBrowsingData(false);
        } catch (cause) {
          reportError(cause);
        }
      }} />}
      {newProjectSide && <NewProjectDialog initialSide={newProjectSide} onClose={() => setNewProjectSide(undefined)} onCreate={createProject} sides={projectSideChoices}
        listFolders={(environment, path) => callAgentd<ListFoldersResponse>("folder.list", path ? { path } : {}, serviceIdOfSide(environment))}
        onConnectSide={connectSide} pickWindowsFolder={() => pickWorkspacePath(undefined, "windows", true)} wslDistro={distro.trim() || environmentSetting?.wslDistro} />}
      {projectEditing && projectAt(projectEditing) && <ProjectDialog distro={distro} key={projectEditing} onClose={() => setProjectEditing(undefined)} project={projectAt(projectEditing)!}
        onPurgeClaude={agents.some((agent) => agent.id === "claude" && agent.available) ? () => { setProjectEditing(undefined); setClaudePurgeFolder(projectEditing); } : undefined}
        onSaved={(saved) => {
          setDurableState((current) => current ? { ...current, projects: current.projects.map((project) => project.workspaceRoot === saved.workspaceRoot ? saved : project) } : current);
          setProjectEditing(undefined);
        }} />}
      {claudePurgeFolder && <ClaudePurgeDialog onClose={() => setClaudePurgeFolder(undefined)} workspacePath={claudePurgeFolder}
        onOpenConversation={(sessionId) => { const saved = durableState?.sessions.find((item) => item.sessionId === sessionId); if (saved) void openSavedSession(saved); }}
        onPurged={(sessionIds) => void claudePurged(sessionIds)} />}
      {projectRemoval && <RemoveProjectDialog conversations={projectConversations(projectRemoval).length} name={projectName(projectRemoval)} path={projectRemoval}
        onCancel={() => setProjectRemoval(undefined)} onConfirm={() => removeProjectWithConversations(projectRemoval)}
        running={projectConversations(projectRemoval).filter((item) => liveSessionActivity[item.sessionId] === "running").length} />}
      {sequentialOpen && durableState && <SequentialWorkflowDialog defaultSessionId={session?.snapshot.sessionId} sessionLabel={workflowSessionLabel} activity={interactionActivity} liveSessionIds={liveSessionIds} onAlign={() => void alignSequentialRun()} onCancelTurn={cancelSequentialTurn} onClose={() => setSequentialOpen(false)} onRunChange={persistSequentialRun} onSendStep={sendSequentialStep} run={sequentialRun} sessions={durableState.sessions} taskPrompt={prompt} />}

      {approval && (
        <div className="dialog-backdrop" role="presentation">
          <div aria-labelledby="approval-title" aria-modal="true" className="approval-dialog" key={approval.request.approvalId} ref={approvalDialogRef} role="alertdialog" tabIndex={-1}>
            <div className="approval-symbol"><Icon name="shield" size={22} /></div>
            <span className="kicker">{uiText.daily.approvalPending} · {approvals.length} {uiText.daily.pending}</span>
            <h2 id="approval-title">{agentApprovalTitle(locale, approvalShown?.title ?? "")}</h2>
            <div className="approval-identity">
              {approvalSession && <AgentAvatar agent={approvalSession.agent} bitmapSrc={avatarFor(agentAvatars, approvalSession.agent)?.dataUrl} label={approvalAgentName} presentation={presentationFor(agentPresentation, approvalSession.agent)} size={34} />}
              <span><strong>{approvalAgentName}</strong><small>{approvalParentId ? `${uiText.side.of(approvalSession?.title || workspaceName(approvalSession?.workspacePath ?? ""))} · ` : ""}{approvalSession?.workspacePath ?? `Session ${approval.request.sessionId.slice(0, 8)}…`}</small></span>
            </div>
            <ApprovalDetailView agentName={approvalAgentName} detail={approvalShown?.detail} onOpenReference={onOpenReference} workspacePath={approvalSession?.workspacePath} />
            {/* A plan to approve (Claude Code's, Grok Build's): Esc and no choice keep planning, as Keep planning does; nothing is refused. */}
            <p>{uiText.daily.approvalBody} {approvalShown?.detail?.feedbackOption ? uiText.approval.escapeKeepsPlanning : uiText.approval.escapeRejects}</p>
            {approvalShown?.detail?.feedbackOption && <label className="approval-feedback" key={approval.request.approvalId}>
              <span>{uiText.approval.feedback}</span>
              <textarea onChange={(event) => setApprovalFeedback(event.target.value)} placeholder={uiText.approval.feedbackPlaceholder} rows={3} value={approvalFeedback} />
            </label>}
            <div className="approval-actions">
              {approval.request.options.map((option, index) => <button className={`button ${index === 0 ? "primary" : "secondary"}`} disabled={respondingApproval !== undefined} key={option.optionId} onClick={() => void answerApproval(option.optionId, option.optionId === approvalShown?.detail?.feedbackOption ? approvalFeedback : undefined)}>{respondingApproval !== undefined ? uiText.daily.responding : approvalOptionLabel(locale, option.label)}</button>)}
              {!approvalShown?.detail?.feedbackOption && <button className="button ghost" disabled={respondingApproval !== undefined} onClick={() => void answerApproval()}>{uiText.workbench.cancel}</button>}
            </div>
          </div>
        </div>
      )}

      {historyOpen && <HistoryDialog frontSide={sidesNow.front} initialSource={historyOpen} sessions={durableState?.sessions ?? []} allAgents={agents}
        agents={historyAgents} pages={nativeHistory.pages} connected={connection === "connected"} offers={history.offers}
        onLoad={nativeHistory.load} onClose={() => setHistoryOpen(undefined)}
        openState={(id) => !liveSessionIds.has(id) ? undefined : liveSessionActivity[id] === "running" || liveSessionActivity[id] === "waiting_approval" ? "working" : "open"}
        onCloseOpen={closeLiveSession}
        onOpenSaved={(saved) => openSavedSession(saved)}
        onArchiveSaved={(saved, archived) => updateSavedSession({ sessionId: saved.sessionId, archived })}
        onDeleteSaved={deleteSavedSession}
        presentations={agentPresentation} avatars={Object.fromEntries(agentAvatars.map((item) => [item.agent, item.dataUrl]))}
        onContinue={async (saved, copied) => {
          setDurableState(await callAgentd<GetDurableStateResponse>("state.snapshot", {}));
          await openSavedSession(saved);
          // Said once it is open, over what opening says: a copy's words go
          // into the copy only, and the original is as it was.
          if (copied) setRecoveryNotice(uiText.nativeHistory.copiedNotice);
        }} />}
      {sessionDialog && (
        <div className="dialog-backdrop" role="presentation" onClick={() => setSessionDialog(undefined)}>
          <div aria-labelledby="session-dialog-title" aria-modal="true" className="approval-dialog" ref={sessionDialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
            <span className="kicker">{sessionDialog.mode === "delete" ? uiText.workbench.deleteSessionKicker : uiText.workbench.renameSessionKicker}</span>
            <h2 id="session-dialog-title">{sessionDialog.mode === "delete" ? uiText.workbench.deleteSessionTitle : uiText.workbench.renameSessionTitle}</h2>
            {sessionDialog.mode === "delete" ? (
              <><p>{uiText.workbench.deleteSessionBody(sessionDialog.title)}</p>{sessionDialog.session.nativeOrigin && <p>{uiText.nativeHistory.nativeRemains}</p>}
                {sessionDialog.session.projectless && (() => {
                  const sharers = (durableState?.sessions ?? []).filter((item) => item.sessionId !== sessionDialog.session.sessionId && item.workspacePath === sessionDialog.session.workspacePath).length;
                  return <p className="session-dialog-folder">{sharers ? uiText.workbench.deleteOwnFolderShared(sharers) : uiText.workbench.deleteOwnFolder(sessionDialog.session.workspacePath)}</p>;
                })()}</>
            ) : (
              <label className="compact-field">
                <span>{uiText.workbench.title}</span>
                <input autoFocus value={sessionDialog.title} onChange={(event) => setSessionDialog({ ...sessionDialog, title: event.target.value })} />
              </label>
            )}
            <div className="approval-actions">
              {sessionDialog.mode === "delete" ? (
                <button className="button danger" onClick={() => { const id = sessionDialog.session.sessionId; setSessionDialog(undefined); void deleteSavedSession(id); }}>{uiText.workbench.deletePermanently}</button>
              ) : (
                <button className="button primary" onClick={() => { void updateSavedSession({ sessionId: sessionDialog.session.sessionId, title: sessionDialog.title.trim() }); setSessionDialog(undefined); }}>{uiText.workbench.save}</button>
              )}
              <button className="button ghost" onClick={() => setSessionDialog(undefined)}>{uiText.common.cancel}</button>
            </div>
          </div>
        </div>
      )}

      {sectionDialog && <SectionNameDialog onClose={() => setSectionDialog(undefined)} section={sectionDialog.section} sections={organize.sections}
        onSave={(name) => {
          const { section, file } = sectionDialog;
          setSectionDialog(undefined);
          if (section) { void organize.renameSection(section.id, name); return; }
          void organize.createSection(name).then((created) => {
            if (created && file?.length) void organize.file(file, { sectionId: created.id }).then((filed) => { if (filed && file.length > 1) organize.clearChoice(); });
          });
        }} />}
      {removingSection && <RemoveSectionDialog count={(durableState?.sessions ?? []).filter((saved) => saved.sectionId === removingSection.id).length}
        onClose={() => setRemovingSection(undefined)} onRemove={() => { const id = removingSection.id; setRemovingSection(undefined); void organize.removeSection(id); }} section={removingSection} />}

      {moveDestination && session && (conversationPlace?.kind === "primary" || conversationPlace?.kind === "worktree") && (
        <SessionMoveDialog agentName={sessionDisplayName ?? session.agent.name} destination={moveDestination} onClose={() => setMoveDestination(undefined)}
          onMoved={(operation) => void finishMove(operation)} place={conversationPlace} sessionId={session.snapshot.sessionId} sessions={durableState?.sessions ?? []} />
      )}

      {worktreeDialogOpen && (
        <WorktreeDialog
          onClose={() => { setWorktreeDialogOpen(false); setPlaceRefresh((count) => count + 1); }}
          onSelect={setWorkspacePath}
          sessions={durableState?.sessions ?? []}
          workspacePath={workspacePath}
        />
      )}

      {recoveryChoice && (
        <div className="dialog-backdrop" role="presentation" onClick={() => { if (!replacingRecovery) dismissRecoveryChoice(); }}>
          <div aria-labelledby="recovery-choice-title" aria-modal="true" className="approval-dialog recovery-choice-dialog" ref={recoveryChoiceDialogRef} role="alertdialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
            <span className="kicker">{uiText.recovery.replaceKicker}</span>
            <h2 id="recovery-choice-title">{uiText.recovery.replaceTitle}</h2>
            <p>{uiText.recovery.replaceBody(presentationFor(agentPresentation, recoveryChoice.session.agent)?.alias.trim() || recoveryChoice.session.agent)}</p>
            <p>{uiText.recovery.replaceConsequence}</p>
            <details className="recovery-choice-detail">
              <summary>{uiText.recovery.replaceDetail}</summary>
              <pre>{recoveryChoice.detail}</pre>
            </details>
            <div className="approval-actions">
              <button className="button primary" disabled={replacingRecovery} onClick={() => void confirmRecoveryReplacement()}>{uiText.recovery.replaceConfirm}</button>
              <button className="button ghost" disabled={replacingRecovery} onClick={dismissRecoveryChoice}>{uiText.common.cancel}</button>
            </div>
          </div>
        </div>
      )}

      {toolLimitsOpen && <ToolLimitsDialog agent={toolLimitsOpen} agentName={displayAgents.find((each) => each.id === toolLimitsOpen)?.name ?? AGENT_PRODUCT_NAMES[toolLimitsOpen]}
        claudeTools={claudeTools} claudeToolsUnmeasured={!claudeBuiltins?.tools.length}
        initial={selectedToolLimits[toolLimitsOpen]} key={toolLimitsOpen} modeName={launchModeName} sandboxed={startSandboxed}
        onClose={() => setToolLimitsOpen(undefined)} onUse={(limits) => { setSelectedToolLimits((current) => ({ ...current, [toolLimitsOpen]: limits })); setToolLimitsOpen(undefined); }} />}
      {appendPromptOpen && <AppendPromptDialog agent={appendPromptOpen} agentName={displayAgents.find((each) => each.id === appendPromptOpen)?.name ?? AGENT_PRODUCT_NAMES[appendPromptOpen]} initial={selectedAppendPrompts[appendPromptOpen]}
        onClose={() => setAppendPromptOpen(undefined)} onUse={(prompt) => { setSelectedAppendPrompts((current) => ({ ...current, [appendPromptOpen]: prompt })); setAppendPromptOpen(undefined); }} />}
      {dangerousConfig && (
        <div className="dialog-backdrop" role="presentation" onClick={() => setDangerousConfig(undefined)}>
          <div aria-labelledby="dangerous-config-title" aria-modal="true" className="approval-dialog dangerous-config-dialog" ref={dangerousConfigDialogRef} role="alertdialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
            <div className="approval-symbol"><Icon name="shield" size={22} /></div>
            <span className="kicker">{uiText.workbench.bypassKicker}</span>
            <h2 id="dangerous-config-title">{uiText.workbench.bypassTitle}</h2>
            {/* Which Agent and which mode, because the warning above it is now
                written for the boundary rather than for one vendor -- Codex's
                agent-full-access and Antigravity's yolo reach this same
                dialog. */}
            <p className="dangerous-config-mode">{uiText.workbench.bypassMode(dangerousConfig.launch ? (selectedAgentDescriptor?.name ?? selectedAgent) : (sessionDisplayName ?? session?.agent.name ?? selectedAgent), String(dangerousConfig.value))}</p>
            {dangerousConfig.launch?.standing && <p>{uiText.workbench.bypassStanding(selectedAgentDescriptor?.name ?? selectedAgent)}</p>}
            <p>{uiText.workbench.bypassBody}</p>
            <label className="dangerous-config-ack"><input checked={dangerousConfigAcknowledged} onChange={(event) => setDangerousConfigAcknowledged(event.target.checked)} type="checkbox" /><span>{uiText.workbench.bypassAcknowledge}</span></label>
            <div className="approval-actions">
              <button className="button danger" disabled={!dangerousConfigAcknowledged} onClick={() => void confirmDangerousConfig()}>{uiText.workbench.bypassEnable}</button>
              <button className="button ghost" onClick={() => setDangerousConfig(undefined)}>{uiText.workbench.cancel}</button>
            </div>
          </div>
        </div>
      )}

      {userInputs.queue[0] && !approvals[0] && !authTerminal && <UserInputDialog key={userInputs.queue[0].request.inputId} request={userInputs.queue[0].request} agent={durableState?.sessions.find((s) => s.sessionId === userInputs.queue[0].request.sessionId)?.agent} agentName={(() => { const saved = durableState?.sessions.find((s) => s.sessionId === userInputs.queue[0].request.sessionId); return displayAgents.find((a) => a.id === saved?.agent)?.name ?? "Agent"; })()} sending={userInputs.sending} failed={userInputs.failed} onAnswer={(answer) => void userInputs.answer(answer)} />}

      {authTerminal && (
        <div className="dialog-backdrop" role="presentation">
          <div aria-labelledby="agent-auth-title" aria-modal="true" className="auth-terminal-dialog" ref={authTerminalDialogRef} role="dialog" tabIndex={-1}>
            <div className="new-session-dialog-heading">
              <div>
                <span className="kicker">{uiText.account.nativeTitle}</span>
                <h2 id="agent-auth-title">{authTerminal.action.label} · {authTerminal.name}</h2>
              </div>
              <button aria-label={uiText.account.close} className="dialog-close" onClick={closeAgentAuth} title={uiText.account.close} type="button"><Icon name="close" size={14} /></button>
            </div>
            <p>{authTerminal.action.description}</p>
            <div className="auth-terminal-notice">{uiText.account.notice}</div>
            <div className="auth-terminal-surface">
              <Suspense fallback={<div className="file-state">{uiText.account.loading}</div>}>
                <TerminalView active auth={{ agent: authTerminal.agent, action: authTerminal.action.id, ...(authTerminal.serviceId ? { serviceId: authTerminal.serviceId } : {}) }} fontFamily={appearance.terminalFontFamily} fontSize={appearance.terminalFontSize} onError={reportError} onExit={(exit) => { setAuthTerminal((current) => current ? { ...current, exited: true, exitCode: exit.exitCode } : current); void (authTerminal.serviceId ? backSide.checkHealth([authTerminal.agent]) : checkAgentHealth([authTerminal.agent])); }} theme={resolvedTheme} />
              </Suspense>
            </div>
            <div className="approval-actions">
              <span className="auth-terminal-result">{authTerminal.exited ? uiText.account.exited : uiText.account.complete}</span>
              <button className="button primary" onClick={closeAgentAuth} type="button">{authTerminal.exited ? uiText.account.done : uiText.account.closeTerminal}</button>
            </div>
          </div>
        </div>
      )}

      {(error || deletionWarnings.length > 0) && <div className="toasts">
        {deletionWarnings.length > 0 && (
          <div className="notice-toast" role="status">
            <span><strong>{uiText.workbench.deletedWithWarnings}</strong>{deletionWarnings.map((warning) => <span key={warning}>{serviceMessage(locale, warning)}</span>)}</span>
            <button aria-label={uiText.workbench.dismissNotice} className="icon-button small" onClick={() => setDeletionWarnings([])}><Icon name="close" size={15} /></button>
          </div>
        )}
        {error && (
          <div className="error-toast" role="alert">
            {/* Muse Code's refusal of a WSL folder on Windows in plain words,
                however it was reached: reopened, or switched to Full access. */}
            <span><strong>{uiText.workbench.error}</strong>{classifyAgentError(error).issue === "museWslTrust"
              ? `${uiText.agentErrors.museWslTrust.title}${locale === "en" ? ". " : "。"}${uiText.agentErrors.museWslTrust.action}`
              : serviceMessage(locale, error)}</span>
            <button aria-label={uiText.workbench.dismissError} className="icon-button small" onClick={() => setError(undefined)}><Icon name="close" size={15} /></button>
          </div>
        )}
      </div>}
    </main>
    </LinkOpener.Provider>
    </TranscriptViewContext.Provider>
    </LocaleProvider>
  );
}

export default App;
