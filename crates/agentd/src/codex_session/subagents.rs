//! Passive, parent-scoped reads on the existing app-server (Codex 0.157.1).
mod models;
mod projection;
pub(super) use models::Models;

use synchord_protocol::{ListSubagentsResponse, ReadSubagentResponse, SubagentSummary};

use super::*;
use projection::{item_tail, summary};

const MAX_CHILDREN: usize = 50;
const MAX_ANCESTORS: usize = 16;
const MAX_ITEMS: usize = 100;

fn id(value: &Value, key: &str) -> Result<String, String> {
    let text = value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Codex omitted {key} from its subagent response."))?;
    crate::native_history::validate_opaque(text, key, 256)?;
    Ok(text.into())
}

fn parent_id(thread: &Value) -> Result<String, String> {
    let parent = id(thread, "parentThreadId")?;
    // A fork or a matching /root/... path is not evidence of spawn ownership.
    if thread
        .pointer("/source/subAgent/thread_spawn/parent_thread_id")
        .and_then(Value::as_str)
        != Some(parent.as_str())
    {
        return Err("Codex did not confirm this thread's subagent parent.".into());
    }
    Ok(parent)
}

fn page(value: &Value, maximum: usize) -> Result<(&Vec<Value>, bool), String> {
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or("Codex omitted the subagent read's data.")?;
    if data.len() > maximum {
        return Err("Codex returned an oversized subagent page.".into());
    }
    let omitted = match value.get("nextCursor") {
        None | Some(Value::Null) => false,
        Some(Value::String(cursor)) if !cursor.is_empty() => true,
        _ => return Err("Codex returned an invalid subagent page cursor.".into()),
    };
    Ok((data, omitted))
}

impl CodexSession {
    /// A tool caller must be a native spawn descendant, not a routed fork or
    /// an inferred sibling. Inspect metadata without resuming another thread.
    pub(super) async fn desktop_subagent_label(&self, thread_id: &str) -> Result<String, String> {
        let thread = self.subagent_metadata(thread_id).await?;
        self.verify_descendant(&thread, &mut HashMap::new()).await?;
        let row = summary(&thread)?;
        Ok(row.agent_path.or(row.name).unwrap_or(row.id))
    }

    async fn subagents_live(&self) -> Result<(), String> {
        if self.closing.load(Ordering::Relaxed)
            || !self.hold.host().running()
            || !crate::runtime_is_live(&self.snapshot.lock().await.runtime)
        {
            return Err("Subagent views require a running Codex conversation.".into());
        }
        Ok(())
    }

