//! Native execution identities never come from display-only inventories or
//! client-supplied paths. Each send re-resolves a reference in its live session.
use serde_json::{Value, json};
use synchord_protocol::{SessionId, SessionSkill, SkillInvocation, SkillKind, SkillReference};

#[derive(Clone, Debug)]
pub(crate) enum Binding {
    Codex { name: String, path: String },
    Muse { selector: String },
    Slash { name: String },
}

#[derive(Clone, Debug)]
pub(crate) struct ResolvedSkill {
    pub entry: SessionSkill,
    pub binding: Binding,
}

impl ResolvedSkill {
    pub fn invocation(&self) -> SkillInvocation {
        self.entry.invocation.clone()
    }

    pub fn prompt(&self, arguments: &str) -> String {
        let prefix = match &self.binding {
            Binding::Codex { name, .. } => format!("${name}"),
            Binding::Slash { name } => format!("/{name}"),
            Binding::Muse { .. } => return arguments.to_owned(),
        };
        if arguments.is_empty() {
            prefix
        } else {
            format!("{prefix} {arguments}")
        }
    }

    pub fn codex_item(&self) -> Value {
        match &self.binding {
            Binding::Codex { name, path } => json!({"type":"skill","name":name,"path":path}),
            _ => unreachable!("a Codex session resolves only Codex skill bindings"),
        }
    }

    pub fn muse_input(&self, arguments: &str) -> Value {
        match &self.binding {
            Binding::Muse { selector } => {
                json!([{"type":"skill","selector":selector,"arguments":arguments}])
            }
            _ => unreachable!("a Muse session resolves only Muse skill bindings"),
        }
    }
}

const INVALID: &str =
    "The Agent returned an unrecognized skill catalog. Refresh before selecting a skill.";

fn required(row: &Value, key: &str) -> Result<String, String> {
    let value = row.get(key).and_then(Value::as_str).ok_or(INVALID)?;
    if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
        return Err(INVALID.into());
    }
    Ok(value.to_owned())
}

fn rows(value: Option<&Value>) -> Result<&Vec<Value>, String> {
    let rows = value.and_then(Value::as_array).ok_or(INVALID)?;
    if rows.len() > 512 {
        return Err("The skill catalog exceeds 512 entries.".into());
    }
    Ok(rows)
}

fn entry(
    session: &SessionId,
    row: &Value,
    id: String,
    name: String,
    kind: SkillKind,
    binding: Binding,
) -> ResolvedSkill {
    ResolvedSkill {
        entry: SessionSkill {
            invocation: SkillInvocation {
                reference: SkillReference {
                    session_id: session.clone(),
                    id,
                },
                name,
                kind,
                source: [
                    row.get("scope")
                        .or_else(|| row.get("source"))
                        .or_else(|| row.pointer("/_meta/scope")),
                    row.get("path")
                        .or_else(|| row.get("pluginId"))
                        .or_else(|| row.pointer("/_meta/path")),
                ]
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|s| s.chars().take(4096).collect::<String>())
                .reduce(|a, b| format!("{a} · {b}")),
            },
            description: row
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(2048)
                .collect(),
            input_hint: row
                .get("argumentHint")
                .or_else(|| row.get("argument_hint"))
                .or_else(|| row.pointer("/input/hint"))
                .and_then(Value::as_str)
                .map(|s| s.chars().take(512).collect()),
            builtin: row.get("builtin").and_then(Value::as_bool),
        },
        binding,
    }
}

pub(crate) fn codex(
    session: &SessionId,
    workspace: &str,
    value: &Value,
) -> Result<Vec<ResolvedSkill>, String> {
    let group = rows(value.get("data"))?
        .iter()
        .find(|r| r["cwd"] == workspace)
        .ok_or(INVALID)?;
    rows(group.get("skills"))?
        .iter()
        .filter(|r| r["enabled"] != false)
        .map(|r| {
            let name = required(r, "name")?;
            let path = required(r, "path")?;
            Ok(entry(
                session,
                r,
                path.clone(),
                name.clone(),
                SkillKind::Skill,
                Binding::Codex { name, path },
            ))
        })
        .collect()
}

