//! Native slash scope items; model-facing expansion never enters public types.
use super::{ServerSession, config, resolve_model, shared};
use crate::skills::{Binding, ResolvedSkill};
use serde_json::{Value, json};
use synchord_protocol::{
    SessionCommand, SessionCommandAction, SessionId, SessionSkill, SkillInvocation, SkillKind,
    SkillReference,
};

pub(super) struct Entry {
    info: Value,
    arguments: Vec<Value>,
    pub(super) skill: ResolvedSkill,
}

impl ServerSession {
    pub(super) async fn catalog(&self) -> Result<Vec<Entry>, String> {
        let client = shared().client().await?;
        let status = client.call("GetUserStatus", &json!({})).await?;
        let model = resolve_model(&status, &self.effective_plan_label().await)?;
        let directories = self.directories.lock().await.clone();
        let workspace_uris = super::policy::workspace_uris(&self.workspace, &directories)?;
        let result = client
            .call(
                "GetSlashCommands",
                &json!({"cascadeId":&*self.native_id,
            "workspaceUris":workspace_uris,"cascadeConfig":config(&model)}),
            )
            .await?;
        parse(&self.snapshot.lock().await.session_id, &result)
    }

    pub(crate) async fn skills(&self) -> Result<Vec<ResolvedSkill>, String> {
        Ok(self.catalog().await?.into_iter().map(|e| e.skill).collect())
    }

    pub(super) async fn command_options(&self) -> Result<Vec<SessionCommand>, String> {
        let mut commands = controls_for(self.side_parent.is_some());
        if self.side_parent.is_some() {
            return Ok(commands);
        }
        for entry in self.catalog().await? {
            let name = entry.skill.entry.invocation.name;
            if commands.iter().any(|c| c.name == name) {
                continue;
            }
            if name == "goal" {
                commands.push(SessionCommand {
                    name: "goal".into(),
                    description: "Give Antigravity a goal to keep working toward on its own, or pause, resume or clear it".into(),
                    input_hint: Some("<objective> | pause | resume | clear".into()),
                    aliases: Vec::new(),
                    action: SessionCommandAction::ManageGoal,
                });
                continue;
            }
            let action = if name == "compact" {
                SessionCommandAction::CompactSession
            } else {
                SessionCommandAction::Prompt
            };
            commands.push(SessionCommand {
                name,
                description: entry.skill.entry.description,
                input_hint: entry.skill.entry.input_hint,
                aliases: Vec::new(),
                action,
            });
        }
        Ok(crate::conversation_directory::commands(commands, false))
    }

    pub(super) async fn items(
        &self,
        prompt: &str,
        selected: Option<&ResolvedSkill>,
        allow_commands: bool,
    ) -> Result<(Vec<Value>, Option<SkillInvocation>), String> {
        let trimmed = prompt.trim_start();
        let selection = if let Some(skill) = selected {
            let Binding::Slash { name } = &skill.binding else {
                return Err("This skill belongs to another Antigravity transport".into());
            };
            let rest = trimmed
                .strip_prefix(&format!("/{name}"))
                .filter(|s| s.is_empty() || s.starts_with(char::is_whitespace))
                .ok_or("Antigravity skill prompt does not match its selected command")?;
            Some((name.as_str(), rest.trim_start()))
        } else if allow_commands && let Some(slash) = trimmed.strip_prefix('/') {
            let (name, rest) = slash.split_once(char::is_whitespace).unwrap_or((slash, ""));
            // `/home/me/notes.md` opens a message as often as `/plan` does.
            command_name(name).then_some((name, rest.trim_start()))
        } else {
            None
        };
        let plain = || Ok((vec![json!({"text":prompt})], None));
        let Some((name, arguments)) = selection else {
            return plain();
        };
        let entry = self
            .catalog()
            .await?
            .into_iter()
            .find(|e| e.skill.entry.invocation.name == name);
        let entry = match entry {
            Some(entry) => entry,
            // A chosen skill that has gone is refused; typed words that name
            // no command are what the user wrote, and go to the model as that.
            None if selected.is_some() => {
                return Err("Antigravity no longer offers this command; refresh its skills".into());
            }
            None => return plain(),
        };
        let (values, text) = argument_values(&entry.arguments, arguments)?;
        let mut items =
            vec![json!({"item":{"slashCommand":{"info":entry.info,"argumentValues":values}}})];
        if !text.is_empty() {
            items.push(json!({"text":text}));
        }
        Ok((items, Some(entry.skill.invocation())))
    }
}

/// What can follow a `/` as a command's name.
fn command_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '/')
}

