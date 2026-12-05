//! Native waits retain their cascade, trajectory, step and Synchord turn owner.
use super::{ServerSession, launch_options, shared};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};
use synchord_protocol::{
    ApprovalDetail, ApprovalId, ApprovalOption, ApprovalRequest, ApprovalResponse, InputChoice,
    InputField, InputFieldKind, SessionEventKind, ToolDetail, TurnId, UserInputAction,
};
use tokio::sync::watch;

#[derive(Default)]
pub(super) struct State {
    pub(super) seen: BTreeMap<u32, String>,
    pending: BTreeMap<u32, Pending>,
    /// A subagent's waits, by its conversation and step. They are not a
    /// turn's: the subagent waits whether or not its parent is running, and
    /// measured on 2.19.1 it waits as long as it takes.
    child_seen: BTreeMap<(String, u32), String>,
    child_pending: BTreeMap<(String, u32), Pending>,
}
#[derive(Clone)]
struct Pending {
    ticket: uuid::Uuid,
    turn: TurnId,
    trajectory: String,
    index: u32,
    request: Value,
    step: Value,
    cancel: watch::Sender<bool>,
    /// The subagent that waits, with the name its Agent gave it: its
    /// conversation is the one answered. None for the conversation's own.
    child: Option<(String, Option<String>)>,
}
/// Shown in the approval card when a protected write pauses a write into one of
/// Antigravity's configuration or registered plugin directories and the server
/// did not supply its own reason text.
pub(super) const CUSTOMIZATION_WRITE_APPROVAL_REASON: &str = "Antigravity loads files in this folder as configuration, including hooks and plugins that can run commands.";

/// Shown in the approval card when a protected write pauses a write into a Git
/// configuration or hook location and the server did not supply its own reason
/// text.
pub(super) const GIT_WRITE_APPROVAL_REASON: &str =
    "Git reads configuration and hooks from this location, which can run commands automatically.";

/// How many of a conversation's subagents' waits are shown at once.
const CHILD_WAITS: usize = 16;
/// The user's answer to a wait gets the time any local call gets.
const ANSWER_DEADLINE: Duration = Duration::from_secs(20);
/// Refusals sent while stopping must not hold the stop up.
const REFUSAL_DEADLINE: Duration = Duration::from_secs(3);

