//! Agent profiles a Grok Build conversation can start as.
//!
//! The name is `_meta.agentProfile` on `session/new` and again on
//! `session/load`. An empty name is the configured agent, and the key is
//! left out. The menu is markdown files in three directories: the user's
//! `~/.grok/agents`, the bundled `~/.grok/bundled/agents`, then the
//! workspace's `.grok/agents`. The same name keeps the earlier directory.
//! A symlink is not opened.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use synchord_protocol::{
    SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption, SessionConfigValue,
};

pub(crate) const OPTION_ID: &str = "agent_profile";
const NAME_LIMIT: usize = 128;
const TEXT_LIMIT: usize = 512;
const FRONTMATTER_BYTES: usize = 8192;
const CATALOG_LIMIT: usize = 128;

pub(crate) struct Roots<'a> {
    pub(crate) workspace: &'a Path,
    pub(crate) home: Option<&'a Path>,
}

struct Found {
    name: String,
    description: Option<String>,
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_LIMIT
        && name == name.trim()
        && !name.starts_with('-')
        && !name.contains("..")
        && !name.chars().any(|character| {
            character.is_whitespace()
                || character.is_control()
                || character == '/'
                || character == '\\'
        })
}

/// User, then bundled, then project. Later copies of a name are dropped.
pub(crate) fn discover(roots: Roots<'_>) -> Vec<(String, Option<String>)> {
    let mut found = Vec::new();
    let mut take = |dir: PathBuf| {
        if found.len() >= CATALOG_LIMIT {
            return;
        }
        for agent in read_dir(&dir) {
            if found.len() >= CATALOG_LIMIT {
                break;
            }
            if found.iter().any(|kept: &Found| kept.name == agent.name) {
                continue;
            }
            found.push(agent);
        }
    };
    if let Some(home) = roots.home {
        take(home.join(".grok").join("agents"));
        take(home.join(".grok").join("bundled").join("agents"));
    }
    take(roots.workspace.join(".grok").join("agents"));
    found.sort_by(|left, right| left.name.cmp(&right.name));
    found
        .into_iter()
        .map(|agent| (agent.name, agent.description))
        .collect()
}

/// `Some("")` is the configured agent, even when a saved name exists.
/// `None` uses the saved name when it is still listed.
pub(crate) fn resolve(
    requested: Option<&str>,
    restored: Option<&str>,
    known: &[String],
) -> Result<Option<String>, String> {
    match requested {
        Some(name) => {
            let name = name.trim();
            if name.is_empty() {
                return Ok(None);
            }
            if !valid_name(name) {
                return Err("Grok Build agent profile has an invalid name".into());
            }
            if !known.iter().any(|item| item == name) {
                return Err(format!("Grok Build does not list agent {name}"));
            }
            Ok(Some(name.to_owned()))
        }
        None => Ok(restored
            .map(str::trim)
            .filter(|name| valid_name(name) && known.iter().any(|item| item == *name))
            .map(str::to_owned)),
    }
}

pub(crate) fn selection(
    workspace: &Path,
    requested: Option<&str>,
    restored: Option<&str>,
) -> Result<Option<String>, String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let names: Vec<String> = discover(Roots {
        workspace,
        home: home.as_deref(),
    })
    .into_iter()
    .map(|(name, _)| name)
    .collect();
    resolve(requested, restored, &names)
}

pub(crate) fn start_options(workspace: &Path) -> Result<Vec<SessionConfigOption>, String> {
    Ok(recorded(workspace, None).into_iter().collect())
}

/// The start-only option, or nothing when no agent file is listed and no
/// name is already chosen.
pub(crate) fn recorded(workspace: &Path, current: Option<&str>) -> Option<SessionConfigOption> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut agents = discover(Roots {
        workspace,
        home: home.as_deref(),
    });
    let current = current.unwrap_or("");
    if !current.is_empty() && !agents.iter().any(|(name, _)| name == current) {
        agents.push((current.to_owned(), None));
        agents.sort_by(|left, right| left.0.cmp(&right.0));
    }
    option(&agents, current)
}