/// The usable rows of the catalog. A row this adapter cannot offer -- an
/// unusable name, a second command of the same name, an oversized expansion --
/// is left out: one user skill must not take every other command with it, nor
/// keep its conversation from opening. The first of two same-named rows stays,
/// which is the one the server itself resolves first.
fn parse(session: &SessionId, value: &Value) -> Result<Vec<Entry>, String> {
    let empty = Vec::new();
    let rows = value
        .get("commands")
        .map(|v| v.as_array().ok_or("Invalid Antigravity command catalog"))
        .transpose()?
        .unwrap_or(&empty);
    let mut seen = std::collections::HashSet::new();
    Ok(rows
        .iter()
        .take(512)
        .filter_map(|row| {
            let info = row.get("info").filter(|v| v.is_object())?;
            let name = info["name"]
                .as_str()
                .filter(|s| command_name(s))?
                .to_owned();
            if serde_json::to_vec(info).ok()?.len() > 256 * 1024 {
                return None;
            }
            let arguments = match row.get("arguments") {
                Some(value) => value.as_array().cloned()?,
                None => Vec::new(),
            };
            if arguments.len() > 32 || !seen.insert(name.clone()) {
                return None;
            }
            let builtin = info["type"].as_str() == Some("SLASH_COMMAND_TYPE_SYSTEM");
            let kind = if info["type"].as_str() == Some("SLASH_COMMAND_TYPE_SKILL") {
                SkillKind::Skill
            } else {
                SkillKind::CommandOrSkill
            };
            let hint = (!arguments.is_empty()).then(|| {
                arguments
                    .iter()
                    .map(|a| {
                        format!(
                            "{}{}{}",
                            if a["required"] == true { "<" } else { "[" },
                            a["name"].as_str().unwrap_or("argument"),
                            if a["required"] == true { ">" } else { "]" }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            });
            Some(Entry {
                info: info.clone(),
                arguments,
                skill: ResolvedSkill {
                    entry: SessionSkill {
                        invocation: SkillInvocation {
                            reference: SkillReference {
                                session_id: session.clone(),
                                id: name.clone(),
                            },
                            name: name.clone(),
                            kind,
                            source: info["definitionPath"]
                                .as_str()
                                .map(|s| s.chars().take(4096).collect()),
                        },
                        description: row["description"]
                            .as_str()
                            .unwrap_or("")
                            .chars()
                            .take(2048)
                            .collect(),
                        input_hint: hint,
                        builtin: Some(builtin),
                    },
                    binding: Binding::Slash { name },
                },
            })
        })
        .collect())
}

fn argument_values(definitions: &[Value], text: &str) -> Result<(Value, String), String> {
    if definitions.is_empty() {
        return Ok((json!({}), text.into()));
    }
    let mut values = if definitions.len() == 1 {
        let name = definitions[0]["name"]
            .as_str()
            .ok_or("Invalid Antigravity command argument")?;
        if text.is_empty() {
            json!({})
        } else {
            json!({name:text})
        }
    } else if text.is_empty() {
        json!({})
    } else {
        serde_json::from_str::<Value>(text)
            .map_err(|_| "This command needs a JSON object of named arguments")?
    };
    let object = values
        .as_object_mut()
        .ok_or("This command needs a JSON object of named arguments")?;
    if object
        .iter()
        .any(|(name, value)| !value.is_string() || !definitions.iter().any(|d| d["name"] == *name))
    {
        return Err("Antigravity command arguments must be known names with string values".into());
    }
    for definition in definitions {
        let name = definition["name"]
            .as_str()
            .ok_or("Invalid Antigravity command argument")?;
        if !object.contains_key(name) {
            if let Some(default) = definition["defaultValue"].as_str() {
                object.insert(name.into(), json!(default));
            } else if definition["required"] == true {
                return Err(format!("Missing command argument: {name}"));
            }
        }
    }
    Ok((values, String::new()))
}

/// Synchord's own controls for this conversation. Written out one by one so
/// the desktop can hold a translation to each description (agentdText.ts).
#[cfg(test)]
pub(super) fn controls() -> Vec<SessionCommand> {
    controls_for(false)
}

/// What a conversation lists, as `command_options` makes it, but for the
/// server's own commands and skills: `GetSlashCommands` names a conversation
/// (`agent.commands`, with none open).
pub(crate) fn without_conversation() -> Vec<SessionCommand> {
    crate::conversation_directory::commands(controls_for(false), false)
}

pub(super) fn controls_for(is_side: bool) -> Vec<SessionCommand> {
    use SessionCommandAction as A;
    let config = |config_id: &str| A::SetConfigOption {
        config_id: config_id.into(),
    };
    let mut commands = vec![
        SessionCommand {
            name: "status".into(),
            description: "Show Antigravity's account and model allowances".into(),
            input_hint: None,
            aliases: vec!["usage".into()],
            action: A::ShowUsage,
        },
        SessionCommand {
            name: "credits".into(),
            description: "Show Antigravity's Google One AI credits balance".into(),
            input_hint: None,
            aliases: Vec::new(),
            action: A::ShowUsage,
        },
        SessionCommand {
            name: "context".into(),
            description: "Show this conversation's Antigravity context and token usage".into(),
            input_hint: None,
            aliases: Vec::new(),
            action: A::ShowSessionContext,
        },
        SessionCommand {
            name: "skills".into(),
            description: "List this conversation's Antigravity commands and skills".into(),
            input_hint: None,
            aliases: Vec::new(),
            action: A::ShowSkills,
        },
        SessionCommand {
            name: "model".into(),
            description: "Switch the Antigravity model".into(),
            input_hint: None,
            aliases: Vec::new(),
            action: config("model"),
        },
    ];
    if !is_side {
        commands.extend([
            SessionCommand {
                name: "btw".into(),
                description:
                    "Ask in a saved side conversation branched from this Antigravity conversation"
                        .into(),
                input_hint: Some("[question]".into()),
                aliases: vec!["side".into()],
                action: A::OpenSideConversation,
            },
            SessionCommand {
                name: "permissions".into(),
                description: "Choose how Antigravity's actions are approved in this conversation"
                    .into(),
                input_hint: None,
                aliases: Vec::new(),
                action: config("permission_mode"),
            },
            SessionCommand {
                name: "permission-rules".into(),
                description:
                    "Add or remove Antigravity's global allow, ask and deny permission rules".into(),
                input_hint: None,
                aliases: Vec::new(),
                action: A::ManagePermissions,
            },
            SessionCommand {
                name: "config".into(),
                description: "Read or change Antigravity's global settings".into(),
                input_hint: None,
                aliases: Vec::new(),
                action: A::ManageAgentSettings,
            },
            SessionCommand {
                name: "artifact".into(),
                description:
                    "Review this conversation's plans, walkthroughs, and artifacts with line comments"
                        .into(),
                input_hint: None,
                aliases: Vec::new(),
                action: A::ReviewArtifacts,
            },
            SessionCommand {
                name: "feedback".into(),
                description:
                    "Send feedback to Google after previewing the full outgoing payload".into(),
                input_hint: Some("[details]".into()),
                aliases: Vec::new(),
                action: A::Prompt,
            },
            SessionCommand {
                name: "add-dir".into(),
                description: "Let Antigravity reach a folder besides the workspace".into(),
                input_hint: Some("[path]".into()),
                aliases: Vec::new(),
                action: A::AddDirectory,
            },
            SessionCommand {
                name: "fork".into(),
                description: "Copy this conversation into a new Antigravity conversation".into(),
                input_hint: None,
                aliases: Vec::new(),
                action: A::ForkSession,
            },
            SessionCommand {
                name: "rewind".into(),
                description:
                    "Take the conversation back to before a message, optionally restoring files Antigravity edited"
                        .into(),
                input_hint: None,
                aliases: Vec::new(),
                action: A::RewindConversation,
            },
        ]);
    }
    commands
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expansion_stays_private_and_arguments_are_validated() {
        let session = SessionId::new();
        let entries=parse(&session,&json!({"commands":[{"info":{"name":"check","type":"SLASH_COMMAND_TYPE_SKILL","modelFacingText":"PRIVATE_EXPANSION"},"description":"Check","arguments":[{"name":"target","required":true}]}]})).unwrap();
        assert!(
            !serde_json::to_string(&entries[0].skill.entry)
                .unwrap()
                .contains("PRIVATE_EXPANSION")
        );
        assert!(argument_values(&entries[0].arguments, "").is_err());
        assert_eq!(
            argument_values(&entries[0].arguments, "src").unwrap().0,
            json!({"target":"src"})
        );
        let args = vec![
            json!({"name":"first","required":true}),
            json!({"name":"second","defaultValue":"default"}),
        ];
        assert_eq!(
            argument_values(&args, r#"{"first":"A"}"#).unwrap().0,
            json!({"first":"A","second":"default"})
        );
        assert!(argument_values(&args, r#"{"first":"A","unknown":"B"}"#).is_err());
    }

    #[test]
    fn one_unusable_row_does_not_take_the_catalog_with_it() {
        let session = SessionId::new();
        let row = |name: &str, description: &str| json!({"info":{"name":name,"type":"SLASH_COMMAND_TYPE_SKILL"},"description":description});
        let entries = parse(
            &session,
            &json!({"commands":[
                row("plan", "first"),
                row("two words", "unusable"),
                row("nested/name", "unusable"),
                row("plan", "second"),
                {"description":"no info"},
                {"info":{"name":"bad-arguments"},"arguments":"none"},
                row("review", "kept"),
            ]}),
        )
        .unwrap();
        let offered: Vec<_> = entries
            .iter()
            .map(|e| {
                (
                    e.skill.entry.invocation.name.as_str(),
                    e.skill.entry.description.as_str(),
                )
            })
            .collect();
        assert_eq!(offered, [("plan", "first"), ("review", "kept")]);
        assert!(parse(&session, &json!({"commands":"none"})).is_err());
        assert!(parse(&session, &json!({})).unwrap().is_empty());
    }

    #[test]
    fn a_path_is_not_a_command_name() {
        assert!(command_name("plan"));
        assert!(command_name("plugin:skill"));
        assert!(!command_name("home/me/notes.md"));
        assert!(!command_name(""));
    }
}