impl ServerSession {
    pub(super) async fn dispatch_interactions(
        &self,
        turn: &TurnId,
        start: u32,
        indices: &[Value],
        steps: &[Value],
    ) -> Result<(), String> {
        for (index, step) in indices.iter().zip(steps) {
            let index = index
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("Invalid Antigravity interaction index")?;
            if index < start {
                continue;
            }
            let request = step
                .get("requestedInteraction")
                .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()));
            if request.is_none()
                || super::super::projection::terminal(step["status"].as_str().unwrap_or(""))
            {
                let mut state = self.interactions.lock().await;
                state.seen.remove(&index);
                if let Some(old) = state.pending.remove(&index) {
                    old.cancel.send_replace(true);
                }
                continue;
            }
            let request = request.unwrap();
            let encoded =
                serde_json::to_vec(request).map_err(|_| "Invalid Antigravity interaction")?;
            if encoded.len() > 256 * 1024 {
                return Err("Antigravity interaction exceeds its display limit".into());
            }
            let mut state = self.interactions.lock().await;
            let fingerprint = ring::digest::digest(&ring::digest::SHA256, &encoded)
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            if state.seen.get(&index) == Some(&fingerprint) {
                continue;
            }
            if state.pending.len() >= 16 && !state.pending.contains_key(&index) {
                return Err("Antigravity pending interaction capacity reached".into());
            }
            let active = self.active.lock().await;
            if !active
                .as_ref()
                .is_some_and(|a| &a.id == turn && !a.cancelled)
            {
                continue;
            }
            let trajectory = self.trajectory_id.lock().await.clone();
            if step
                .pointer("/metadata/sourceTrajectoryStepInfo/trajectoryId")
                .and_then(Value::as_str)
                .is_some_and(|t| t != trajectory)
            {
                return Err("Antigravity interaction belongs to another trajectory".into());
            }
            let (cancel, rx) = watch::channel(false);
            let pending = Pending {
                ticket: uuid::Uuid::new_v4(),
                turn: turn.clone(),
                trajectory,
                index,
                request: request.clone(),
                step: step.clone(),
                cancel,
                child: None,
            };
            state.seen.insert(index, fingerprint);
            if let Some(old) = state.pending.insert(index, pending.clone()) {
                old.cancel.send_replace(true);
                self.inputs
                    .cancel(&format!("antigravity-{}-{}", old.trajectory, old.index))
                    .await;
            }
            drop(active);
            drop(state);
            let session = self.clone();
            tokio::spawn(async move {
                session.handle_interaction(pending, rx).await;
            });
        }
        Ok(())
    }

    /// The steps of one subagent that wait for the person now. One that
    /// waited and is not among them was answered elsewhere, withdrawn, or
    /// stopped with its subagent: its card goes.
    pub(super) async fn child_interactions(
        &self,
        child: &str,
        name: Option<String>,
        fallback_trajectory: Option<&str>,
        waits: &BTreeMap<u32, Value>,
    ) {
        let gone: Vec<Pending> = {
            let mut state = self.interactions.lock().await;
            state
                .child_seen
                .retain(|(id, index), _| id != child || waits.contains_key(index));
            let gone: Vec<(String, u32)> = state
                .child_pending
                .keys()
                .filter(|(id, index)| id == child && !waits.contains_key(index))
                .cloned()
                .collect();
            gone.iter()
                .filter_map(|key| state.child_pending.remove(key))
                .collect()
        };
        for old in gone {
            old.cancel.send_replace(true);
            self.child_inputs
                .cancel(&format!("antigravity-{}-{}", old.trajectory, old.index))
                .await;
        }
        if self.closing.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        for (index, step) in waits {
            let Some(request) = step
                .get("requestedInteraction")
                .filter(|request| request.as_object().is_some_and(|o| !o.is_empty()))
            else {
                continue;
            };
            let Ok(encoded) = serde_json::to_vec(request) else {
                continue;
            };
            // The step says whose it is when streamed; direct trajectory probes
            // (2.32.1+ without `subtrajectoryUpdates`) provide the child's
            // `/trajectory/trajectoryId` as fallback.
            let source = step.pointer("/metadata/sourceTrajectoryStepInfo");
            let Some(trajectory) = source
                .and_then(|source| source["trajectoryId"].as_str())
                .filter(|trajectory| !trajectory.is_empty())
                .or_else(|| fallback_trajectory.filter(|t| !t.is_empty()))
            else {
                continue;
            };
            if encoded.len() > 256 * 1024
                || source
                    .and_then(|source| source["cascadeId"].as_str())
                    .is_some_and(|cascade| cascade != child)
            {
                continue;
            }
            let fingerprint = ring::digest::digest(&ring::digest::SHA256, &encoded)
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            let key = (child.to_owned(), *index);
            let Some(turn) = self.asking_turn().await else {
                continue;
            };
            let mut state = self.interactions.lock().await;
            if state.child_seen.get(&key) == Some(&fingerprint)
                || (state.child_pending.len() >= CHILD_WAITS
                    && !state.child_pending.contains_key(&key))
            {
                continue;
            }
            let (cancel, rx) = watch::channel(false);
            let pending = Pending {
                ticket: uuid::Uuid::new_v4(),
                turn,
                trajectory: trajectory.to_owned(),
                index: *index,
                request: request.clone(),
                step: step.clone(),
                cancel,
                child: Some((child.to_owned(), name.clone())),
            };
            state.child_seen.insert(key.clone(), fingerprint);
            if let Some(old) = state.child_pending.insert(key, pending.clone()) {
                old.cancel.send_replace(true);
            }
            drop(state);
            let session = self.clone();
            tokio::spawn(async move {
                session.handle_interaction(pending, rx).await;
            });
        }
    }

    /// The turn a subagent's request is recorded with: the one running, or
    /// the conversation's latest. Its parent has usually ended its run.
    async fn asking_turn(&self) -> Option<TurnId> {
        if let Some(active) = self.active.lock().await.as_ref() {
            return Some(active.id.clone());
        }
        self.anchors
            .lock()
            .await
            .turns
            .last()
            .map(|anchor| anchor.turn_id.clone())
    }

    /// Every subagent's wait is withdrawn here: the conversation is closing.
    pub(super) async fn forget_child_interactions(&self) {
        let gone: Vec<Pending> = {
            let mut state = self.interactions.lock().await;
            state.child_seen.clear();
            std::mem::take(&mut state.child_pending)
                .into_values()
                .collect()
        };
        self.child_inputs.cancel_all().await;
        for old in gone {
            old.cancel.send_replace(true);
        }
    }

    async fn handle_interaction(&self, pending: Pending, mut cancel: watch::Receiver<bool>) {
        let grant = grant_key(&pending);
        let allowed = if let Some(key) = grant.as_ref() {
            self.anchors.lock().await.grants.contains(key)
        } else {
            false
        };
        // A card waits as long as its user takes: stepping away from the
        // desk (or answering from the phone later) must not refuse the tool.
        // The turn stopping or the server withdrawing the wait ends it.
        let answer = tokio::select! {biased;
            _=cancel.changed()=>None,
            answer=self.interaction_answer(&pending,allowed)=>Some(answer),
        };
        let _delivery = self.interaction_delivery.lock().await;
        let retained = {
            let mut state = self.interactions.lock().await;
            match &pending.child {
                None => {
                    if state
                        .pending
                        .get(&pending.index)
                        .is_some_and(|p| p.ticket == pending.ticket && p.turn == pending.turn)
                    {
                        state.pending.remove(&pending.index);
                        true
                    } else {
                        false
                    }
                }
                Some((child, _)) => {
                    let key = (child.clone(), pending.index);
                    if state
                        .child_pending
                        .get(&key)
                        .is_some_and(|p| p.ticket == pending.ticket)
                    {
                        state.child_pending.remove(&key);
                        true
                    } else {
                        false
                    }
                }
            }
        };
        if !retained {
            return;
        }
        // A subagent's wait is its own, whatever its parent's turn does.
        let owned = match &pending.child {
            None => self
                .active
                .lock()
                .await
                .as_ref()
                .is_some_and(|a| a.id == pending.turn && !a.cancelled),
            Some(_) => !self.closing.load(std::sync::atomic::Ordering::Acquire),
        };
        let (response, conversation) = if owned {
            answer.unwrap_or_else(|| (denial(&pending.request), false))
        } else {
            (denial(&pending.request), false)
        };
        let result = self
            .answer_native(&pending, response, ANSWER_DEADLINE)
            .await;
        if result.is_ok()
            && conversation
            && let Some(key) = grant
        {
            let mut anchors = self.anchors.lock().await;
            if anchors.grants.len() < 1024 && !anchors.grants.contains(&key) {
                anchors.grants.push(key);
                let id = self.snapshot.lock().await.session_id.clone();
                if let Err(error) = anchors.save(self.journal.root(), &id) {
                    anchors.grants.pop();
                    self.emit(
                        Some(pending.turn.clone()),
                        SessionEventKind::Notice {
                            level: synchord_protocol::NoticeLevel::Warning,
                            text: format!(
                                "Allowed once. The choice for the rest of this conversation could not be saved: {error}"
                            ),
                        },
                    )
                    .await;
                }
            }
        }
        drop(_delivery);
        if let Err(error) = result {
            if pending.child.is_some() {
                // The subagent's answer was lost, not the conversation's turn:
                // it waits on, and is asked about again when it says so.
                let (child, index) = (
                    pending.child.as_ref().map(|(id, _)| id.clone()),
                    pending.index,
                );
                if let Some(child) = child {
                    self.interactions
                        .lock()
                        .await
                        .child_seen
                        .remove(&(child, index));
                }
                self.emit(
                    Some(pending.turn.clone()),
                    SessionEventKind::Notice {
                        level: synchord_protocol::NoticeLevel::Warning,
                        text: "Antigravity did not take the answer to its subagent's request"
                            .into(),
                    },
                )
                .await;
            } else {
                self.fail(&pending.turn, error).await;
            }
        }
    }

    async fn answer_native(
        &self,
        pending: &Pending,
        mut answer: Value,
        deadline: Duration,
    ) -> Result<(), String> {
        answer["trajectoryId"] = json!(pending.trajectory);
        answer["stepIndex"] = json!(pending.index);
        // A subagent is answered in its own conversation.
        let cascade = match &pending.child {
            Some((child, _)) => child.as_str(),
            None => &*self.native_id,
        };
        shared()
            .client()
            .await?
            .call_with_timeout(
                "HandleCascadeUserInteraction",
                &json!({"cascadeId":cascade,"interaction":answer}),
                deadline,
            )
            .await?;
        Ok(())
    }

    /// Drain first: a late UI response no longer owns a native wait. Denials
    /// are sent before CancelCascadeInvocation; every UI wait is withdrawn.
    pub(super) async fn reject_pending(&self, turn: &TurnId) {
        self.inputs.cancel_all().await;
        let pending = {
            let mut state = self.interactions.lock().await;
            let indices: Vec<_> = state
                .pending
                .iter()
                .filter(|(_, p)| &p.turn == turn)
                .map(|(i, _)| *i)
                .collect();
            indices
                .into_iter()
                .filter_map(|i| state.pending.remove(&i))
                .collect::<Vec<_>>()
        };
        let mut tasks = tokio::task::JoinSet::new();
        for pending in pending {
            pending.cancel.send_replace(true);
            let session = self.clone();
            tasks.spawn(async move {
                let _ = session
                    .answer_native(&pending, denial(&pending.request), REFUSAL_DEADLINE)
                    .await;
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    async fn interaction_answer(&self, pending: &Pending, already_allowed: bool) -> (Value, bool) {
        if let Some(question) = pending.request.get("askQuestion") {
            return (self.question(pending, question).await, false);
        }
        if let Some(request) = pending.request.get("elicitation") {
            return (self.elicitation(pending, request).await, false);
        }
        if is_own_mcp_interaction(&self.owned_mcp_servers, pending) {
            return (approval_answer(pending, true), false);
        }
        let mode = self.mode.lock().await.clone();
        let directories = self.directories.lock().await.clone();
        let runtime = shared();
        let home_folder = runtime.home_folder();
        let config_folder = runtime.config_folder();
        let builtin_folder = runtime.builtin_folder();
        let context = launch_options::TurnContext {
            workspace: Path::new(self.workspace.as_str()),
            directories: &directories,
            home_folder: &home_folder,
            config_folder: &config_folder,
            builtin_folder: &builtin_folder,
            state_folder: self.journal.root(),
        };
        let protected = launch_options::ProtectedWriteScope::resolve(context).await;
        if writes_state(&pending.request, &pending.step, &protected) {
            return (denial(&pending.request), false);
        }
        let protected_write_kind = (mode != "full-access")
            .then(|| protected_write_request_kind(&pending.request, &pending.step, &protected))
            .flatten();
        if already_allowed && protected_write_kind.is_none() {
            return (approval_answer(pending, true), false);
        }
        if answered_by_mode(&mode, &pending.request, &pending.step, context, &protected) {
            return (approval_answer(pending, true), false);
        }
        let Some(kind) = confirmation_kind(&pending.request) else {
            self.emit(
                Some(pending.turn.clone()),
                SessionEventKind::Notice {
                    level: synchord_protocol::NoticeLevel::Warning,
                    text: "Antigravity asked for something Synchord cannot show yet, so it was refused".into(),
                },
            )
            .await;
            return (denial(&pending.request), false);
        };
        let approval_id = ApprovalId::new();
        let cascade = match &pending.child {
            Some((child, _)) => child.as_str(),
            None => &*self.native_id,
        };
        let detail =
            match super::super::projection::tool_event(cascade, pending.index, &pending.step) {
                Some(SessionEventKind::ToolCall { detail, .. }) => detail,
                _ => None,
            };
        let reason = pending
            .request
            .pointer("/permission/reason")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.chars().take(8192).collect())
            .or_else(|| {
                protected_write_kind.map(|kind| match kind {
                    launch_options::ProtectedWriteKind::Customization => {
                        CUSTOMIZATION_WRITE_APPROVAL_REASON.to_owned()
                    }
                    launch_options::ProtectedWriteKind::Git => GIT_WRITE_APPROVAL_REASON.to_owned(),
                })
            });
        let detail = Some(ApprovalDetail {
            tool: detail.or_else(|| {
                Some(ToolDetail::Text {
                    input: crate::tool_text::json_described(&pending.request, 64 * 1024),
                    output: None,
                    images: None,
                })
            }),
            reason,
            subagent: pending.child.as_ref().and_then(|(_, name)| asker(name)),
            ..Default::default()
        });
        // What the model said it is doing, or what the server calls the
        // step; a kind's own name ("runCommand") is not words for a card.
        let title = pending
            .request
            .pointer("/permission/actionDescription")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .or_else(|| super::super::projection::summary(&pending.step))
            .unwrap_or_else(|| approval_title(kind))
            .chars()
            .take(512)
            .collect::<String>();
        // File-write conversation grants key only on path, not content, so
        // protected configuration and Git writes always ask once per write.
        let allow_conversation = protected_write_kind.is_none() && grant_key(pending).is_some();
        let mut options = vec![ApprovalOption {
            option_id: "allow_once".into(),
            label: "Allow once".into(),
        }];
        if allow_conversation {
            options.push(ApprovalOption {
                option_id: "allow_conversation".into(),
                label: "Allow this action in this conversation".into(),
            });
        }
        options.push(ApprovalOption {
            option_id: "deny".into(),
            label: "Deny".into(),
        });
        let request = ApprovalRequest {
            session_id: self.snapshot.lock().await.session_id.clone(),
            turn_id: pending.turn.clone(),
            approval_id: approval_id.clone(),
            title: title.clone(),
            options: options.clone(),
            detail: detail.clone(),
        };
        self.emit(
            Some(pending.turn.clone()),
            SessionEventKind::ApprovalRequested {
                approval_id: approval_id.clone(),
                title,
                options,
                detail,
            },
        )
        .await;
        // Dismiss even when the outer wait is dropped by cancellation/timeout.
        let notice = Dismiss {
            desktop: self.desktop.clone(),
            approval_id,
        };
        let response = self
            .desktop
            .call("approval.request", serde_json::to_value(request).unwrap())
            .await
            .ok()
            .and_then(|v| serde_json::from_value::<ApprovalResponse>(v).ok())
            .and_then(|r| r.option_id);
        drop(notice);
        let once = response.as_deref() == Some("allow_once");
        let conversation = allow_conversation && response.as_deref() == Some("allow_conversation");
        (approval_answer(pending, once || conversation), conversation)
    }

    async fn question(&self, pending: &Pending, question: &Value) -> Value {
        let Some((fields, questions)) = question_fields(question) else {
            return json!({"askQuestion":{"cancelled":true}});
        };
        let key = format!("antigravity-{}-{}", pending.trajectory, pending.index);
        let id = self.snapshot.lock().await.session_id.clone();
        let (inputs, input) = match &pending.child {
            None => (
                &self.inputs,
                self.inputs
                    .prepare(
                        key,
                        id,
                        pending.turn.clone(),
                        "Antigravity asks".into(),
                        fields,
                    )
                    .await,
            ),
            Some((_, name)) => (
                &self.child_inputs,
                self.child_inputs
                    .prepare_unbound(key, id, "Antigravity asks".into(), fields)
                    .await
                    .map(|input| input.asked_by_subagent(asker(name))),
            ),
        };
        let Some(input) = input else {
            return json!({"askQuestion":{"cancelled":true}});
        };
        let response = inputs.ask(&self.desktop, input).await;
        if response.action != UserInputAction::Accept {
            return json!({"askQuestion":{"cancelled":true}});
        }
        let rows: Vec<_> = questions
            .iter()
            .enumerate()
            .map(|(index, q)| {
                let key = format!("q{index}");
                let value = response.values.get(&key);
                let selected: Vec<&str> = if q["options"].as_array().is_none_or(|a| a.is_empty()) {
                    Vec::new()
                } else {
                    match value {
                        Some(Value::String(s)) => vec![s],
                        Some(Value::Array(rows)) => rows.iter().filter_map(Value::as_str).collect(),
                        _ => Vec::new(),
                    }
                };
                let write = response
                    .values
                    .get(&format!("q{index}_text"))
                    .and_then(Value::as_str)
                    .or_else(|| {
                        q["options"]
                            .as_array()
                            .is_none_or(|r| r.is_empty())
                            .then(|| value.and_then(Value::as_str))
                            .flatten()
                    });
                let mut row = json!({"question":q["question"],"selectedOptionIds":selected});
                if let Some(write) = write {
                    row["writeInResponse"] = json!(write);
                }
                row
            })
            .collect();
        json!({"askQuestion":{"responses":rows}})
    }

    async fn elicitation(&self, pending: &Pending, value: &Value) -> Value {
        let schema = value["requestedSchemaJson"]
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok());
        let request = json!({"mode":value["mode"],"message":value["message"],"url":value["url"],"requestedSchema":schema});
        let Some(form) = crate::user_input::elicitation(&request) else {
            return json!({"elicitation":{"action":"cancel"}});
        };
        let id = self.snapshot.lock().await.session_id.clone();
        let key = format!("antigravity-{}-{}", pending.trajectory, pending.index);
        let (inputs, input) = match &pending.child {
            None => (
                &self.inputs,
                self.inputs
                    .prepare(key, id, pending.turn.clone(), form.title, form.fields)
                    .await,
            ),
            Some((_, name)) => (
                &self.child_inputs,
                self.child_inputs
                    .prepare_unbound(key, id, form.title, form.fields)
                    .await
                    .map(|input| input.asked_by_subagent(asker(name))),
            ),
        };
        let Some(input) = input else {
            return json!({"elicitation":{"action":"cancel"}});
        };
        let input =
            input.asked_by_server(value["serverName"].as_str().map(str::to_owned), form.url);
        let response = inputs.ask(&self.desktop, input).await;
        let action = match response.action {
            UserInputAction::Accept => "accept",
            UserInputAction::Decline => "decline",
            UserInputAction::Cancel => "cancel",
        };
        json!({"elicitation":{"action":action,"contentJson":serde_json::to_string(&response.values).unwrap()}})
    }
}

/// The name a subagent is asked about by.
fn asker(name: &Option<String>) -> Option<String> {
    Some(
        name.clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "Subagent".into()),
    )
}