fn option(agents: &[(String, Option<String>)], current: &str) -> Option<SessionConfigOption> {
    if agents.is_empty() {
        return None;
    }
    let mut choices = vec![SessionConfigChoice {
        value: String::new(),
        name: "Default".to_owned(),
        description: Some("Use Grok Build's configured agent.".to_owned()),
    }];
    choices.extend(
        agents
            .iter()
            .map(|(name, description)| SessionConfigChoice {
                value: name.clone(),
                name: name.clone(),
                description: description.clone(),
            }),
    );
    Some(SessionConfigOption {
        id: OPTION_ID.to_owned(),
        name: "Agent".to_owned(),
        description: Some("Choose the agent for a new conversation.".to_owned()),
        category: Some("behavior".to_owned()),
        current_value: SessionConfigValue::String(current.to_owned()),
        choices,
        change_behavior: SessionConfigChangeBehavior::NewSession,
    })
}

/// A directory whose every component is a real directory. An intermediate
/// symlink is not traversed, so a link cannot point the read at another file.
fn unfollowed_dir(path: &Path) -> bool {
    let mut walked = PathBuf::new();
    for component in path.components() {
        walked.push(component);
        let Ok(meta) = fs::symlink_metadata(&walked) else {
            return false;
        };
        if meta.file_type().is_symlink() {
            return false;
        }
    }
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn read_dir(dir: &Path) -> Vec<Found> {
    if !unfollowed_dir(dir) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        if path.extension().and_then(|extension| extension.to_str()) != Some("md") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let (name, description) = read_agent(&path, stem);
        let Some(name) = name else {
            continue;
        };
        if found.iter().any(|agent: &Found| agent.name == name) {
            continue;
        }
        found.push(Found { name, description });
    }
    found
}

fn read_agent(path: &Path, stem: &str) -> (Option<String>, Option<String>) {
    let mut bytes = vec![0; FRONTMATTER_BYTES];
    let read = File::open(path)
        .and_then(|mut file| file.read(&mut bytes))
        .unwrap_or(0);
    bytes.truncate(read);
    let text = String::from_utf8_lossy(&bytes);
    let (named, description) = frontmatter(&text);
    let name = named
        .filter(|name| valid_name(name))
        .or_else(|| valid_name(stem).then(|| stem.to_owned()));
    (name, description)
}

fn frontmatter(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let mut name = None;
    let mut description = None;
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if let Some(value) = line.strip_prefix("name:") {
            name = Some(plain(value));
        } else if let Some(value) = line.strip_prefix("description:") {
            description = Some(plain(value));
        }
    }
    (name, description.filter(|text| !text.is_empty()))
}

