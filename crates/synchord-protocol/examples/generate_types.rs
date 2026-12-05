use std::path::PathBuf;

use synchord_protocol::{
    AddProjectParams, AddProjectResponse, AgentAuthAction, AgentAuthActionId, AgentAuthState,
    AgentBrowserEndpoint, AgentCapability, AgentDescriptor, AgentHealth, AgentKind,
    AgentQuotaWindow, AgentUsageStats, AgentdInitializeParams, AgentdInitializeResponse,
    ApprovalDismissNotification, ApprovalRequest, ApprovalResponse, AttachmentSummary,
    AutoMemoryState, BrowserOperation, BrowserToolRequest, CancelTurnParams, CancelTurnResponse,
    ChangeAdditionalDirectoryParams, ChangePermissionRuleParams, ChangeSessionDirectoryParams,
    CheckAgentsHealthParams, CheckAgentsHealthResponse, CloseSessionParams, CloseSessionResponse,
    CloseTerminalParams, CloseTerminalResponse, CloseWorkspaceTerminalsParams,
    CloseWorkspaceTerminalsResponse, ConfigurePluginParams, CreateManagedWorktreeParams,
    CreateManagedWorktreeResponse, CreateSessionParams, CreateSessionResponse,
    DeleteMemoryNoteParams, DeleteSessionParams, DeleteSessionResponse, DesktopToolContext,
    DesktopToolGrant, DesktopToolGrantKind, DesktopToolPrepared, DesktopToolResult, DurableProject,
    DurableSession, EditQueuedPromptParams, EnqueuePromptParams, FolderEntry,
    GetDurableStateParams, GetDurableStateResponse, GetGitHistoryParams, GetGitHistoryResponse,
    GetGitStatusParams, GetGitStatusResponse, GetTurnFileAttributionParams,
    GetTurnFileAttributionResponse, GitBranchSummary, GitChangeKind, GitCommitSummary, GitDiffHunk,
    GitDiffLayer, GitFileChange, GitMutationKind, InspectWorkspacePathsParams,
    InspectWorkspacePathsResponse, IntegrateManagedWorktreeParams,
    IntegrateManagedWorktreeResponse, ListAgentsParams, ListAgentsResponse, ListFoldersParams,
    ListFoldersResponse, ListManagedWorktreesParams, ListManagedWorktreesResponse,
    ListWorkspaceDirectoryParams, ListWorkspaceDirectoryResponse, ManagedWorktree, MemoryEntry,
    MemoryFile, MemoryFileContent, MemoryFileKind, MoveQueuedPromptParams, MutateGitHunkParams,
    MutateGitParams, MutateGitResponse, OpenSessionParams, OpenTerminalParams,
    OpenTerminalResponse, PermissionBehavior, PermissionRuleFile, PermissionRuleScope,
    PermissionRules, PingParams, PingResponse, PlanManagedWorktreeIntegrationParams,
    PlanManagedWorktreeIntegrationResponse, PluginCommandKind, PluginInstallCommand, PluginOption,
    PluginOptionKind, PluginOptions, PromptQueueResponse, QueueMove, QueuedPrompt, QueuedPromptId,
    ReadGitDiffParams, ReadGitDiffResponse, ReadMemoryFileParams, ReadPermissionRulesParams,
    ReadPluginOptionsParams, ReadSessionEventsParams, ReadSessionEventsResponse,
    ReadUsageStatsParams, ReadUsageStatsResponse, ReadWorkspaceFileParams,
    ReadWorkspaceFileResponse, ReadWorkspaceImageParams, ReadWorkspaceImageResponse,
    RemoveManagedWorktreeParams, RemoveManagedWorktreeResponse, RemoveProjectParams,
    RemoveProjectResponse, ResizeTerminalParams, ResizeTerminalResponse,
    SearchWorkspaceFilesParams, SearchWorkspaceFilesResponse, SessionCommand, SessionCommandAction,
    SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption, SessionConfigValue,
    SessionDirectories, SessionDirectoriesParams, SessionEventNotification, SessionMemoryFiles,
    SessionMemoryFilesParams, SessionSnapshot, SetAutoMemoryParams, SetSessionConfigOptionParams,
    SetSessionConfigOptionResponse, ShutdownResponse, SnapshotParams, StartAgentAuthParams,
    StartAgentAuthResponse, StartNextQueuedPromptParams, StartNextQueuedPromptResponse,
    StartTurnParams, StartTurnResponse, SteerQueuedPromptParams, SteerTurnParams,
    SteerTurnResponse, SuggestWorkspaceFilesParams, SuggestWorkspaceFilesResponse,
    SwitchWorkspaceBranchParams, SwitchWorkspaceBranchResponse, TerminalExitNotification,
    TerminalOutputNotification, TerminalOwner, TerminalProfile, TurnAttachment,
    TurnFileAttributionScope, TurnFileChange, UnqueuePromptParams, UpdateDurableSessionParams,
    UpdateUserSettingsParams, UpdateUserSettingsResponse, UsageByModel, UsageCounts, UsageDay,
    UsageDayModel, UsageGap, UsageHour, UsageSessionDay, UsageSource, UserSettings,
    WindowsOperation, WindowsToolRequest, WorkspaceEntry, WorkspaceEntryKind, WorkspacePathState,
    WorkspacePathStatus, WorktreeId, WriteMemoryFileParams, WriteTerminalParams,
    WriteTerminalResponse,
};
use synchord_protocol::{AgentUsageToday, ReadUsageTodayResponse};
use ts_rs::{Config, TS};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop/src/generated");
    if output.exists() {
        std::fs::remove_dir_all(&output)?;
    }
    std::fs::create_dir_all(&output)?;
    let output = output.canonicalize()?;
    let config = Config::default()
        .with_out_dir(&output)
        .with_large_int("number");

    synchord_protocol::ExportSessionParams::export_all(&config)?;
    synchord_protocol::ExportSessionResponse::export_all(&config)?;
    synchord_protocol::ServiceIdentity::export_all(&config)?;
    synchord_protocol::ProjectEnvironment::export_all(&config)?;
    synchord_protocol::RpcMessage::export_all(&config)?;

    synchord_protocol::PreviewSessionMoveParams::export_all(&config)?;
    synchord_protocol::SessionMovePreview::export_all(&config)?;
    synchord_protocol::MoveSessionParams::export_all(&config)?;
    synchord_protocol::SessionMoveOperation::export_all(&config)?;
    synchord_protocol::RecoverSessionMoveParams::export_all(&config)?;
    synchord_protocol::ReleaseSessionMoveParams::export_all(&config)?;
    synchord_protocol::PreviewWorktreeArchiveParams::export_all(&config)?;
    synchord_protocol::WorktreeArchivePreview::export_all(&config)?;
    synchord_protocol::ArchiveWorktreeParams::export_all(&config)?;
    synchord_protocol::WorktreeArchiveInfo::export_all(&config)?;
    synchord_protocol::RestoreWorktreeParams::export_all(&config)?;
    synchord_protocol::WorktreeArchiveResult::export_all(&config)?;
    synchord_protocol::SearchConversationParams::export_all(&config)?;
    synchord_protocol::ListFeedbackParams::export_all(&config)?;
    synchord_protocol::CreateScheduledTaskParams::export_all(&config)?;
    synchord_protocol::UpdateScheduledTaskParams::export_all(&config)?;
    synchord_protocol::ScheduledTaskParams::export_all(&config)?;
    synchord_protocol::ControlScheduledTaskParams::export_all(&config)?;
    synchord_protocol::RunScheduledTaskParams::export_all(&config)?;
    synchord_protocol::StopScheduledTaskParams::export_all(&config)?;
    synchord_protocol::ListScheduledTasksParams::export_all(&config)?;
    synchord_protocol::ListScheduledRunsParams::export_all(&config)?;
    synchord_protocol::ScheduledTaskResponse::export_all(&config)?;
    synchord_protocol::ListScheduledTasksResponse::export_all(&config)?;
    synchord_protocol::ListScheduledRunsResponse::export_all(&config)?;
    synchord_protocol::ScheduledTaskChangedNotification::export_all(&config)?;
    synchord_protocol::ScheduledTaskAttentionNotification::export_all(&config)?;
    synchord_protocol::ScheduledTaskErrorNotification::export_all(&config)?;
    synchord_protocol::AddFeedbackParams::export_all(&config)?;
    synchord_protocol::EditFeedbackParams::export_all(&config)?;
    synchord_protocol::RemoveFeedbackParams::export_all(&config)?;
    synchord_protocol::SendFeedbackParams::export_all(&config)?;
    synchord_protocol::FeedbackResponse::export_all(&config)?;
    synchord_protocol::PreviewFeedbackResponse::export_all(&config)?;
    synchord_protocol::SearchConversationResponse::export_all(&config)?;
    synchord_protocol::ReadSearchWindowParams::export_all(&config)?;
    synchord_protocol::ReadSearchWindowResponse::export_all(&config)?;
    synchord_protocol::ReadQueuedAttachmentsParams::export_all(&config)?;
    synchord_protocol::ReadQueuedAttachmentsResponse::export_all(&config)?;
    synchord_protocol::CreateCompetitionParams::export_all(&config)?;
    synchord_protocol::RunParams::export_all(&config)?;
    synchord_protocol::ListRunsParams::export_all(&config)?;
    synchord_protocol::StopRunParams::export_all(&config)?;
    synchord_protocol::AdoptRunParams::export_all(&config)?;
    synchord_protocol::GatherRunParams::export_all(&config)?;
    synchord_protocol::RunResponse::export_all(&config)?;
    synchord_protocol::DeleteRunRemainingKind::export_all(&config)?;
    synchord_protocol::DeleteRunRemaining::export_all(&config)?;
    synchord_protocol::DeleteRunResponse::export_all(&config)?;
    synchord_protocol::ListRunsResponse::export_all(&config)?;
    synchord_protocol::RunChangedNotification::export_all(&config)?;
    synchord_protocol::RunInvalidatedNotification::export_all(&config)?;
    synchord_protocol::RunDeletedNotification::export_all(&config)?;
    synchord_protocol::RunCapabilities::export_all(&config)?;
    synchord_protocol::CreateReviewLoopParams::export_all(&config)?;
    synchord_protocol::CreateDiscussionParams::export_all(&config)?;
    synchord_protocol::SpeakDiscussionParams::export_all(&config)?;

    synchord_protocol::ListSessionsParams::export_all(&config)?;
    synchord_protocol::ListSessionsResponse::export_all(&config)?;
    synchord_protocol::InspectSessionParams::export_all(&config)?;
    synchord_protocol::InspectSessionResponse::export_all(&config)?;

    synchord_protocol::SessionSkills::export_all(&config)?;
    synchord_protocol::OpenSideConversationParams::export_all(&config)?;
    synchord_protocol::CurrentSideConversationParams::export_all(&config)?;
    synchord_protocol::CurrentSideConversationResponse::export_all(&config)?;
    synchord_protocol::ReadSideConversationParams::export_all(&config)?;
    synchord_protocol::StartSideTurnParams::export_all(&config)?;
    synchord_protocol::CancelSideTurnParams::export_all(&config)?;
    synchord_protocol::CloseSideConversationParams::export_all(&config)?;
    synchord_protocol::SideConversationResponse::export_all(&config)?;
    synchord_protocol::SideConversationEventNotification::export_all(&config)?;
    synchord_protocol::SessionPlanDecisionErrorData::export_all(&config)?;
    synchord_protocol::SideConversationRetention::export_all(&config)?;
    synchord_protocol::ListSavedSideConversationsParams::export_all(&config)?;
    synchord_protocol::ListSavedSideConversationsResponse::export_all(&config)?;
    synchord_protocol::DecideSessionPlanParams::export_all(&config)?;
    synchord_protocol::DecideSessionPlanResponse::export_all(&config)?;
    synchord_protocol::ReadSessionMemoryParams::export_all(&config)?;
    synchord_protocol::ReadSessionMemoryResponse::export_all(&config)?;
    synchord_protocol::SessionMemoriesParams::export_all(&config)?;
    synchord_protocol::SessionExperimentalFeaturesParams::export_all(&config)?;
    synchord_protocol::SessionExperimentalFeaturesResponse::export_all(&config)?;
    synchord_protocol::SetExperimentalFeaturesParams::export_all(&config)?;
    synchord_protocol::SessionPrivacyParams::export_all(&config)?;
    synchord_protocol::SessionPrivacy::export_all(&config)?;
    synchord_protocol::SetSessionPrivacyParams::export_all(&config)?;
    synchord_protocol::SessionAgentSettingsParams::export_all(&config)?;
    synchord_protocol::SessionAgentSettings::export_all(&config)?;
    synchord_protocol::SetSessionAgentSettingsParams::export_all(&config)?;
    synchord_protocol::MuseSettingKey::export_all(&config)?;
    synchord_protocol::SetMuseSettingParams::export_all(&config)?;
    synchord_protocol::ClaudeSettingsParams::export_all(&config)?;
    synchord_protocol::ClaudeSettings::export_all(&config)?;
    synchord_protocol::SetClaudeSettingParams::export_all(&config)?;
    synchord_protocol::ClaudeSettingsWrite::export_all(&config)?;
    synchord_protocol::AgentSettingsParams::export_all(&config)?;
    synchord_protocol::AgentSettingField::export_all(&config)?;
    synchord_protocol::AgentSettingKey::export_all(&config)?;
    synchord_protocol::AgentSettingSource::export_all(&config)?;
    synchord_protocol::AgentCreditsBalance::export_all(&config)?;
    synchord_protocol::AgentSettings::export_all(&config)?;
    synchord_protocol::SetAgentSettingParams::export_all(&config)?;
    synchord_protocol::AgentSettingsWrite::export_all(&config)?;
    synchord_protocol::AgentClaudeSettingsParams::export_all(&config)?;
    synchord_protocol::SetAgentClaudeSettingParams::export_all(&config)?;
    synchord_protocol::AgentGrokSettingsParams::export_all(&config)?;
    synchord_protocol::SetAgentGrokSettingParams::export_all(&config)?;
    synchord_protocol::SetAgentMuseSettingParams::export_all(&config)?;
    synchord_protocol::SetAgentMuseContributorModeParams::export_all(&config)?;
    synchord_protocol::AgentMemoryFilesParams::export_all(&config)?;
    synchord_protocol::AgentMemoryFiles::export_all(&config)?;
    synchord_protocol::ReadAgentMemoryFileParams::export_all(&config)?;
    synchord_protocol::WriteAgentMemoryFileParams::export_all(&config)?;
    synchord_protocol::SetAgentAutoMemoryParams::export_all(&config)?;
    synchord_protocol::AgentExperimentalFeaturesParams::export_all(&config)?;
    synchord_protocol::SetAgentExperimentalFeaturesParams::export_all(&config)?;
    synchord_protocol::AgentMemoriesParams::export_all(&config)?;
    synchord_protocol::UpdateAgentMemoriesParams::export_all(&config)?;
    synchord_protocol::ResetAgentMemoriesParams::export_all(&config)?;
    synchord_protocol::AgentPrivacyParams::export_all(&config)?;
    synchord_protocol::SetAgentPrivacyParams::export_all(&config)?;
    synchord_protocol::AgentClaudeImportParams::export_all(&config)?;
    synchord_protocol::RunAgentClaudeImportParams::export_all(&config)?;
    synchord_protocol::AgentImportParams::export_all(&config)?;
    synchord_protocol::RunAgentImportParams::export_all(&config)?;
    synchord_protocol::RunAgentGrokImportParams::export_all(&config)?;
    synchord_protocol::AgentMuseImportParams::export_all(&config)?;
    synchord_protocol::RunAgentMuseImportParams::export_all(&config)?;
    synchord_protocol::AgentMuseMaintenanceParams::export_all(&config)?;
    synchord_protocol::AgentMuseMaintenance::export_all(&config)?;
    synchord_protocol::AgentCommandsParams::export_all(&config)?;
    synchord_protocol::AgentCommands::export_all(&config)?;
    synchord_protocol::GrokSettingsParams::export_all(&config)?;
    synchord_protocol::GrokSettings::export_all(&config)?;
    synchord_protocol::SetGrokSettingParams::export_all(&config)?;
    synchord_protocol::GrokSettingsWrite::export_all(&config)?;
    synchord_protocol::GrokMaintenanceParams::export_all(&config)?;
    synchord_protocol::GrokMaintenance::export_all(&config)?;
    synchord_protocol::GrokDoctorFinding::export_all(&config)?;
    synchord_protocol::GrokFindingRemediation::export_all(&config)?;
    synchord_protocol::GrokInspectSummary::export_all(&config)?;
    synchord_protocol::GrokCompatCell::export_all(&config)?;
    synchord_protocol::GrokDiskSummary::export_all(&config)?;
    synchord_protocol::GrokDiskDir::export_all(&config)?;
    synchord_protocol::GrokMaintenanceAction::export_all(&config)?;
    synchord_protocol::ApplyGrokMaintenanceParams::export_all(&config)?;
    synchord_protocol::GrokMaintenanceApply::export_all(&config)?;
    synchord_protocol::GrokImportParams::export_all(&config)?;
    synchord_protocol::GrokImportPreview::export_all(&config)?;
    synchord_protocol::GrokImportItem::export_all(&config)?;
    synchord_protocol::RunGrokImportParams::export_all(&config)?;
    synchord_protocol::GrokImportRun::export_all(&config)?;
    synchord_protocol::MuseImportParams::export_all(&config)?;
    synchord_protocol::MuseImportPreview::export_all(&config)?;
    synchord_protocol::MuseImportItem::export_all(&config)?;
    synchord_protocol::RunMuseImportParams::export_all(&config)?;
    synchord_protocol::MuseImportRun::export_all(&config)?;
    synchord_protocol::MuseImportSource::export_all(&config)?;
    synchord_protocol::GrokFeedbackParams::export_all(&config)?;
    synchord_protocol::GrokFeedbackPreview::export_all(&config)?;
    synchord_protocol::SubmitGrokFeedbackParams::export_all(&config)?;
    synchord_protocol::GrokFeedbackResult::export_all(&config)?;
    synchord_protocol::MuseFeedbackParams::export_all(&config)?;
    synchord_protocol::MuseFeedbackPreview::export_all(&config)?;
    synchord_protocol::SubmitMuseFeedbackParams::export_all(&config)?;
    synchord_protocol::MuseFeedbackResult::export_all(&config)?;
    synchord_protocol::MuseFeedbackClassification::export_all(&config)?;
    synchord_protocol::MuseMaintenanceParams::export_all(&config)?;
    synchord_protocol::MuseMaintenance::export_all(&config)?;
    synchord_protocol::MuseConfigStatus::export_all(&config)?;
    synchord_protocol::MuseConfigSource::export_all(&config)?;
    synchord_protocol::MuseModelProfile::export_all(&config)?;
    synchord_protocol::ClaudeImportParams::export_all(&config)?;
    synchord_protocol::ClaudeImportPreview::export_all(&config)?;
    synchord_protocol::RunClaudeImportParams::export_all(&config)?;
    synchord_protocol::ClaudeImportRun::export_all(&config)?;
    synchord_protocol::ClaudePurgeParams::export_all(&config)?;
    synchord_protocol::ClaudePurgePreview::export_all(&config)?;
    synchord_protocol::ClaudePurgeConversation::export_all(&config)?;
    synchord_protocol::RunClaudePurgeParams::export_all(&config)?;
    synchord_protocol::ClaudePurgeRun::export_all(&config)?;
    synchord_protocol::ClaudeInsightsReport::export_all(&config)?;
    synchord_protocol::SessionImportParams::export_all(&config)?;
    synchord_protocol::SessionImportItemsResponse::export_all(&config)?;
    synchord_protocol::RunImportParams::export_all(&config)?;
    synchord_protocol::RunImportResponse::export_all(&config)?;
    synchord_protocol::SessionMemoriesResponse::export_all(&config)?;
    synchord_protocol::UpdateSessionMemoriesParams::export_all(&config)?;
    synchord_protocol::UpdateSessionMemoriesResponse::export_all(&config)?;
    synchord_protocol::ResetSessionMemoriesParams::export_all(&config)?;
    synchord_protocol::ResetSessionMemoriesResponse::export_all(&config)?;
    synchord_protocol::ListSubagentsParams::export_all(&config)?;
    synchord_protocol::ListSubagentsResponse::export_all(&config)?;
    synchord_protocol::ReadSubagentParams::export_all(&config)?;
    synchord_protocol::ReadSubagentResponse::export_all(&config)?;
    synchord_protocol::ReadToolImageParams::export_all(&config)?;
    synchord_protocol::ReadAgentExtensionsParams::export_all(&config)?;
    synchord_protocol::AgentExtensions::export_all(&config)?;
    synchord_protocol::ApplyExtensionActionParams::export_all(&config)?;
    synchord_protocol::ApplyExtensionActionResponse::export_all(&config)?;
    synchord_protocol::ExtensionSignInNotification::export_all(&config)?;
    synchord_protocol::AppSignIn::export_all(&config)?;
    synchord_protocol::AddMcpServerParams::export_all(&config)?;
    synchord_protocol::ReadPluginCatalogParams::export_all(&config)?;
    synchord_protocol::PluginCatalog::export_all(&config)?;
    synchord_protocol::InstallPluginParams::export_all(&config)?;
    synchord_protocol::InstallPluginFolderParams::export_all(&config)?;
    synchord_protocol::ImportPluginsParams::export_all(&config)?;
    synchord_protocol::ChangeMarketplaceParams::export_all(&config)?;
    synchord_protocol::ReadToolImageResponse::export_all(&config)?;
    synchord_protocol::GrokUpdateSnapshot::export_all(&config)?;
    synchord_protocol::GrokUpdateParams::export_all(&config)?;
    synchord_protocol::ApplyGrokUpdateParams::export_all(&config)?;

    synchord_protocol::AgentInstallationOffer::export_all(&config)?;
    synchord_protocol::AgentInstallLocation::export_all(&config)?;
    synchord_protocol::AgentUpdateSnapshot::export_all(&config)?;
    synchord_protocol::AgentUpdateParams::export_all(&config)?;
    synchord_protocol::ApplyAgentUpdateParams::export_all(&config)?;
    synchord_protocol::UserInputRequest::export_all(&config)?;
    synchord_protocol::UserInputResponse::export_all(&config)?;
    synchord_protocol::UserInputDismissNotification::export_all(&config)?;
    synchord_protocol::BackgroundToolParams::export_all(&config)?;
    synchord_protocol::AllowDeniedActionParams::export_all(&config)?;
    synchord_protocol::ReadToolOutputParams::export_all(&config)?;
    synchord_protocol::ToolOutputPage::export_all(&config)?;
    synchord_protocol::RewindConversationParams::export_all(&config)?;
    synchord_protocol::RewindConversationResponse::export_all(&config)?;
    synchord_protocol::StopSessionTaskParams::export_all(&config)?;
    synchord_protocol::MessageSessionTaskParams::export_all(&config)?;
    synchord_protocol::PauseSessionTaskParams::export_all(&config)?;
    synchord_protocol::ResumeSessionTaskParams::export_all(&config)?;
    synchord_protocol::RetrySessionTaskParams::export_all(&config)?;
    synchord_protocol::CloseSessionTaskParams::export_all(&config)?;
    synchord_protocol::ListNativeSessionsParams::export_all(&config)?;
    synchord_protocol::NativeHistoryOffer::export_all(&config)?;
    synchord_protocol::ListNativeSessionsResponse::export_all(&config)?;
    synchord_protocol::ReadNativeSessionParams::export_all(&config)?;
    synchord_protocol::DeleteNativeSessionParams::export_all(&config)?;
    synchord_protocol::DeleteNativeSessionResponse::export_all(&config)?;
    synchord_protocol::DeleteNativeSessionsParams::export_all(&config)?;
    synchord_protocol::DeleteNativeSessionsResponse::export_all(&config)?;
    synchord_protocol::ReadNativeSessionResponse::export_all(&config)?;
    synchord_protocol::ImportNativeSessionParams::export_all(&config)?;
    synchord_protocol::ContinueNativeSessionParams::export_all(&config)?;
    synchord_protocol::ImportNativeSessionResponse::export_all(&config)?;
    synchord_protocol::SessionTaskControlResponse::export_all(&config)?;
    synchord_protocol::ReadSessionTaskParams::export_all(&config)?;
    synchord_protocol::SessionTaskOutput::export_all(&config)?;
    synchord_protocol::ReadTeamParams::export_all(&config)?;
    synchord_protocol::ConfigureTeamParams::export_all(&config)?;
    synchord_protocol::StopTeamHeadsParams::export_all(&config)?;
    synchord_protocol::ReadTeamHeadParams::export_all(&config)?;
    synchord_protocol::TeamHeadDetail::export_all(&config)?;
    synchord_protocol::MergeTeamHeadParams::export_all(&config)?;
    synchord_protocol::MergeTeamHeadResponse::export_all(&config)?;
    synchord_protocol::TeamResponse::export_all(&config)?;
    synchord_protocol::StopTeamHeadsResponse::export_all(&config)?;
    synchord_protocol::TeamChangedNotification::export_all(&config)?;
    synchord_protocol::ListReviewsParams::export_all(&config)?;
    synchord_protocol::ListReviewsResponse::export_all(&config)?;
    synchord_protocol::PrepareReviewParams::export_all(&config)?;
    synchord_protocol::PrepareReviewResponse::export_all(&config)?;
    synchord_protocol::RequestReviewParams::export_all(&config)?;
    synchord_protocol::ReviewResponse::export_all(&config)?;
    synchord_protocol::StopReviewParams::export_all(&config)?;
    synchord_protocol::ReadReviewFindingsParams::export_all(&config)?;
    synchord_protocol::ReviewFindings::export_all(&config)?;
    synchord_protocol::ReturnReviewParams::export_all(&config)?;
    synchord_protocol::NextReviewRoundParams::export_all(&config)?;
    synchord_protocol::ReadReviewFreshnessParams::export_all(&config)?;
    synchord_protocol::ReviewStaleness::export_all(&config)?;
    synchord_protocol::ReviewChangedNotification::export_all(&config)?;
    AgentdInitializeResponse::export_all(&config)?;
    AgentKind::export_all(&config)?;
    AgentCapability::export_all(&config)?;
    AgentDescriptor::export_all(&config)?;
    ListAgentsParams::export_all(&config)?;
    ListAgentsResponse::export_all(&config)?;
    AgentAuthState::export_all(&config)?;
    AgentAuthActionId::export_all(&config)?;
    AgentAuthAction::export_all(&config)?;
    AgentHealth::export_all(&config)?;
    synchord_protocol::AgentHealthNotification::export_all(&config)?;
    synchord_protocol::UseAllowanceResetParams::export_all(&config)?;
    synchord_protocol::UseAllowanceResetResponse::export_all(&config)?;
    AgentQuotaWindow::export_all(&config)?;
    synchord_protocol::ReadSessionQuotaParams::export_all(&config)?;
    synchord_protocol::ReadSessionQuotaResponse::export_all(&config)?;
    synchord_protocol::SessionQuotaNotification::export_all(&config)?;
    CheckAgentsHealthParams::export_all(&config)?;
    CheckAgentsHealthResponse::export_all(&config)?;
    StartAgentAuthParams::export_all(&config)?;
    StartAgentAuthResponse::export_all(&config)?;
    UserSettings::export_all(&config)?;
    DurableProject::export_all(&config)?;
    DurableSession::export_all(&config)?;
    synchord_protocol::SectionId::export_all(&config)?;
    synchord_protocol::SidebarSection::export_all(&config)?;
    synchord_protocol::CreateSidebarSectionParams::export_all(&config)?;
    synchord_protocol::CreateSidebarSectionResponse::export_all(&config)?;
    synchord_protocol::RenameSidebarSectionParams::export_all(&config)?;
    synchord_protocol::DeleteSidebarSectionParams::export_all(&config)?;
    synchord_protocol::ReorderSidebarSectionsParams::export_all(&config)?;
    synchord_protocol::SidebarSectionsResponse::export_all(&config)?;
    synchord_protocol::ReorderSidebarSectionSessionsParams::export_all(&config)?;
    synchord_protocol::ReorderSidebarSectionSessionsResponse::export_all(&config)?;
    synchord_protocol::BatchUpdateSessionsParams::export_all(&config)?;
    synchord_protocol::BatchSessionOutcome::export_all(&config)?;
    synchord_protocol::BatchUpdateSessionsResponse::export_all(&config)?;
    synchord_protocol::SessionTitleChangedNotification::export_all(&config)?;
    GetDurableStateParams::export_all(&config)?;
    GetDurableStateResponse::export_all(&config)?;
    ReadSessionEventsParams::export_all(&config)?;
    ReadSessionEventsResponse::export_all(&config)?;
    UpdateUserSettingsParams::export_all(&config)?;
    UpdateUserSettingsResponse::export_all(&config)?;
    CreateSessionParams::export_all(&config)?;
    synchord_protocol::SessionLaunchOptions::export_all(&config)?;
    synchord_protocol::ChangeConversationDirectoryParams::export_all(&config)?;
    synchord_protocol::ChangeConversationDirectoryResponse::export_all(&config)?;
    synchord_protocol::SessionStartChoices::export_all(&config)?;
    synchord_protocol::ReadSessionStartOptionsParams::export_all(&config)?;
    synchord_protocol::ReadSessionStartOptionsResponse::export_all(&config)?;
    CreateSessionResponse::export_all(&config)?;
    OpenSessionParams::export_all(&config)?;
    CloseSessionParams::export_all(&config)?;
    synchord_protocol::FocusSessionParams::export_all(&config)?;
    synchord_protocol::MarkSessionReadParams::export_all(&config)?;
    synchord_protocol::MarkSessionReadResponse::export_all(&config)?;
    synchord_protocol::SessionReleasedNotification::export_all(&config)?;
    CloseSessionResponse::export_all(&config)?;
    UpdateDurableSessionParams::export_all(&config)?;
    DeleteSessionParams::export_all(&config)?;
    DeleteSessionResponse::export_all(&config)?;
    synchord_protocol::TeamMember::export_all(&config)?;
    AddProjectParams::export_all(&config)?;
    synchord_protocol::UpdateProjectParams::export_all(&config)?;
    AddProjectResponse::export_all(&config)?;
    RemoveProjectParams::export_all(&config)?;
    RemoveProjectResponse::export_all(&config)?;
    CloseWorkspaceTerminalsParams::export_all(&config)?;
    CloseWorkspaceTerminalsResponse::export_all(&config)?;
    TerminalOwner::export_all(&config)?;
    EnqueuePromptParams::export_all(&config)?;
    EditQueuedPromptParams::export_all(&config)?;
    MoveQueuedPromptParams::export_all(&config)?;
    QueueMove::export_all(&config)?;
    SteerQueuedPromptParams::export_all(&config)?;
    UnqueuePromptParams::export_all(&config)?;
    PromptQueueResponse::export_all(&config)?;
    QueuedPrompt::export_all(&config)?;
    QueuedPromptId::export_all(&config)?;
    StartNextQueuedPromptParams::export_all(&config)?;
    StartNextQueuedPromptResponse::export_all(&config)?;
    StartTurnParams::export_all(&config)?;
    TurnAttachment::export_all(&config)?;
    AttachmentSummary::export_all(&config)?;
    StartTurnResponse::export_all(&config)?;
    CancelTurnParams::export_all(&config)?;
    CancelTurnResponse::export_all(&config)?;
    SteerTurnParams::export_all(&config)?;
    synchord_protocol::ForkSessionParams::export_all(&config)?;
    synchord_protocol::ForkSessionResponse::export_all(&config)?;
    SteerTurnResponse::export_all(&config)?;
    SessionConfigChangeBehavior::export_all(&config)?;
    SessionConfigValue::export_all(&config)?;
    SessionConfigChoice::export_all(&config)?;
    SessionConfigOption::export_all(&config)?;
    SessionCommandAction::export_all(&config)?;
    SessionCommand::export_all(&config)?;
    synchord_protocol::SetSessionGoalParams::export_all(&config)?;
    synchord_protocol::RewindFilesParams::export_all(&config)?;
    synchord_protocol::RewindFilesResponse::export_all(&config)?;
    synchord_protocol::SessionGoalAction::export_all(&config)?;
    synchord_protocol::SetSessionGoalResponse::export_all(&config)?;
    synchord_protocol::SessionGoal::export_all(&config)?;
    synchord_protocol::GoalStatus::export_all(&config)?;
    SetSessionConfigOptionParams::export_all(&config)?;
    SetSessionConfigOptionResponse::export_all(&config)?;
    SnapshotParams::export_all(&config)?;
    WorkspaceEntryKind::export_all(&config)?;
    WorkspaceEntry::export_all(&config)?;
    ListWorkspaceDirectoryParams::export_all(&config)?;
    ListWorkspaceDirectoryResponse::export_all(&config)?;
    ListFoldersParams::export_all(&config)?;
    ListFoldersResponse::export_all(&config)?;
    FolderEntry::export_all(&config)?;
    SearchWorkspaceFilesParams::export_all(&config)?;
    SearchWorkspaceFilesResponse::export_all(&config)?;
    SuggestWorkspaceFilesParams::export_all(&config)?;
    SuggestWorkspaceFilesResponse::export_all(&config)?;
    WorkspacePathStatus::export_all(&config)?;
    WorkspacePathState::export_all(&config)?;
    InspectWorkspacePathsParams::export_all(&config)?;
    InspectWorkspacePathsResponse::export_all(&config)?;
    ReadWorkspaceFileParams::export_all(&config)?;
    ReadWorkspaceFileResponse::export_all(&config)?;
    ReadWorkspaceImageParams::export_all(&config)?;
    ReadWorkspaceImageResponse::export_all(&config)?;
    synchord_protocol::PreviewWorkspaceFileParams::export_all(&config)?;
    synchord_protocol::PreviewWorkspaceFileResponse::export_all(&config)?;
    GitChangeKind::export_all(&config)?;
    GitFileChange::export_all(&config)?;
    synchord_protocol::GitRepositoryStatus::export_all(&config)?;
    GetGitStatusParams::export_all(&config)?;
    GetGitStatusResponse::export_all(&config)?;
    synchord_protocol::GitErrorData::export_all(&config)?;
    GetTurnFileAttributionParams::export_all(&config)?;
    GetTurnFileAttributionResponse::export_all(&config)?;
    TurnFileAttributionScope::export_all(&config)?;
    TurnFileChange::export_all(&config)?;
    ReadGitDiffParams::export_all(&config)?;
    ReadGitDiffResponse::export_all(&config)?;
    GitDiffLayer::export_all(&config)?;
    GitDiffHunk::export_all(&config)?;
    GitBranchSummary::export_all(&config)?;
    GitCommitSummary::export_all(&config)?;
    GetGitHistoryParams::export_all(&config)?;
    GetGitHistoryResponse::export_all(&config)?;
    GitMutationKind::export_all(&config)?;
    MutateGitParams::export_all(&config)?;
    synchord_protocol::GitHunkAction::export_all(&config)?;
    MutateGitHunkParams::export_all(&config)?;
    synchord_protocol::DiscardGitHunkParams::export_all(&config)?;
    MutateGitResponse::export_all(&config)?;
    synchord_protocol::GitRemoteSummary::export_all(&config)?;
    synchord_protocol::GitUpstreamSummary::export_all(&config)?;
    synchord_protocol::GitPullRequestUnavailableReason::export_all(&config)?;
    synchord_protocol::GitPullRequestPreparation::export_all(&config)?;
    synchord_protocol::GetGitRemoteStatusParams::export_all(&config)?;
    synchord_protocol::GetGitRemoteStatusResponse::export_all(&config)?;
    synchord_protocol::PushGitParams::export_all(&config)?;
    synchord_protocol::PushGitResponse::export_all(&config)?;
    synchord_protocol::CreateGitPullRequestParams::export_all(&config)?;
    synchord_protocol::CreateGitPullRequestResponse::export_all(&config)?;
    synchord_protocol::PullRequestState::export_all(&config)?;
    synchord_protocol::PullRequestReviewDecision::export_all(&config)?;
    synchord_protocol::PullRequestReviewState::export_all(&config)?;
    synchord_protocol::PullRequestCommentSide::export_all(&config)?;
    synchord_protocol::PullRequestCheckKind::export_all(&config)?;
    synchord_protocol::PullRequestCheckStatus::export_all(&config)?;
    synchord_protocol::PullRequestReviewEvent::export_all(&config)?;
    synchord_protocol::PullRequestMergeMethod::export_all(&config)?;
    synchord_protocol::PullRequestIdentity::export_all(&config)?;
    synchord_protocol::PullRequestFreshness::export_all(&config)?;
    synchord_protocol::PullRequestSummary::export_all(&config)?;
    synchord_protocol::ListPullRequestsParams::export_all(&config)?;
    synchord_protocol::ListPullRequestsResponse::export_all(&config)?;
    synchord_protocol::PullRequestFile::export_all(&config)?;
    synchord_protocol::PullRequestComment::export_all(&config)?;
    synchord_protocol::PullRequestReview::export_all(&config)?;
    synchord_protocol::PullRequestReviewComment::export_all(&config)?;
    synchord_protocol::PullRequestReviewThread::export_all(&config)?;
    synchord_protocol::PullRequestCheck::export_all(&config)?;
    synchord_protocol::PullRequestChecksSummary::export_all(&config)?;
    synchord_protocol::PullRequestDetail::export_all(&config)?;
    synchord_protocol::GetPullRequestParams::export_all(&config)?;
    synchord_protocol::GetPullRequestResponse::export_all(&config)?;
    synchord_protocol::PullRequestDiffFileSummary::export_all(&config)?;
    synchord_protocol::ReadPullRequestDiffParams::export_all(&config)?;
    synchord_protocol::ReadPullRequestDiffResponse::export_all(&config)?;
    synchord_protocol::ReadPullRequestCheckLogParams::export_all(&config)?;
    synchord_protocol::ReadPullRequestCheckLogResponse::export_all(&config)?;
    synchord_protocol::SendPullRequestFixParams::export_all(&config)?;
    synchord_protocol::PreviewPullRequestFixResponse::export_all(&config)?;
    synchord_protocol::SendPullRequestFixResponse::export_all(&config)?;
    synchord_protocol::CommentPullRequestParams::export_all(&config)?;
    synchord_protocol::CommentPullRequestResponse::export_all(&config)?;
    synchord_protocol::ReviewPullRequestParams::export_all(&config)?;
    synchord_protocol::ReviewPullRequestResponse::export_all(&config)?;
    synchord_protocol::MergePullRequestParams::export_all(&config)?;
    synchord_protocol::MergePullRequestResponse::export_all(&config)?;
    WorktreeId::export_all(&config)?;
    synchord_protocol::ProjectWorktreeSetup::export_all(&config)?;
    synchord_protocol::WorktreeSetupStatus::export_all(&config)?;
    synchord_protocol::WorktreeSetupResult::export_all(&config)?;
    synchord_protocol::ManagedWorktreeSource::export_all(&config)?;
    ManagedWorktree::export_all(&config)?;
    ListManagedWorktreesParams::export_all(&config)?;
    ListManagedWorktreesResponse::export_all(&config)?;
    SwitchWorkspaceBranchParams::export_all(&config)?;
    SwitchWorkspaceBranchResponse::export_all(&config)?;
    CreateManagedWorktreeParams::export_all(&config)?;
    CreateManagedWorktreeResponse::export_all(&config)?;
    synchord_protocol::SetupManagedWorktreeParams::export_all(&config)?;
    synchord_protocol::SetupManagedWorktreeResponse::export_all(&config)?;
    RemoveManagedWorktreeParams::export_all(&config)?;
    RemoveManagedWorktreeResponse::export_all(&config)?;
    PlanManagedWorktreeIntegrationParams::export_all(&config)?;
    PlanManagedWorktreeIntegrationResponse::export_all(&config)?;
    IntegrateManagedWorktreeParams::export_all(&config)?;
    IntegrateManagedWorktreeResponse::export_all(&config)?;
    TerminalProfile::export_all(&config)?;
    OpenTerminalParams::export_all(&config)?;
    OpenTerminalResponse::export_all(&config)?;
    WriteTerminalParams::export_all(&config)?;
    WriteTerminalResponse::export_all(&config)?;
    ResizeTerminalParams::export_all(&config)?;
    ResizeTerminalResponse::export_all(&config)?;
    CloseTerminalParams::export_all(&config)?;
    CloseTerminalResponse::export_all(&config)?;
    TerminalOutputNotification::export_all(&config)?;
    TerminalExitNotification::export_all(&config)?;
    SessionSnapshot::export_all(&config)?;
    synchord_protocol::SessionContextParams::export_all(&config)?;
    synchord_protocol::SessionContextReading::export_all(&config)?;
    synchord_protocol::CompactSessionResponse::export_all(&config)?;
    ApprovalRequest::export_all(&config)?;
    ApprovalResponse::export_all(&config)?;
    ApprovalDismissNotification::export_all(&config)?;
    AgentdInitializeParams::export_all(&config)?;
    AgentBrowserEndpoint::export_all(&config)?;
    BrowserOperation::export_all(&config)?;
    BrowserToolRequest::export_all(&config)?;
    DesktopToolContext::export_all(&config)?;
    DesktopToolGrant::export_all(&config)?;
    DesktopToolGrantKind::export_all(&config)?;
    DesktopToolPrepared::export_all(&config)?;
    DesktopToolResult::export_all(&config)?;
    WindowsOperation::export_all(&config)?;
    WindowsToolRequest::export_all(&config)?;
    ReadUsageStatsParams::export_all(&config)?;
    synchord_protocol::ResetUsageStatsParams::export_all(&config)?;
    synchord_protocol::ResetUsageStatsResponse::export_all(&config)?;
    ReadUsageStatsResponse::export_all(&config)?;
    ReadUsageTodayResponse::export_all(&config)?;
    AgentUsageToday::export_all(&config)?;
    AgentUsageStats::export_all(&config)?;
    UsageCounts::export_all(&config)?;
    UsageDay::export_all(&config)?;
    UsageHour::export_all(&config)?;
    UsageSessionDay::export_all(&config)?;
    UsageDayModel::export_all(&config)?;
    UsageByModel::export_all(&config)?;
    UsageSource::export_all(&config)?;
    UsageGap::export_all(&config)?;
    ReadPermissionRulesParams::export_all(&config)?;
    ChangePermissionRuleParams::export_all(&config)?;
    PermissionRules::export_all(&config)?;
    PermissionRuleFile::export_all(&config)?;
    synchord_protocol::StructuredPermissionRule::export_all(&config)?;
    PermissionRuleScope::export_all(&config)?;
    PermissionBehavior::export_all(&config)?;
    synchord_protocol::CheckPermissionRulesParams::export_all(&config)?;
    synchord_protocol::PermissionRuleCheck::export_all(&config)?;
    ChangeAdditionalDirectoryParams::export_all(&config)?;
    SessionDirectoriesParams::export_all(&config)?;
    ChangeSessionDirectoryParams::export_all(&config)?;
    SessionDirectories::export_all(&config)?;
    synchord_protocol::ReadCodexWindowsSandboxResponse::export_all(&config)?;
    synchord_protocol::StartCodexWindowsSandboxResponse::export_all(&config)?;
    synchord_protocol::CodexWindowsSandboxSetupCompletedNotification::export_all(&config)?;
    SessionMemoryFilesParams::export_all(&config)?;
    SessionMemoryFiles::export_all(&config)?;
    MemoryFile::export_all(&config)?;
    MemoryFileKind::export_all(&config)?;
    MemoryEntry::export_all(&config)?;
    AutoMemoryState::export_all(&config)?;
    ReadMemoryFileParams::export_all(&config)?;
    MemoryFileContent::export_all(&config)?;
    WriteMemoryFileParams::export_all(&config)?;
    SetAutoMemoryParams::export_all(&config)?;
    DeleteMemoryNoteParams::export_all(&config)?;
    PluginInstallCommand::export_all(&config)?;
    PluginCommandKind::export_all(&config)?;
    ReadPluginOptionsParams::export_all(&config)?;
    ConfigurePluginParams::export_all(&config)?;
    PluginOptions::export_all(&config)?;
    PluginOption::export_all(&config)?;
    PluginOptionKind::export_all(&config)?;
    synchord_protocol::SessionArtifactKind::export_all(&config)?;
    synchord_protocol::ArtifactReviewDecision::export_all(&config)?;
    synchord_protocol::SessionArtifact::export_all(&config)?;
    synchord_protocol::ListSessionArtifactsParams::export_all(&config)?;
    synchord_protocol::ListSessionArtifactsResponse::export_all(&config)?;
    synchord_protocol::ReadSessionArtifactParams::export_all(&config)?;
    synchord_protocol::ReadSessionArtifactResponse::export_all(&config)?;
    synchord_protocol::ArtifactLineComment::export_all(&config)?;
    synchord_protocol::SubmitArtifactReviewParams::export_all(&config)?;
    synchord_protocol::SubmitArtifactReviewResponse::export_all(&config)?;
    synchord_protocol::ContextMentionKind::export_all(&config)?;
    synchord_protocol::ContextMentionCandidate::export_all(&config)?;
    synchord_protocol::ContextMentionSummary::export_all(&config)?;
    synchord_protocol::QueuedMention::export_all(&config)?;
    synchord_protocol::ContextMention::export_all(&config)?;
    synchord_protocol::ListContextMentionsParams::export_all(&config)?;
    synchord_protocol::ListContextMentionsResponse::export_all(&config)?;
    SessionEventNotification::export_all(&config)?;
    PingParams::export_all(&config)?;
    PingResponse::export_all(&config)?;
    ShutdownResponse::export_all(&config)?;

    // ts-rs places spaces before documentation line breaks. Normalize its
    // output here so regeneration and git diff --check agree.
    for entry in std::fs::read_dir(output)? {
        let path = entry?.path();
        if path.extension().is_some_and(|extension| extension == "ts") {
            let source = std::fs::read_to_string(&path)?;
            let normalized = source
                .lines()
                .map(str::trim_end)
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
            std::fs::write(path, normalized)?;
        }
    }

    Ok(())
}