struct Dismiss {
    desktop: synchord_protocol::RpcClient,
    approval_id: ApprovalId,
}
impl Drop for Dismiss {
    fn drop(&mut self) {
        let desktop = self.desktop.clone();
        let id = self.approval_id.clone();
        tokio::spawn(async move {
            let _ = desktop
                .notify("approval.dismiss", json!({"approvalId":id}))
                .await;
        });
    }
}

fn confirmation_kind(request: &Value) -> Option<&'static str> {
    [
        "permission",
        "filePermission",
        "runCommand",
        "mcp",
        "readUrlContent",
        "openBrowserUrl",
        "sendCommandInput",
        "approvalInteraction",
    ]
    .into_iter()
    .find(|kind| request.get(kind).is_some())
}
/// Whether a request writes into Synchord's state directory, which is always
/// refused rather than auto-approved or presented for approval, in any
/// permission mode.
fn writes_state(
    request: &Value,
    step: &Value,
    protected: &launch_options::ProtectedWriteScope,
) -> bool {
    write_request_target(request, step)
        .is_some_and(|target| target_within_paths(&target, protected.state_paths()))
}

/// Full access lets the Agent act unasked: Synchord answers a confirmation
/// itself, once, as the person would. From the language server 2.31.0 a
/// command starts in the terminal sandbox whatever the project says
/// (`sandboxMode: false` no longer kept one out, where
/// 2.28.0 obeyed it), and one that has to leave the sandbox (`BypassSandbox`)
/// asks; asked of the person, that was every other command of a
/// conversation in a git worktree, whose `.git` lies outside it. A question
/// or a form still goes to the person.
///
/// `accept-edits` auto-approves only file reads and ordinary edits strictly
/// inside this conversation's workspace or added folders; writes into
/// Antigravity's customization directories, manifest-registered plugin
/// directories, Git configuration locations, commands, outside-folder files,
/// web fetches and external MCP tools always ask the person.
///
/// No mode answers a prompt raised by an `ask` permission rule
/// (`triggerSource.type == "TYPE_EFFECTIVE_GRANT"`), nor a write into
/// Synchord's state directory (`writes_state`).
fn answered_by_mode(
    mode: &str,
    request: &Value,
    step: &Value,
    context: launch_options::TurnContext<'_>,
    protected: &launch_options::ProtectedWriteScope,
) -> bool {
    if is_effective_grant_trigger(request) || writes_state(request, step, protected) {
        return false;
    }
    if mode == "full-access" {
        return confirmation_kind(request).is_some();
    }
    if mode == "accept-edits" {
        if protected_write_request_kind(request, step, protected).is_some() {
            return false;
        }
        return is_in_scope_file_request(request, step, context);
    }
    false
}