fn plain(value: &str) -> String {
    let value = value.trim();
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    if (first == '"' || first == '\'') && value.ends_with(first) {
        let inner = &value[first.len_utf8()..value.len() - first.len_utf8()];
        return inner.trim().chars().take(TEXT_LIMIT).collect();
    }
    value.chars().take(TEXT_LIMIT).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, body: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    #[test]
    fn names_are_a_single_path_segment() {
        assert!(valid_name("probe-user"));
        assert!(valid_name("general-purpose"));
        assert!(!valid_name(""));
        assert!(!valid_name(" probe"));
        assert!(!valid_name("-plan"));
        assert!(!valid_name("a/b"));
        assert!(!valid_name("a\\b"));
        assert!(!valid_name("a..b"));
        assert!(!valid_name("has space"));
        assert!(!valid_name(&"n".repeat(NAME_LIMIT + 1)));
    }

    #[test]
    fn an_empty_request_is_the_default_and_a_missing_save_is_dropped() {
        let known = vec!["probe".to_owned()];
        assert_eq!(resolve(Some(""), Some("probe"), &known).unwrap(), None);
        assert_eq!(
            resolve(Some("probe"), Some("other"), &known)
                .unwrap()
                .as_deref(),
            Some("probe")
        );
        assert_eq!(
            resolve(None, Some("probe"), &known).unwrap().as_deref(),
            Some("probe")
        );
        assert_eq!(resolve(None, Some("gone"), &known).unwrap(), None);
        assert_eq!(resolve(None, None, &known).unwrap(), None);
        assert!(
            resolve(Some("missing"), None, &known)
                .unwrap_err()
                .contains("does not list")
        );
        assert!(resolve(Some("bad/name"), None, &known).is_err());
    }

    #[test]
    fn user_beats_bundled_beats_project_and_frontmatter_names_the_file() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let workspace = root.path().join("work");
        write(
            &home.join(".grok/agents/shared.md"),
            "---\nname: shared\ndescription: \"from user\"\n---\nUSER\n",
        );
        write(
            &home.join(".grok/bundled/agents/shared.md"),
            "---\nname: shared\ndescription: from bundled\n---\n",
        );
        write(
            &home.join(".grok/bundled/agents/explore.md"),
            "---\nname: explore\ndescription: Look around\n---\n",
        );
        write(
            &workspace.join(".grok/agents/shared.md"),
            "---\nname: shared\ndescription: from project\n---\n",
        );
        write(
            &workspace.join(".grok/agents/renamed.md"),
            "---\nname: project-only\ndescription: Project\n---\n",
        );
        write(
            &workspace.join(".grok/agents/stem-only.md"),
            "no frontmatter\n",
        );
        write(
            &workspace.join(".grok/agents/-skip.md"),
            "---\nname: -skip\n---\n",
        );
        write(
            &workspace.join(".grok/agents/bad-name.md"),
            "---\nname: bad/name\n---\nstem stays\n",
        );
        let listed = discover(Roots {
            workspace: &workspace,
            home: Some(&home),
        });
        let description = |name: &str| {
            listed
                .iter()
                .find(|(found, _)| found == name)
                .map(|(_, description)| description.clone())
        };
        assert_eq!(description("shared").unwrap().as_deref(), Some("from user"));
        assert_eq!(
            description("explore").unwrap().as_deref(),
            Some("Look around")
        );
        assert_eq!(
            description("project-only").unwrap().as_deref(),
            Some("Project")
        );
        assert_eq!(description("stem-only"), Some(None));
        assert_eq!(description("bad-name"), Some(None));
        assert!(description("-skip").is_none());
        assert!(description("renamed").is_none());
        let menu = option(&listed, "explore").unwrap();
        assert_eq!(menu.id, OPTION_ID);
        assert_eq!(menu.name, "Agent");
        assert_eq!(
            menu.description.as_deref(),
            Some("Choose the agent for a new conversation.")
        );
        assert_eq!(menu.category.as_deref(), Some("behavior"));
        assert_eq!(
            menu.change_behavior,
            SessionConfigChangeBehavior::NewSession
        );
        assert_eq!(
            menu.current_value,
            SessionConfigValue::String("explore".into())
        );
        assert_eq!(menu.choices[0].value, "");
        assert_eq!(menu.choices[0].name, "Default");
        assert_eq!(
            menu.choices[0].description.as_deref(),
            Some("Use Grok Build's configured agent.")
        );
        assert!(option(&[], "").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_not_opened() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let workspace = root.path().join("work");
        write(&home.join(".grok/agents/real.md"), "---\nname: real\n---\n");
        let secret = root.path().join("secret.md");
        write(&secret, "---\nname: secret\n---\nnot an agent\n");
        symlink(&secret, home.join(".grok/agents/linked.md")).unwrap();
        let elsewhere = home.join(".grok/elsewhere/agents");
        write(&elsewhere.join("hidden.md"), "---\nname: hidden\n---\n");
        let bundled = home.join(".grok/bundled");
        symlink(home.join(".grok/elsewhere"), &bundled).unwrap();
        let listed = discover(Roots {
            workspace: &workspace,
            home: Some(&home),
        });
        let names: Vec<&str> = listed.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["real"]);
    }
}
