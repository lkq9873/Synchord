//! Tools the desktop hosts for a conversation: its browser, and on Windows
//! other apps' windows. Each is offered under its own name -- a Codex dynamic
//! tool, an MCP server of its own for the other Agents -- and runs the same
//! way: the desktop prepares the operation, the user approves that one
//! operation unless it is allowed already or the conversation is in full
//! access (`full_access.rs`), and the desktop executes it.
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use synchord_protocol::{
    ApprovalOption, ApprovalRequest, ApprovalResponse, DesktopToolContext, DesktopToolGrant,
    DesktopToolGrantKind, DesktopToolPrepared, DesktopToolResult, RpcClient, RpcTransportError,
    SessionEventKind,
};

use tokio::time::timeout;

use crate::{browser_tools, windows_tools};

/// How long the desktop has to answer one step of a tool call. It was 35 s,
/// which a busy machine overran while the answer was still on its way; the step's answer is what ends the wait, and this
/// only ends one the desktop will never give.
const DESKTOP_ANSWER: Duration = Duration::from_secs(300);

/// The desktop tools a conversation is offered: those the desktop said it
/// can host when it connected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DesktopTools {
    pub(crate) browser: bool,
    pub(crate) windows: bool,
}

impl DesktopTools {
    pub(crate) fn offered(self) -> impl Iterator<Item = DesktopTool> {
        [
            (self.browser, DesktopTool::Browser),
            (self.windows, DesktopTool::Windows),
        ]
        .into_iter()
        .filter_map(|(offered, tool)| offered.then_some(tool))
    }

    pub(crate) fn any(self) -> bool {
        self.browser || self.windows
    }
}

/**
 * What the user allowed for the rest of a conversation (not every read asked again): reading with a tool, or acting
 * with it in one window or on one site. Kept for the conversation's life
 * only, never saved.
 */
#[derive(Clone, Default)]
pub(crate) struct DesktopGrants(Arc<Mutex<HashSet<(DesktopTool, DesktopToolGrant)>>>);

impl DesktopGrants {
    fn covers(&self, tool: DesktopTool, grant: &DesktopToolGrant) -> bool {
        self.0.lock().unwrap().contains(&(tool, grant.clone()))
    }

    fn add(&self, tool: DesktopTool, grant: DesktopToolGrant) {
        self.0.lock().unwrap().insert((tool, grant));
    }
}

/// The approval choice that allows an operation of this kind from now on.
const FOR_THE_CONVERSATION: &str = "accept_conversation";

/// The approval choice that allows the browser on a site from now on, in
/// every conversation: the desktop keeps the site in
/// its list of sites the Agent may use, where the person can remove it.
const ON_THIS_SITE_ALWAYS: &str = "accept_always";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DesktopTool {
    Browser,
    Windows,
}