fn is_effective_grant_trigger(request: &Value) -> bool {
    request
        .pointer("/permission/triggerSource/type")
        .and_then(Value::as_str)
        == Some("TYPE_EFFECTIVE_GRANT")
}

fn is_read_only_file_step(step: &Value) -> bool {
    matches!(
        step["type"].as_str(),
        Some(
            "CORTEX_STEP_TYPE_VIEW_FILE"
                | "CORTEX_STEP_TYPE_VIEW_FILE_OUTLINE"
                | "CORTEX_STEP_TYPE_VIEW_CODE_ITEM"
                | "CORTEX_STEP_TYPE_VIEW_FILE_RANGE"
                | "CORTEX_STEP_TYPE_LIST_DIR"
                | "CORTEX_STEP_TYPE_FIND"
                | "CORTEX_STEP_TYPE_GREP_SEARCH"
        )
    )
}

/// Extract the Agent target path for a file-writing permission prompt
/// (`permission` with `write_file`/`edit_file`, or a non-read `filePermission`).
fn write_request_target(request: &Value, step: &Value) -> Option<String> {
    if let Some(permission) = request.get("permission") {
        let action = permission
            .pointer("/resource/action")
            .and_then(Value::as_str)?;
        if matches!(action, "write_file" | "edit_file") {
            let target = permission
                .pointer("/resource/target")
                .and_then(Value::as_str)?;
            return Some(
                super::super::policy::uri_path(target).unwrap_or_else(|| target.to_owned()),
            );
        }
        return None;
    }
    if !is_read_only_file_step(step)
        && let Some(uri) = request
            .pointer("/filePermission/absolutePathUri")
            .and_then(Value::as_str)
    {
        return super::super::policy::uri_path(uri);
    }
    None
}

/// Whether `request` is a file-write permission check targeting one of
/// Antigravity's customization/registered-plugin locations, a Git configuration
/// location, or any path with a `.git` segment, matched either by an
/// `effectiveGrants.ask` trigger detail or by the target path itself.
fn protected_write_request_kind(
    request: &Value,
    step: &Value,
    protected: &launch_options::ProtectedWriteScope,
) -> Option<launch_options::ProtectedWriteKind> {
    let target = write_request_target(request, step)?;
    if is_effective_grant_trigger(request)
        && let Some(detail) = request
            .pointer("/permission/triggerSource/detail")
            .and_then(Value::as_str)
    {
        if protected.git_grants().iter().any(|rule| rule == detail) {
            return Some(launch_options::ProtectedWriteKind::Git);
        }
        if protected
            .customization_grants()
            .iter()
            .any(|rule| rule == detail)
        {
            return Some(launch_options::ProtectedWriteKind::Customization);
        }
    }
    if path_has_git_segment(&target) || target_within_paths(&target, protected.git_paths()) {
        return Some(launch_options::ProtectedWriteKind::Git);
    }
    if target_within_paths(&target, protected.customization_paths()) {
        return Some(launch_options::ProtectedWriteKind::Customization);
    }
    None
}

