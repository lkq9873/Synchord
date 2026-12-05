//! Native `/memories` controls, measured with Codex 0.155.1 and 0.157.1.
use synchord_protocol::{SessionMemorySettings, UpdateSessionMemoriesResponse};

use super::*;

/// The memory flags of a `config/read` answer, Codex's defaults where unset.
pub(crate) fn settings(value: Value) -> Result<SessionMemorySettings, String> {
    let config = value
        .get("config")
        .filter(|v| v.is_object())
        .ok_or("Codex returned no memory configuration.")?;
    Ok(SessionMemorySettings {
        enabled: flag(config, "features", "memories", false)?,
        use_memories: flag(config, "memories", "use_memories", true)?,
        generate_memories: flag(config, "memories", "generate_memories", true)?,
    })
}

fn flag(config: &Value, section: &str, key: &str, default: bool) -> Result<bool, String> {
    let invalid = || format!("Codex returned an invalid {section}.{key} setting.");
    let Some(object) = config.get(section).filter(|v| !v.is_null()) else {
        return Ok(default);
    };
    let object = object.as_object().ok_or_else(invalid)?;
    match object.get(key).filter(|v| !v.is_null()) {
        None => Ok(default),
        Some(value) => value.as_bool().ok_or_else(invalid),
    }
}

pub(crate) fn edit(key: &str, value: bool) -> Value {
    json!({"keyPath":key, "value":value, "mergeStrategy":"replace"})
}

/// What a `config/batchWrite` of memory settings said: saved, saved under
/// another layer that overrides it (a warning), or not confirmed.
pub(crate) fn saved(result: &Value) -> Result<Vec<String>, String> {
    match result["status"].as_str() {
        Some("ok") => Ok(vec![]),
        Some("okOverridden") => Ok(vec![
            "Codex saved the user configuration, but another configuration layer overrides it."
                .into(),
        ]),
        _ => Err(
            "Codex did not confirm saving the memory settings. Read them before retrying.".into(),
        ),
    }
}

impl CodexSession {
    async fn memories_live(&self) -> Result<(), String> {
        if self.closing.load(Ordering::Relaxed)
            || !self.hold.host().running()
            || !crate::runtime_is_live(&self.snapshot.lock().await.runtime)
        {
            return Err("The Codex conversation is no longer running; reopen it before using memory controls.".into());
        }
        Ok(())
    }