impl DesktopTool {
    /// Its name as a Codex dynamic tool, and as its MCP server and that
    /// server's one tool.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Browser => browser_tools::NAME,
            Self::Windows => windows_tools::NAME,
        }
    }

    /// Its MCP tool as Claude Code and Muse Code name it.
    pub(crate) fn claude_name(self) -> &'static str {
        match self {
            Self::Browser => "mcp__synchord_browser__synchord_browser",
            Self::Windows => "mcp__synchord_windows__synchord_windows",
        }
    }

    /// Its MCP tool as Grok Build names it: `server__tool`.
    fn grok_name(self) -> &'static str {
        match self {
            Self::Browser => "synchord_browser__synchord_browser",
            Self::Windows => "synchord_windows__synchord_windows",
        }
    }

    /// The tool an Agent's call is, by the name that Agent gave it.
    pub(crate) fn of_call(name: &str) -> Option<Self> {
        [Self::Browser, Self::Windows].into_iter().find(|tool| {
            name == tool.name() || name == tool.claude_name() || name == tool.grok_name()
        })
    }

    /// `serverInfo.name` of its MCP server.
    pub(crate) fn server_name(self) -> &'static str {
        match self {
            Self::Browser => "Synchord browser",
            Self::Windows => "Synchord Windows",
        }
    }

    pub(crate) fn definition(self) -> Value {
        match self {
            Self::Browser => browser_tools::definition(),
            Self::Windows => windows_tools::definition(),
        }
    }

    /// A call's arguments, checked, as the desktop is sent the operation.
    pub(crate) fn operation(self, arguments: Value) -> Result<Value, String> {
        match self {
            Self::Browser => browser_tools::operation(arguments)
                .map(|operation| serde_json::to_value(operation).unwrap()),
            Self::Windows => windows_tools::operation(arguments)
                .map(|operation| serde_json::to_value(operation).unwrap()),
        }
    }

    /// Calls a turn may make.
    pub(crate) fn turn_limit(self) -> usize {
        match self {
            Self::Browser => 128,
            Self::Windows => 64,
        }
    }

    /// The tool in a sentence: "The browser operation …".
    pub(crate) fn noun(self) -> &'static str {
        match self {
            Self::Browser => "browser",
            Self::Windows => "Windows",
        }
    }

    /// A call as the conversation shows it, whichever Agent made it: the
    /// tool, what it does, and what it does it to.
    pub(crate) fn call_title(self, arguments: &Value) -> String {
        let text = |key: &str| arguments[key].as_str().filter(|value| !value.is_empty());
        let action = text("action").unwrap_or("call");
        let target = match self {
            Self::Browser => text("url").or_else(|| text("reference")),
            Self::Windows => text("reference").or_else(|| text("window")),
        };
        let name = self.name();
        let title = match target {
            Some(target) => format!("{name}: {action} {target}"),
            None => format!("{name}: {action}"),
        };
        crate::tool_text::truncate_line(&title, 240)
    }

    /// The choice that allows a grant for the rest of the conversation.
    fn grant_label(self, kind: DesktopToolGrantKind) -> &'static str {
        match (self, kind) {
            (Self::Browser, DesktopToolGrantKind::Read) => {
                "Allow reading pages for this conversation"
            }
            (Self::Browser, DesktopToolGrantKind::Act) => {
                "Allow on this site for this conversation"
            }
            (Self::Windows, DesktopToolGrantKind::Read) => {
                "Allow reading windows for this conversation"
            }
            (Self::Windows, DesktopToolGrantKind::Act) => {
                "Allow in this window for this conversation"
            }
        }
    }

    /// Whether a grant can also be kept for every conversation: acting on
    /// one site, in the browser.
    fn keeps(self, grant: &DesktopToolGrant) -> bool {
        self == Self::Browser && grant.kind == DesktopToolGrantKind::Act && !grant.scope.is_empty()
    }

    fn method(self, step: &str) -> String {
        let prefix = match self {
            Self::Browser => "browser",
            Self::Windows => "windows",
        };
        format!("{prefix}.{step}")
    }
}

/// Runs one operation: the desktop prepares it, the user approves it (unless
/// allowed already, or the conversation is in full access), the desktop
/// executes it. The caller owns cancellation and must call `cleanup`
/// after every outcome.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute<F, Fut>(
    desktop: &RpcClient,
    tool: DesktopTool,
    context: &DesktopToolContext,
    operation: Value,
    grants: &DesktopGrants,
    full_access: bool,
    emit: F,
) -> Result<DesktopToolResult, String>
where
    F: FnOnce(SessionEventKind) -> Fut,
    Fut: Future<Output = ()>,
{
    execute_checked(
        desktop,
        tool,
        context,
        operation,
        grants,
        full_access,
        emit,
        || async { Ok(None) },
    )
    .await
}