fn raw_has_git_segment(path: &str) -> bool {
    let is_git = |segment: &str| {
        segment
            .trim_end_matches(['.', ' '])
            .eq_ignore_ascii_case(".git")
    };
    if let Some(segments) = normalized_agent_segments(path) {
        return segments.iter().skip(1).any(|segment| is_git(segment));
    }
    path.split(['/', '\\']).any(is_git)
}

fn path_has_git_segment(path: &str) -> bool {
    if raw_has_git_segment(path) {
        return true;
    }
    let candidate = Path::new(path);
    if candidate.is_absolute()
        && let Some(canonical) = launch_options::resolve_canonical_path(candidate)
        && let Some(text) = canonical.to_str()
    {
        return raw_has_git_segment(text);
    }
    false
}

fn target_within_paths(target: &str, roots: &[PathBuf]) -> bool {
    let lexical_match = normalized_agent_segments(target).is_some_and(|target_segments| {
        roots
            .iter()
            .filter_map(|dir| dir.to_str().and_then(normalized_agent_segments))
            .any(|root| segments_within_root(&target_segments, &root))
    });
    if lexical_match {
        return true;
    }
    let target_path = Path::new(target);
    if target_path.is_absolute()
        && let Some(canon_target) = launch_options::resolve_canonical_path(target_path)
        && let Some(canon_segments) = canon_target.to_str().and_then(normalized_agent_segments)
    {
        return roots.iter().any(|dir| {
            let direct = dir
                .to_str()
                .and_then(normalized_agent_segments)
                .is_some_and(|root| segments_within_root(&canon_segments, &root));
            let resolved = dir.is_absolute()
                && launch_options::resolve_canonical_path(dir)
                    .and_then(|c| c.to_str().and_then(normalized_agent_segments))
                    .is_some_and(|root| segments_within_root(&canon_segments, &root));
            direct || resolved
        });
    }
    false
}

fn target_within_allowed_roots(target: &str, context: launch_options::TurnContext<'_>) -> bool {
    let Some(target_segments) = normalized_agent_segments(target) else {
        return false;
    };
    let mut roots: Vec<&Path> = Vec::with_capacity(1 + context.directories.len());
    roots.push(context.workspace);
    roots.extend(context.directories.iter().map(Path::new));
    let lexical_ok = roots
        .iter()
        .filter_map(|root| root.to_str().and_then(normalized_agent_segments))
        .any(|root| segments_within_root(&target_segments, &root));
    if !lexical_ok {
        return false;
    }
    let target_path = Path::new(target);
    if target_path.is_absolute()
        && let Some(canon_target) = launch_options::resolve_canonical_path(target_path)
        && let Some(canon_segments) = canon_target.to_str().and_then(normalized_agent_segments)
    {
        let canonical_roots: Vec<Vec<String>> = roots
            .iter()
            .filter(|root| root.is_absolute())
            .filter_map(|root| launch_options::resolve_canonical_path(root))
            .filter_map(|root| root.to_str().and_then(normalized_agent_segments))
            .collect();
        if !canonical_roots.is_empty() {
            return canonical_roots
                .iter()
                .any(|root| segments_within_root(&canon_segments, root));
        }
    }
    true
}

fn segments_within_root(target: &[String], root: &[String]) -> bool {
    if target.len() < root.len() {
        return false;
    }
    let case_insensitive = root.first().is_some_and(|prefix| prefix != "/");
    if case_insensitive {
        target[..root.len()]
            .iter()
            .zip(root)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
    } else {
        target[..root.len()] == root[..]
    }
}

fn is_in_scope_file_request(
    request: &Value,
    step: &Value,
    context: launch_options::TurnContext<'_>,
) -> bool {
    if let Some(permission) = request.get("permission") {
        let action = permission
            .pointer("/resource/action")
            .and_then(Value::as_str);
        if matches!(action, Some("write_file" | "edit_file" | "read_file"))
            && let Some(target) = permission
                .pointer("/resource/target")
                .and_then(Value::as_str)
        {
            let path = super::super::policy::uri_path(target).unwrap_or_else(|| target.to_owned());
            return target_within_allowed_roots(&path, context);
        }
        return false;
    }
    let _ = step;
    if let Some(uri) = request
        .pointer("/filePermission/absolutePathUri")
        .and_then(Value::as_str)
        && let Some(path) = super::super::policy::uri_path(uri)
    {
        return target_within_allowed_roots(&path, context);
    }
    false
}

/// Platform-neutral lexical path segments for an absolute Agent path, rejecting
/// relative paths, NUL/control characters, and any `..` traversal segment.
fn normalized_agent_segments(path: &str) -> Option<Vec<String>> {
    if path.is_empty() || path.chars().any(char::is_control) {
        return None;
    }
    let (prefix, rest) = if let Some(rest) = path.strip_prefix('/') {
        ("/".to_owned(), rest)
    } else if super::super::policy::is_windows_drive(path) {
        (path[..2].to_ascii_lowercase(), &path[3..])
    } else if let Some(rest) = path.strip_prefix(r"\\") {
        (r"\\".to_owned(), rest)
    } else {
        // A root on the current drive, as `/` is on Windows: a path cleaned
        // there (`Path::components`) comes back with `\` where it had `/`.
        let rest = path.strip_prefix('\\')?;
        ("/".to_owned(), rest)
    };
    let mut segments = vec![prefix];
    for part in rest.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => return None,
            segment => segments.push(segment.to_owned()),
        }
    }
    Some(segments)
}