    async fn memory_request(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(10), self.rpc.call(method, params))
            .await
            .map_err(|_| {
                if method == "config/read" {
                    "Codex memory settings could not be read: config/read timed out.".into()
                } else {
                    format!(
                        "Codex {method} timed out. The requested change may already have applied."
                    )
                }
            })?
            .map_err(|e| format!("Codex {method} failed: {e}"))
    }

    pub(crate) async fn read_memory(&self) -> Result<synchord_protocol::SessionMemory, String> {
        self.memories_live().await?;
        let result = timeout(
            Duration::from_secs(10),
            self.rpc.call(
                "thread/memory/read",
                json!({"threadId": self.native_thread_id.as_ref()}),
            ),
        )
        .await
        .map_err(|_| "Codex conversation memory read timed out.".to_owned())?;
        let result = match result {
            Ok(value) => value,
            Err(synchord_protocol::RpcTransportError::Remote { code: -32601, .. }) => return Ok(synchord_protocol::SessionMemory::Unsupported {
                reason: "This Codex version does not provide conversation memory reads (thread/memory/read).".into(),
            }),
            Err(error) => return Err(format!("Codex conversation memory read failed: {error}")),
        };
        match result.get("summary") {
            Some(Value::String(summary)) if !summary.trim().is_empty() => Ok(synchord_protocol::SessionMemory::Available { summary: summary.clone() }),
            Some(Value::Null) => Ok(synchord_protocol::SessionMemory::Empty {
                reason: "Codex returned no summary: memory use may be disabled, or the selected summary is missing, unreadable or blank.".into(),
            }),
            _ => Err("Codex returned an invalid conversation memory summary.".into()),
        }
    }

    pub(crate) async fn read_memories(&self) -> Result<SessionMemorySettings, String> {
        self.memories_live().await?;
        let cwd = self.snapshot.lock().await.workspace_path.clone();
        // Only the memory flags leave the adapter; no full config, layers, paths,
        // credentials or actual memory contents are exposed or journalled.
        settings(
            self.memory_request("config/read", json!({"cwd":cwd}))
                .await?,
        )
    }

    async fn save_memories(&self, edits: Vec<Value>) -> Result<Vec<String>, String> {
        self.memories_live().await?;
        let result = self
            .memory_request(
                "config/batchWrite",
                json!({
                    "edits":edits, "reloadUserConfig":true
                }),
            )
            .await?;
        saved(&result)
    }

    async fn memory_readback(
        &self,
        mut warnings: Vec<String>,
        current_thread_generation_applied: Option<bool>,
    ) -> UpdateSessionMemoriesResponse {
        let settings = match self.read_memories().await {
            Ok(settings) => Some(settings),
            Err(error) => {
                warnings.push(format!(
                    "Configuration was saved, but its effective settings could not be read: {error}"
                ));
                None
            }
        };
        UpdateSessionMemoriesResponse {
            config_saved: true,
            settings,
            current_thread_generation_applied,
            warnings,
        }
    }

    pub(crate) async fn enable_memories(&self) -> Result<UpdateSessionMemoriesResponse, String> {
        // The installed TUI enables both features for NEW threads. It does not
        // update the current thread's feature flags or generation eligibility.
        let warnings = self
            .save_memories(vec![
                edit("features.memories", true),
                edit("features.memory_tool", true),
            ])
            .await?;
        let mut result = self.memory_readback(warnings, None).await;
        if result.settings.as_ref().is_some_and(|s| !s.enabled) {
            result
                .warnings
                .push("Memories remain disabled in the effective workspace configuration.".into());
        }
        Ok(result)
    }

    pub(crate) async fn update_memories(
        &self,
        use_memories: Option<bool>,
        generate_memories: Option<bool>,
    ) -> Result<UpdateSessionMemoriesResponse, String> {
        let mut edits = vec![];
        if let Some(value) = use_memories {
            edits.push(edit("memories.use_memories", value));
        }
        if let Some(value) = generate_memories {
            edits.push(edit("memories.generate_memories", value));
        }
        let mut warnings = self.save_memories(edits).await?;
        let mut applied = None;
        if let Some(generate) = generate_memories {
            let mode = if generate { "enabled" } else { "disabled" };
            // Save first, exactly as the TUI does. A failure here must not hide
            // the successful global write or silently roll it back.
            applied = Some(
                match self
                    .memory_request(
                        "thread/memoryMode/set",
                        json!({
                            "threadId":self.native_thread_id.as_ref(), "mode":mode
                        }),
                    )
                    .await
                {
                    Ok(result) if result.is_object() => true,
                    result => {
                        let error = result
                            .err()
                            .unwrap_or_else(|| "Codex returned an invalid acknowledgement.".into());
                        warnings.push(format!("Configuration was saved, but the current thread's generation update was not confirmed: {error}"));
                        false
                    }
                },
            );
        }
        let mut result = self.memory_readback(warnings, applied).await;
        if let Some(settings) = &result.settings
            && (use_memories.is_some_and(|v| v != settings.use_memories)
                || generate_memories.is_some_and(|v| v != settings.generate_memories))
        {
            result.warnings.push("The effective workspace defaults differ from the requested settings; another configuration layer may override them.".into());
        }
        Ok(result)
    }

    pub(crate) async fn reset_memories(&self) -> Result<(), String> {
        self.memories_live().await?;
        let result = self.memory_request("memory/reset", json!({})).await?;
        if !result.is_object() {
            return Err(
                "Codex did not confirm resetting memories; the reset may already have applied."
                    .into(),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_defaults_and_explicit_flags_are_distinct_from_current_thread_state() {
        assert_eq!(
            settings(json!({"config":{"memories":null}})).unwrap(),
            SessionMemorySettings {
                enabled: false,
                use_memories: true,
                generate_memories: true
            }
        );
        assert_eq!(
            settings(json!({"config":{
                "features":{"memories":true},
                "memories":{"use_memories":false,"generate_memories":false,"other":123},
                "private_field":"never exposed"
            }}))
            .unwrap(),
            SessionMemorySettings {
                enabled: true,
                use_memories: false,
                generate_memories: false
            }
        );
    }

    #[test]
    fn unavailable_or_malformed_config_is_not_reported_as_disabled() {
        for config in [
            json!(null),
            json!({}),
            json!({"config":null}),
            json!({"config":{"memories":false}}),
            json!({"config":{"features":{"memories":"yes"}}}),
            json!({"config":{"memories":{"generate_memories":0}}}),
        ] {
            assert!(settings(config).is_err());
        }
    }
}