/// The caller revalidates native ownership after preparation and immediately
/// before execution. Its verified child label belongs on both approval paths.
/// `full_access`: the conversation is in its Agent's full access
/// (`full_access.rs`), so nothing is asked; the host still prepares, checks
/// and refuses as in any mode, and the call is recorded as any other.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_checked<F, Fut, C, CheckFut>(
    desktop: &RpcClient,
    tool: DesktopTool,
    context: &DesktopToolContext,
    operation: Value,
    grants: &DesktopGrants,
    full_access: bool,
    emit: F,
    check: C,
) -> Result<DesktopToolResult, String>
where
    F: FnOnce(SessionEventKind) -> Fut,
    Fut: Future<Output = ()>,
    C: Fn() -> CheckFut,
    CheckFut: Future<Output = Result<Option<String>, String>>,
{
    let noun = tool.noun();
    // The desktop's answer is the completion; the ceiling only ends one that
    // never comes (see `DESKTOP_ANSWER`).
    let prepared = timeout(
        DESKTOP_ANSWER,
        desktop.call(
            &tool.method("prepare"),
            json!({"context": context, "operation": operation}),
        ),
    )
    .await
    .map_err(|_| format!("The desktop did not prepare the {noun} operation in five minutes."))?
    .map_err(said)?;
    let mut prepared: DesktopToolPrepared =
        serde_json::from_value(prepared).map_err(|error| error.to_string())?;
    prepared.detail.subagent = check().await?;
    // Allowed already, on this site always or for this conversation, or the
    // conversation is in full access: nothing to ask.
    let granted = full_access
        || prepared.allowed
        || prepared
            .grant
            .as_ref()
            .is_some_and(|grant| grants.covers(tool, grant));
    if !granted {
        let options = approval_options(tool, prepared.grant.as_ref());
        emit(SessionEventKind::ApprovalRequested {
            approval_id: context.request_id.clone(),
            title: prepared.title.clone(),
            options: options.clone(),
            detail: Some(prepared.detail.clone()),
        })
        .await;
        let approval = desktop
            .call(
                "approval.request",
                serde_json::to_value(ApprovalRequest {
                    session_id: context.session_id.clone(),
                    turn_id: context.turn_id.clone(),
                    approval_id: context.request_id.clone(),
                    title: prepared.title,
                    options,
                    detail: Some(prepared.detail),
                })
                .unwrap(),
            )
            .await
            .map_err(said)?;
        let approval: ApprovalResponse =
            serde_json::from_value(approval).map_err(|error| error.to_string())?;
        check().await?;
        match approval.option_id.as_deref() {
            Some("accept") => {}
            Some(FOR_THE_CONVERSATION) if prepared.grant.is_some() => {
                grants.add(tool, prepared.grant.expect("offered with a grant"));
            }
            Some(ON_THIS_SITE_ALWAYS)
                if prepared
                    .grant
                    .as_ref()
                    .is_some_and(|grant| tool.keeps(grant)) =>
            {
                grants.add(tool, prepared.grant.expect("offered with a grant"));
                // The desktop keeps the site of the operation it prepared. Not
                // kept there, it is still allowed for this conversation.
                let kept = timeout(
                    DESKTOP_ANSWER,
                    desktop.call(
                        &tool.method("allow"),
                        serde_json::to_value(context).unwrap(),
                    ),
                )
                .await;
                if !matches!(kept, Ok(Ok(_))) {
                    eprintln!(
                        "The desktop did not keep the site the browser is always allowed on."
                    );
                }
            }
            _ => return Err(format!("The {noun} operation was denied.")),
        }
    }
    check().await?;
    let result = timeout(
        DESKTOP_ANSWER,
        desktop.call(
            &tool.method("execute"),
            serde_json::to_value(context).unwrap(),
        ),
    )
    .await
    .map_err(|_| format!("The desktop did not run the {noun} operation in five minutes."))?
    .map_err(said)?;
    let mut result: DesktopToolResult =
        serde_json::from_value(result).map_err(|error| error.to_string())?;
    result.text = crate::tool_text::truncate_line(&result.text, 32 * 1024);
    if result.image_data_url.as_ref().is_some_and(|image| {
        !result.success
            || !image.starts_with("data:image/png;base64,")
            || image.len() > 7 * 1024 * 1024
    }) {
        return Err(format!("The {noun} host returned an invalid screenshot."));
    }
    Ok(result)
}

/// What an operation's approval offers: once, for the rest of the
/// conversation where the operation names a grant, on its site always where
/// that grant can be kept, or not at all.
fn approval_options(tool: DesktopTool, grant: Option<&DesktopToolGrant>) -> Vec<ApprovalOption> {
    let option = |id: &str, label: &str| ApprovalOption {
        option_id: id.into(),
        label: label.into(),
    };
    let mut options = vec![option("accept", "Allow once")];
    if let Some(grant) = grant {
        options.push(option(FOR_THE_CONVERSATION, tool.grant_label(grant.kind)));
        if tool.keeps(grant) {
            options.push(option(ON_THIS_SITE_ALWAYS, "Always allow on this site"));
        }
    }
    options.push(option("decline", "Deny"));
    options
}