/// Synchord's own per-conversation MCP servers (`synchord_browser-<nonce>`,
/// `synchord_windows-<nonce>`, `synchord_team-<nonce>`) own their own approvals
/// (desktop tool cards or none in full access; internal team calls),
/// so Antigravity must not pop a second approval card for them. Matches ONLY
/// the exact nonced server names generated for this session.
fn is_own_mcp_interaction(owned_servers: &[String], pending: &Pending) -> bool {
    if owned_servers.is_empty() {
        return false;
    }
    if pending
        .request
        .pointer("/permission/resource/action")
        .and_then(Value::as_str)
        == Some("mcp")
        && let Some(target) = pending
            .request
            .pointer("/permission/resource/target")
            .and_then(Value::as_str)
    {
        return owned_servers.iter().any(|server| {
            target == server
                || target
                    .strip_prefix(server.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        });
    }
    if pending.request.get("mcp").is_some()
        && let Some(server_name) = pending
            .step
            .pointer("/mcpTool/serverName")
            .and_then(Value::as_str)
    {
        return owned_servers.iter().any(|server| server == server_name);
    }
    false
}
fn approval_title(kind: &str) -> &'static str {
    match kind {
        "filePermission" => "Antigravity wants to reach a file",
        "runCommand" | "sendCommandInput" => "Antigravity wants to run a command",
        "mcp" => "Antigravity wants to call an MCP tool",
        "readUrlContent" | "openBrowserUrl" => "Antigravity wants to open a web page",
        _ => "Antigravity asks for approval",
    }
}
fn denial(request: &Value) -> Value {
    if request.get("askQuestion").is_some() {
        return json!({"askQuestion":{"cancelled":true}});
    }
    if request.get("elicitation").is_some() {
        return json!({"elicitation":{"action":"cancel"}});
    }
    let kind = confirmation_kind(request)
        .or_else(|| {
            request
                .as_object()
                .and_then(|o| o.keys().next().map(String::as_str))
        })
        .unwrap_or("approvalInteraction");
    if kind == "permission" {
        json!({kind:{"allow":false,"scope":"PERMISSION_SCOPE_ONCE"}})
    } else if kind == "filePermission" {
        json!({kind:{"allow":false,"scope":"PERMISSION_SCOPE_ONCE","absolutePathUri":request[kind]["absolutePathUri"]}})
    } else {
        json!({kind:{"confirm":false}})
    }
}
fn approval_answer(pending: &Pending, allow: bool) -> Value {
    let kind = confirmation_kind(&pending.request).unwrap_or("approvalInteraction");
    // Native ONCE plus a Synchord-owned exact-action conversation grant avoids
    // persistGrants and every workspace/global scope or shared config write.
    if kind == "permission" {
        json!({kind:{"allow":allow,"scope":"PERMISSION_SCOPE_ONCE","sandboxOverride":allow&&pending.step.pointer("/runCommand/sandboxOverride").and_then(Value::as_bool)==Some(true)}})
    } else if kind == "filePermission" {
        json!({kind:{"allow":allow,"scope":"PERMISSION_SCOPE_ONCE","absolutePathUri":pending.request[kind]["absolutePathUri"]}})
    } else {
        json!({kind:{"confirm":allow}})
    }
}
fn grant_key(pending: &Pending) -> Option<String> {
    let request = &pending.request;
    let kind = confirmation_kind(request)?;
    let target = match kind {
        "permission" => request.pointer("/permission/resource")?.clone(),
        "filePermission" => {
            json!({"uri":request["filePermission"]["absolutePathUri"],"directory":request["filePermission"]["isDirectory"],"operation":pending.step["type"]})
        }
        "runCommand" => {
            json!({"command":pending.step.pointer("/runCommand/commandLine")?,"cwd":pending.step.pointer("/runCommand/cwd"),"sandboxOverride":pending.step.pointer("/runCommand/sandboxOverride").and_then(Value::as_bool).unwrap_or(false)})
        }
        "mcp" => {
            json!({"server":pending.step.pointer("/mcpTool/serverName")?,"call":pending.step.pointer("/mcpTool/toolCall")?})
        }
        _ => return None,
    };
    let bytes=serde_json::to_vec(&json!({"kind":kind,"target":target,"cwd":pending.step.pointer("/runCommand/cwd"),"sandboxOverride":pending.step.pointer("/runCommand/sandboxOverride")})).ok()?;
    Some(
        ring::digest::digest(&ring::digest::SHA256, &bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}
fn question_fields(request: &Value) -> Option<(Vec<InputField>, Vec<Value>)> {
    let questions = request["questions"].as_array()?.clone();
    if questions.is_empty() || questions.len() > 16 {
        return None;
    }
    let mut fields = Vec::new();
    for (index, q) in questions.iter().enumerate() {
        let title = q["question"].as_str()?.to_owned();
        if title.len() > 8192 {
            return None;
        }
        let options = q["options"].as_array().cloned().unwrap_or_default();
        if options.len() > 32 {
            return None;
        }
        let choices: Option<Vec<_>> = options
            .iter()
            .map(|o| {
                let id = o["id"].as_str()?;
                let label = o["text"].as_str()?;
                if id.is_empty() || id.len() > 512 || label.len() > 4096 {
                    return None;
                }
                Some(InputChoice {
                    value: id.into(),
                    label: label.into(),
                    description: String::new(),
                    preview: None,
                })
            })
            .collect();
        let id = format!("q{index}");
        let has_options = !options.is_empty();
        let field = InputField {
            id: id.clone(),
            label: title.clone(),
            description: String::new(),
            kind: if !has_options {
                InputFieldKind::Text
            } else if q["isMultiSelect"].as_bool() == Some(true) {
                InputFieldKind::MultiSelect
            } else {
                InputFieldKind::SingleSelect
            },
            required: true,
            choices: choices?,
            minimum: None,
            maximum: None,
            min_length: None,
            max_length: Some(8192),
            alternative_to: None,
            min_items: has_options.then_some(1),
            max_items: has_options.then_some(32),
        };
        if has_options {
            fields.push(InputField {
                id: format!("{id}_text"),
                label: format!("{title} (your words)"),
                kind: InputFieldKind::Text,
                required: false,
                choices: Vec::new(),
                alternative_to: Some(id),
                min_items: None,
                max_items: None,
                ..field.clone()
            });
        }
        fields.push(field);
    }
    Some((fields, questions))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the language server 2.31.0 asked when a command had to leave its
    /// sandbox.
    fn bypass() -> Value {
        json!({"permission":{"resource":{"action":"command","target":"git status --short"},
            "persistSuggestionType":"PERSIST_SUGGESTION_TYPE_SUGGESTED","suggestedPersistPattern":"git status",
            "actionDescription":"Check git status","triggerSource":{"type":"TYPE_DEFAULT_FALLBACK"},"shellName":"bash"}})
    }

    fn test_context<'a>(
        workspace: &'a str,
        directories: &'a [String],
    ) -> launch_options::TurnContext<'a> {
        launch_options::TurnContext {
            workspace: Path::new(workspace),
            directories,
            home_folder: Path::new("/home/u"),
            config_folder: Path::new("/home/u/.gemini/config"),
            builtin_folder: Path::new("/home/u/.gemini/antigravity-synchord/builtin"),
            state_folder: Path::new("/home/u/.local/state/synchord"),
        }
    }

    #[test]
    fn full_access_answers_a_confirmation_and_never_a_question() {
        let extra = vec!["/work/extra".to_owned()];
        let ctx = test_context("/work/repo", &extra);
        let protected = launch_options::ProtectedWriteScope::resolve_sync(ctx);
        let empty_step = json!({});
        for request in [
            bypass(),
            json!({"runCommand":{}}),
            json!({"filePermission":{"absolutePathUri":"file:///etc/hosts","isDirectory":false}}),
            json!({"mcp":{}}),
            json!({"openBrowserUrl":{}}),
        ] {
            assert!(
                answered_by_mode("full-access", &request, &empty_step, ctx, &protected),
                "{request}"
            );
            assert!(
                !answered_by_mode("always-approve", &request, &empty_step, ctx, &protected),
                "{request}"
            );
            assert!(
                !answered_by_mode("auto", &request, &empty_step, ctx, &protected),
                "{request}"
            );
            assert!(
                !answered_by_mode("accept-edits", &request, &empty_step, ctx, &protected),
                "{request}"
            );
            assert!(
                !answered_by_mode("ask", &request, &empty_step, ctx, &protected),
                "{request}"
            );
        }
        assert!(!answered_by_mode(
            "full-access",
            &json!({"askQuestion":{"question":"Which one?"}}),
            &empty_step,
            ctx,
            &protected
        ));
        assert!(!answered_by_mode(
            "full-access",
            &json!({"elicitation":{"message":"Your name?"}}),
            &empty_step,
            ctx,
            &protected
        ));
        // Even in full-access, writes into Synchord's own state directory are refused.
        let state_write = json!({"permission":{"resource":{"action":"write_file","target":"/home/u/.local/state/synchord/session-tool-restrictions/s.json"}}});
        assert!(writes_state(&state_write, &empty_step, &protected));
        assert!(!answered_by_mode(
            "full-access",
            &state_write,
            &empty_step,
            ctx,
            &protected
        ));
    }

    #[test]
    fn accept_edits_answers_only_in_scope_file_requests_and_never_commands_or_escapes() {
        let extra = vec!["/work/extra".to_owned()];
        let ctx = test_context("/work/repo", &extra);
        let protected = launch_options::ProtectedWriteScope::resolve_sync(ctx);
        let empty_step = json!({});
        for allowed in [
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/src/lib.rs"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/.gitignore"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/.gitattributes"}}}),
            json!({"permission":{"resource":{"action":"read_file","target":"/work/extra/notes.md"}}}),
            json!({"permission":{"resource":{"action":"read_file","target":"/work/repo/.agents/hooks.json"}}}),
            json!({"permission":{"resource":{"action":"read_file","target":"/work/repo/.git/config"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"file:///work/repo/a.txt"}}}),
            json!({"filePermission":{"absolutePathUri":"file:///work/extra/b.txt","isDirectory":false}}),
        ] {
            assert!(
                answered_by_mode("accept-edits", &allowed, &empty_step, ctx, &protected),
                "{allowed}"
            );
            assert!(
                !answered_by_mode("ask", &allowed, &empty_step, ctx, &protected),
                "{allowed}"
            );
        }
        for asked in [
            bypass(),
            json!({"permission":{"resource":{"action":"command","target":"echo hi"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/other/out.txt"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo-other/out.txt"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/../outside.txt"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"relative/a.txt"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/.agents/hooks.json"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/.agent/hooks.json"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/_agents/hooks.json"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/_agent/hooks.json"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/extra/.agents/plugins/p/hooks.json"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/.git/config"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/extra/.git/hooks/pre-commit"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/other/repo/.git/config"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/home/u/.gitconfig"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/home/u/.config/git/config"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/home/u/.config/git/attributes"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/home/u/.gemini/config/config.json"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/home/u/.gemini/antigravity-synchord/builtin/x.json"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/.agents/hooks.json"},
                "triggerSource":{"type":"TYPE_EFFECTIVE_GRANT","detail":"write_file(.agents)"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/tmp/worktree-1/.agents/hooks.json"},
                "triggerSource":{"type":"TYPE_EFFECTIVE_GRANT","detail":"write_file(.agents)"}}}),
            json!({"permission":{"resource":{"action":"write_file","target":"/tmp/worktree-1/.git/config"},
                "triggerSource":{"type":"TYPE_EFFECTIVE_GRANT","detail":"write_file(.git)"}}}),
            json!({"permission":{"resource":{"action":"mcp","target":"foreign/tool"}}}),
            json!({"permission":{"resource":{"action":"read_url","target":"https://example.com"}}}),
            json!({"filePermission":{"absolutePathUri":"file:///work/outside/out.txt","isDirectory":false}}),
            json!({"runCommand":{}}),
            json!({"askQuestion":{"question":"Which one?"}}),
        ] {
            assert!(
                !answered_by_mode("accept-edits", &asked, &empty_step, ctx, &protected),
                "{asked}"
            );
        }
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/.agents/hooks.json"}}}),
                &empty_step,
                &protected,
            ),
            Some(launch_options::ProtectedWriteKind::Customization)
        );
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":"/tmp/worktree-1/.agents/hooks.json"},
                    "triggerSource":{"type":"TYPE_EFFECTIVE_GRANT","detail":"write_file(.agents)"}}}),
                &empty_step,
                &protected,
            ),
            Some(launch_options::ProtectedWriteKind::Customization)
        );
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/.git/config"}}}),
                &empty_step,
                &protected,
            ),
            Some(launch_options::ProtectedWriteKind::Git)
        );
        // Any write outside workspace containing a `.git` path segment is classified as Git.
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":"/elsewhere/fake/.git/config"}}}),
                &empty_step,
                &protected,
            ),
            Some(launch_options::ProtectedWriteKind::Git)
        );
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":"/elsewhere/fake/.git"}}}),
                &empty_step,
                &protected,
            ),
            Some(launch_options::ProtectedWriteKind::Git)
        );
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":"/home/u/.gitconfig"}}}),
                &empty_step,
                &protected,
            ),
            Some(launch_options::ProtectedWriteKind::Git)
        );
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":"/home/u/.config/git/attributes"}}}),
                &empty_step,
                &protected,
            ),
            Some(launch_options::ProtectedWriteKind::Git)
        );
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":"/tmp/worktree-1/.git/config"},
                    "triggerSource":{"type":"TYPE_EFFECTIVE_GRANT","detail":"write_file(.git)"}}}),
                &empty_step,
                &protected,
            ),
            Some(launch_options::ProtectedWriteKind::Git)
        );
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"read_file","target":"/work/repo/.agents/hooks.json"}}}),
                &empty_step,
                &protected,
            ),
            None
        );
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/src/lib.rs"}}}),
                &empty_step,
                &protected,
            ),
            None
        );
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":"/work/repo/.gitignore"}}}),
                &empty_step,
                &protected,
            ),
            None
        );

        let win_ctx = test_context(r"C:\work\repo", &[]);
        let win_protected = launch_options::ProtectedWriteScope::resolve_sync(win_ctx);
        assert!(answered_by_mode(
            "accept-edits",
            &json!({"permission":{"resource":{"action":"write_file","target":r"C:\work\repo\a.txt"}}}),
            &empty_step,
            win_ctx,
            &win_protected
        ));
        assert!(!answered_by_mode(
            "accept-edits",
            &json!({"permission":{"resource":{"action":"write_file","target":r"C:\work\repo\.AGENTS\hooks.json"}}}),
            &empty_step,
            win_ctx,
            &win_protected
        ));
        assert!(!answered_by_mode(
            "accept-edits",
            &json!({"permission":{"resource":{"action":"write_file","target":r"C:\work\repo\.GIT\config"}}}),
            &empty_step,
            win_ctx,
            &win_protected
        ));
        assert_eq!(
            protected_write_request_kind(
                &json!({"permission":{"resource":{"action":"write_file","target":r"D:\other\.GIT\hooks\pre-commit"}}}),
                &empty_step,
                &win_protected,
            ),
            Some(launch_options::ProtectedWriteKind::Git)
        );
        // A submodule's pointer file, at any depth and as Windows reads its name.
        for pointer in [r"C:\work\repo\sub\.git", r"C:\work\repo\sub\.GIT."] {
            assert_eq!(
                protected_write_request_kind(
                    &json!({"permission":{"resource":{"action":"write_file","target":pointer}}}),
                    &empty_step,
                    &win_protected,
                ),
                Some(launch_options::ProtectedWriteKind::Git),
                "{pointer}"
            );
        }
        assert!(!answered_by_mode(
            "accept-edits",
            &json!({"permission":{"resource":{"action":"write_file","target":r"C:\work\other\a.txt"}}}),
            &empty_step,
            win_ctx,
            &win_protected
        ));
    }

    /// Fails today. A rule the person wrote under `ask`
    /// (`agent.permissions.change`, kept in `globalPermissionGrants.ask`) makes
    /// the language server ask with `triggerSource.type`
    /// `TYPE_EFFECTIVE_GRANT` and the rule in `detail` (the shape measured on
    /// 2.34.0 for `effectiveGrants.ask`). The mode must not answer that for
    /// them: it is the one question they asked to be asked.
    #[test]
    fn a_question_the_persons_own_ask_rule_raised_goes_to_the_person() {
        let ctx = test_context("/work/repo", &[]);
        let protected = launch_options::ProtectedWriteScope::resolve_sync(ctx);
        let empty_step = json!({});
        let push = json!({"permission":{"resource":{"action":"command","target":"git push origin main"},
            "actionDescription":"Push the branch",
            "triggerSource":{"type":"TYPE_EFFECTIVE_GRANT","detail":"command(git push)"},"shellName":"bash"}});
        let env = json!({"permission":{"resource":{"action":"write_file","target":"file:///work/repo/.env"},
            "triggerSource":{"type":"TYPE_EFFECTIVE_GRANT","detail":"write_file(/work/repo/.env)"}}});
        let answered_for_them: Vec<&str> = [
            ("Full access, command(git push)", "full-access", &push),
            (
                "Full access, write_file(/work/repo/.env)",
                "full-access",
                &env,
            ),
            (
                "Accept edits, write_file(/work/repo/.env)",
                "accept-edits",
                &env,
            ),
        ]
        .into_iter()
        .filter(|(_, mode, request)| answered_by_mode(mode, request, &empty_step, ctx, &protected))
        .map(|(name, _, _)| name)
        .collect();
        assert!(
            answered_for_them.is_empty(),
            "the mode answered what the person's own ask rule raised: {answered_for_them:?}"
        );
        // What the mode exists for stays answered: the sandbox fallback.
        assert!(answered_by_mode(
            "full-access",
            &bypass(),
            &empty_step,
            ctx,
            &protected
        ));
    }

    #[test]
    fn the_answer_lets_the_command_leave_the_sandbox_once() {
        let (cancel, _wait) = watch::channel(false);
        let pending = Pending {
            ticket: uuid::Uuid::new_v4(),
            turn: TurnId::new(),
            trajectory: "trajectory".into(),
            index: 4,
            request: bypass(),
            step: json!({"type":"CORTEX_STEP_TYPE_RUN_COMMAND","runCommand":{"commandLine":"git status --short"}}),
            cancel,
            child: None,
        };
        // As the person's own approval of it was answered, and the command
        // then ran outside the sandbox (exit 0).
        assert_eq!(
            approval_answer(&pending, true),
            json!({"permission":{"allow":true,"scope":"PERMISSION_SCOPE_ONCE","sandboxOverride":false}})
        );
    }

    #[test]
    fn own_mcp_interaction_matches_only_this_sessions_exact_nonced_servers() {
        let (cancel, _wait) = watch::channel(false);
        let owned = vec![
            "synchord_browser-0123456789abcdef0123456789abcdef".to_owned(),
            "synchord_team-fedcba9876543210fedcba9876543210".to_owned(),
        ];
        let mk_pending = |request: Value, step: Value| Pending {
            ticket: uuid::Uuid::new_v4(),
            turn: TurnId::new(),
            trajectory: "trajectory".into(),
            index: 1,
            request,
            step,
            cancel: cancel.clone(),
            child: None,
        };

        let own_perm = mk_pending(
            json!({"permission":{"resource":{"action":"mcp","target":"synchord_browser-0123456789abcdef0123456789abcdef/synchord_browser"}}}),
            json!({"type":"CORTEX_STEP_TYPE_GENERIC"}),
        );
        assert!(is_own_mcp_interaction(&owned, &own_perm));

        let own_team_perm = mk_pending(
            json!({"permission":{"resource":{"action":"mcp","target":"synchord_team-fedcba9876543210fedcba9876543210/synchord_team"}}}),
            json!({"type":"CORTEX_STEP_TYPE_GENERIC"}),
        );
        assert!(is_own_mcp_interaction(&owned, &own_team_perm));

        let own_mcp = mk_pending(
            json!({"mcp":{}}),
            json!({"type":"CORTEX_STEP_TYPE_MCP_TOOL","mcpTool":{"serverName":"synchord_team-fedcba9876543210fedcba9876543210"}}),
        );
        assert!(is_own_mcp_interaction(&owned, &own_mcp));

        let foreign_same_prefix = mk_pending(
            json!({"permission":{"resource":{"action":"mcp","target":"synchord_browser-0123456789abcdef0123456789abcdef-evil/synchord_browser"}}}),
            json!({"type":"CORTEX_STEP_TYPE_GENERIC"}),
        );
        assert!(!is_own_mcp_interaction(&owned, &foreign_same_prefix));

        let foreign_unnonced = mk_pending(
            json!({"permission":{"resource":{"action":"mcp","target":"synchord_browser/synchord_browser"}}}),
            json!({"type":"CORTEX_STEP_TYPE_GENERIC"}),
        );
        assert!(!is_own_mcp_interaction(&owned, &foreign_unnonced));

        let foreign_mcp_step = mk_pending(
            json!({"mcp":{}}),
            json!({"type":"CORTEX_STEP_TYPE_MCP_TOOL","mcpTool":{"serverName":"other-server"}}),
        );
        assert!(!is_own_mcp_interaction(&owned, &foreign_mcp_step));
    }

    #[test]
    fn home_agents_skills_writes_are_marked_as_customization_and_not_auto_approved_in_accept_edits()
    {
        let added = vec!["/home/u/.agents/skills".to_owned()];
        let ctx = test_context("/work/repo", &added);
        let protected = launch_options::ProtectedWriteScope::resolve_sync(ctx);
        let step = json!({"type": "CORTEX_STEP_TYPE_CODE_ACTION"});
        let new_skill_req = json!({
            "permission": {
                "resource": {
                    "action": "write_file",
                    "target": "file:///home/u/.agents/skills/custom/SKILL.md"
                }
            }
        });
        let legacy_skill_req = json!({
            "permission": {
                "resource": {
                    "action": "write_file",
                    "target": "file:///home/u/.gemini/config/skills/custom/SKILL.md"
                }
            }
        });

        for req in [&new_skill_req, &legacy_skill_req] {
            assert_eq!(
                protected_write_request_kind(req, &step, &protected),
                Some(launch_options::ProtectedWriteKind::Customization)
            );
            assert!(
                !answered_by_mode("accept-edits", req, &step, ctx, &protected),
                "accept-edits must ask before writing global skill path: {req}"
            );
            assert!(
                answered_by_mode("full-access", req, &step, ctx, &protected),
                "full-access still leaves global skill writes unasked when no user ask rule fires: {req}"
            );
        }
    }
}