pub(crate) fn muse(session: &SessionId, value: &Value) -> Result<Vec<ResolvedSkill>, String> {
    rows(value.get("skills"))?
        .iter()
        .map(|r| {
            let selector = required(r, "selector")?;
            Ok(entry(
                session,
                r,
                selector.clone(),
                selector.clone(),
                SkillKind::Skill,
                Binding::Muse { selector },
            ))
        })
        .collect()
}

pub(crate) fn claude(
    session: &SessionId,
    value: &Value,
    commands: &[synchord_protocol::SessionCommand],
) -> Result<Vec<ResolvedSkill>, String> {
    rows(value.get("commands"))?
        .iter()
        .filter(|r| {
            commands.iter().any(|c| {
                Some(c.name.as_str()) == r["name"].as_str()
                    && c.action == synchord_protocol::SessionCommandAction::Prompt
            })
        })
        .map(|r| {
            let name = required(r, "name")?;
            // initialize combines builtin prompt commands, MCP prompts and skills.
            // Its builtin flag is not a skill classification.
            Ok(entry(
                session,
                r,
                name.clone(),
                name.clone(),
                SkillKind::CommandOrSkill,
                Binding::Slash { name },
            ))
        })
        .collect()
}

pub(crate) fn grok(session: &SessionId, value: &Value) -> Result<Vec<ResolvedSkill>, String> {
    rows(
        value
            .get("commands")
            .or_else(|| value.get("availableCommands")),
    )?
    .iter()
    .filter(|r| r.pointer("/_meta/path").is_some() && r.pointer("/_meta/scope").is_some())
    .map(|r| {
        let name = required(r, "name")?;
        let path = required(&r["_meta"], "path")?;
        let id = serde_json::to_string(&(&name, path)).map_err(|e| e.to_string())?;
        Ok(entry(
            session,
            r,
            id,
            name.clone(),
            SkillKind::Skill,
            Binding::Slash { name },
        ))
    })
    .collect()
}

pub(crate) fn resolve(
    session: &SessionId,
    reference: &SkillReference,
    entries: Vec<ResolvedSkill>,
) -> Result<ResolvedSkill, String> {
    if &reference.session_id != session {
        return Err("The selected skill belongs to another conversation.".into());
    }
    let mut matches = entries
        .into_iter()
        .filter(|s| s.entry.invocation.reference == *reference);
    let selected = matches.next().ok_or(
        "The selected skill is no longer available. Refresh the skills and select it again.",
    )?;
    if matches.next().is_some() {
        return Err("The Agent reported an ambiguous skill identity.".into());
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_paths_disambiguate_names_and_disabled_or_foreign_skills_cannot_resolve() {
        let session = SessionId::new();
        let value = json!({"data":[{"cwd":"workspace","skills":[
            {"name":"audit","path":"user/SKILL.md","enabled":true},
            {"name":"audit","path":"repo/SKILL.md","enabled":true},
            {"name":"off","path":"disabled/SKILL.md","enabled":false}
        ]}]});
        let catalog = codex(&session, "workspace", &value).unwrap();
        assert_eq!(catalog.len(), 2);
        let chosen = catalog[1].entry.invocation.reference.clone();
        assert_eq!(
            resolve(&session, &chosen, catalog.clone())
                .unwrap()
                .codex_item()["path"],
            "repo/SKILL.md"
        );
        assert!(resolve(&SessionId::new(), &chosen, catalog.clone()).is_err());
        assert!(resolve(&session, &chosen, vec![catalog[0].clone()]).is_err());
        assert!(
            resolve(
                &session,
                &chosen,
                vec![catalog[1].clone(), catalog[1].clone()]
            )
            .is_err()
        );
        assert!(codex(&session, "another-workspace", &value).is_err());
    }

    #[test]
    fn malformed_catalogs_are_errors_and_grok_builtins_are_not_called_skills() {
        let session = SessionId::new();
        assert!(muse(&session, &json!({"skills":[{"name":"no-selector"}]})).is_err());
        let catalog = grok(
            &session,
            &json!({"commands":[
                {"name":"compact"},
                {"name":"plugin:audit","_meta":{"scope":"plugin","path":"audit/SKILL.md"}}
            ]}),
        )
        .unwrap();
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].prompt("/context"), "/plugin:audit /context");
    }
}