/// What the desktop said went wrong, without the transport's wrapping: the
/// Agent reads "Synchord's own windows are off limits.", not an RPC code.
fn said(error: RpcTransportError) -> String {
    match error {
        RpcTransportError::Remote { message, .. } => message,
        other => other.to_string(),
    }
}

pub(crate) async fn cleanup(desktop: &RpcClient, tool: DesktopTool, context: &DesktopToolContext) {
    let _ = desktop
        .notify(
            &tool.method("cancel"),
            serde_json::to_value(context).unwrap(),
        )
        .await;
    let _ = desktop
        .notify("approval.dismiss", json!({"approvalId":context.request_id}))
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_reads_the_same_whichever_agent_made_it() {
        for name in [
            "synchord_browser",
            "mcp__synchord_browser__synchord_browser",
            "synchord_browser__synchord_browser",
        ] {
            assert_eq!(
                DesktopTool::of_call(name),
                Some(DesktopTool::Browser),
                "{name}"
            );
        }
        for name in [
            "synchord_windows",
            "mcp__synchord_windows__synchord_windows",
            "synchord_windows__synchord_windows",
        ] {
            assert_eq!(
                DesktopTool::of_call(name),
                Some(DesktopTool::Windows),
                "{name}"
            );
        }
        assert_eq!(DesktopTool::of_call("mcp__docs__search"), None);
        let browser = DesktopTool::Browser;
        assert_eq!(
            browser.call_title(&json!({"action": "open", "url": "https://example.test/a"})),
            "synchord_browser: open https://example.test/a"
        );
        assert_eq!(
            browser.call_title(&json!({"action": "click", "reference": "3:1"})),
            "synchord_browser: click 3:1"
        );
        assert_eq!(
            browser.call_title(&json!({"action": "inspect"})),
            "synchord_browser: inspect"
        );
        assert_eq!(
            browser.call_title(&json!("not an object")),
            "synchord_browser: call"
        );
        let windows = DesktopTool::Windows;
        assert_eq!(
            windows.call_title(&json!({"action": "inspect", "window": "853090"})),
            "synchord_windows: inspect 853090"
        );
        assert_eq!(
            windows.call_title(&json!({"action": "type", "reference": "2:4", "text": "hello"})),
            "synchord_windows: type 2:4"
        );
        assert_eq!(
            windows.call_title(&json!({"action": "list"})),
            "synchord_windows: list"
        );
    }

    /// A site can be allowed in every conversation,
    /// as a browser's site permissions; only acting on a site, in the browser.
    #[test]
    fn only_acting_on_a_site_in_the_browser_can_be_allowed_always() {
        let ids = |tool, grant: Option<DesktopToolGrant>| {
            approval_options(tool, grant.as_ref())
                .into_iter()
                .map(|option| option.option_id)
                .collect::<Vec<_>>()
        };
        let grant = |kind, scope: &str| {
            Some(DesktopToolGrant {
                kind,
                scope: scope.into(),
            })
        };
        assert_eq!(
            ids(
                DesktopTool::Browser,
                grant(DesktopToolGrantKind::Act, "https://example.test")
            ),
            ["accept", "accept_conversation", "accept_always", "decline"]
        );
        assert_eq!(
            ids(DesktopTool::Browser, grant(DesktopToolGrantKind::Read, "")),
            ["accept", "accept_conversation", "decline"]
        );
        assert_eq!(
            ids(
                DesktopTool::Windows,
                grant(DesktopToolGrantKind::Act, "853090")
            ),
            ["accept", "accept_conversation", "decline"]
        );
        assert_eq!(ids(DesktopTool::Browser, None), ["accept", "decline"]);
    }

    #[test]
    fn only_the_tools_the_desktop_hosts_are_offered() {
        let none = DesktopTools::default();
        assert!(!none.any());
        assert_eq!(none.offered().count(), 0);
        let both = DesktopTools {
            browser: true,
            windows: true,
        };
        assert_eq!(
            both.offered().collect::<Vec<_>>(),
            [DesktopTool::Browser, DesktopTool::Windows]
        );
        let browser = DesktopTools {
            browser: true,
            windows: false,
        };
        assert_eq!(
            browser.offered().collect::<Vec<_>>(),
            [DesktopTool::Browser]
        );
    }
}