    async fn subagent_request(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(3), self.rpc.call(method, params))
            .await
            .map_err(|_| format!("Codex {method} timed out while reading subagents."))?
            .map_err(|e| format!("Codex {method} could not read subagents: {e}"))
    }

    async fn subagent_metadata(&self, thread_id: &str) -> Result<Value, String> {
        let result = self
            .subagent_request(
                "thread/read",
                json!({
                    "threadId":thread_id, "includeTurns":false
                }),
            )
            .await?;
        let thread = result
            .get("thread")
            .ok_or("Codex omitted the subagent thread.")?;
        if id(thread, "id")? != thread_id {
            return Err("Codex returned a different subagent thread.".into());
        }
        Ok(thread.clone())
    }

    async fn verify_descendant(
        &self,
        thread: &Value,
        cache: &mut HashMap<String, Value>,
    ) -> Result<(), String> {
        let mut current = thread.clone();
        let mut seen = HashSet::new();
        for _ in 0..MAX_ANCESTORS {
            let current_id = id(&current, "id")?;
            if current_id == self.native_thread_id.as_ref() || !seen.insert(current_id) {
                return Err("The requested thread is not a child of this conversation.".into());
            }
            let parent = parent_id(&current)?;
            if parent == self.native_thread_id.as_ref() {
                return Ok(());
            }
            current = if let Some(known) = cache.get(&parent) {
                known.clone()
            } else {
                let value = self.subagent_metadata(&parent).await?;
                cache.insert(parent, value.clone());
                value
            };
        }
        Err("The subagent ancestry exceeds the supported depth.".into())
    }

    async fn subagent_items(
        &self,
        thread_id: &str,
        limit: usize,
        text_limit: usize,
    ) -> Result<(Vec<synchord_protocol::SubagentItem>, bool), String> {
        let result = self
            .subagent_request(
                "thread/items/list",
                json!({
                    "threadId":thread_id, "limit":limit, "sortDirection":"desc"
                }),
            )
            .await?;
        let (data, omitted) = page(&result, limit)?;
        item_tail(data, omitted, text_limit)
    }

    pub(crate) async fn list_subagents(&self) -> Result<ListSubagentsResponse, String> {
        self.subagents_live().await?;
        let result = self
            .subagent_request(
                "thread/list",
                json!({
                    "ancestorThreadId":self.native_thread_id.as_ref(),
                    "sourceKinds":["subAgentThreadSpawn"], "modelProviders":[],
                    "useStateDbOnly":true, "archived":false,
                    "limit":MAX_CHILDREN, "sortKey":"updated_at", "sortDirection":"desc"
                }),
            )
            .await?;
        let (data, subagents_omitted) = page(&result, MAX_CHILDREN)?;
        let mut cache = HashMap::new();
        for thread in data {
            let thread_id = id(thread, "id")?;
            if cache.insert(thread_id, thread.clone()).is_some() {
                return Err("Codex returned a duplicate subagent.".into());
            }
        }
        let mut subagents = vec![];
        for thread in data {
            self.verify_descendant(thread, &mut cache).await?;
            let mut row = summary(thread)?;
            self.subagent_models.lock().await.fill(&mut row);
            match self.subagent_items(&row.id, 20, 1024).await {
                Ok((items, omitted)) => set_last_message(&mut row, &items, omitted),
                Err(error) => {
                    row.last_message_unavailable_reason = Some(projection::clip(&error, 512).0)
                }
            }
            subagents.push(row);
        }
        Ok(ListSubagentsResponse {
            subagents,
            subagents_omitted,
        })
    }

    pub(crate) async fn read_subagent(
        &self,
        thread_id: &str,
    ) -> Result<ReadSubagentResponse, String> {
        self.subagents_live().await?;
        if thread_id == self.native_thread_id.as_ref() {
            return Err("The parent conversation is not its own subagent.".into());
        }
        let thread = self.subagent_metadata(thread_id).await?;
        self.verify_descendant(&thread, &mut HashMap::new()).await?;
        // No native resume/subscription and no Synchord session, focus or journal.
        let (items, items_omitted) = self.subagent_items(thread_id, MAX_ITEMS, 4096).await?;
        let mut subagent = summary(&thread)?;
        self.subagent_models.lock().await.fill(&mut subagent);
        set_last_message(&mut subagent, &items, items_omitted);
        Ok(ReadSubagentResponse {
            subagent,
            items,
            items_omitted,
        })
    }
}

fn set_last_message(
    summary: &mut SubagentSummary,
    items: &[synchord_protocol::SubagentItem],
    omitted: bool,
) {
    use synchord_protocol::SubagentItemKind;
    summary.last_message = items
        .iter()
        .rev()
        .find(|item| {
            matches!(
                item.kind,
                SubagentItemKind::UserMessage | SubagentItemKind::AssistantMessage
            )
        })
        .cloned();
    if summary.last_message.is_none() && omitted {
        summary.last_message_unavailable_reason = Some("No message was found in the bounded history tail; older or unsupported content was omitted.".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fork_or_path_is_not_a_spawn_relationship() {
        assert!(parent_id(&json!({"forkedFromId":"parent","agentPath":"/root/child"})).is_err());
        assert!(parent_id(&json!({"parentThreadId":"parent","source":{"subAgent":{"thread_spawn":{"parent_thread_id":"other"}}}})).is_err());
    }

    #[test]
    fn missing_or_oversized_pages_are_not_empty_successes() {
        assert!(page(&json!({}), 50).is_err());
        assert!(page(&json!({"data":[{},{}]}), 1).is_err());
        assert!(page(&json!({"data":[],"nextCursor":123}), 50).is_err());
        assert!(page(&json!({"data":[],"nextCursor":"more"}), 50).unwrap().1);
    }
}
