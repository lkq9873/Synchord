//! Bounded, durable display projections for transports that forward child
//! traffic. Native evidence stays in the adapter's generic source record.
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use synchord_protocol::{
    ListSubagentsResponse, ReadSubagentResponse, SessionId, SubagentItem, SubagentItemKind,
    SubagentStatus, SubagentSummary,
};

pub(crate) const DIRECTORY: &str = "subagent-views";
const MAX_CHILDREN: usize = 50;
/// Owner-closed ids kept with the record: far past the children the view
/// itself retains, so a long conversation's closes stay closed.
const MAX_CLOSED: usize = 256;
const MAX_ITEMS: usize = 100;
const MAX_CHILD_BYTES: usize = 256 * 1024;
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_RECORD_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
pub(crate) struct Child<S> {
    pub(crate) summary: SubagentSummary,
    pub(crate) source: S,
    items: Vec<SubagentItem>,
    items_omitted: bool,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Views<S> {
    pub(crate) parent: String,
    pub(crate) children: Vec<Child<S>>,
    subagents_omitted: bool,
    /// Children the person owner-closed, in close order (Muse Code's
    /// `task.close`): the close folds nothing into the Agent's live view,
    /// so the ids ride this record and are restored when the conversation
    /// opens again. Records written before this field load it empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    closed: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record<S> {
    schema_version: u32,
    session_id: SessionId,
    views: Views<S>,
}

pub(crate) fn clip(text: &str, limit: usize) -> (String, bool) {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), end < text.len())
}

impl<S: Serialize + DeserializeOwned> Views<S> {
    pub(crate) fn load(root: &Path, session: &SessionId, parent: &str) -> Result<Self, String> {
        Self::load_moved(root, session, parent, |_| false)
    }

    /// As `load`, where the conversation can have moved between native
    /// sessions (`formerly` knows them): a record of one it was in is its
    /// own, and its children are this session's.
    pub(crate) fn load_moved(
        root: &Path,
        session: &SessionId,
        parent: &str,
        formerly: impl Fn(&str) -> bool,
    ) -> Result<Self, String> {
        let path = path(root, session);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    parent: parent.into(),
                    children: vec![],
                    subagents_omitted: false,
                    closed: vec![],
                });
            }
            Err(error) => return Err(error.to_string()),
        };
        if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
            return Err("Subagent view record is not a bounded regular file".into());
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .map_err(|e| e.to_string())?
            .take(MAX_RECORD_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let record: Record<S> = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Cannot read subagent views: {e}"))?;
        if record.schema_version != 1
            || record.session_id != *session
            || (record.views.parent != parent && !formerly(&record.views.parent))
            || record.views.children.len() > MAX_CHILDREN
        {
            return Err("Subagent view identity or schema does not match this conversation".into());
        }
        let mut views = record.views;
        let former = std::mem::replace(&mut views.parent, parent.to_owned());
        for child in &mut views.children {
            if child.summary.parent_id == former {
                child.summary.parent_id = parent.to_owned();
            }
        }
        for child in &views.children {
            views.verify_parent(&child.summary.id)?;
        }
        views.bound();
        Ok(views)
    }

    pub(crate) fn save(&self, root: &Path, session: &SessionId) -> Result<(), String> {
        #[derive(Serialize)]
        struct Borrowed<'a, S> {
            schema_version: u32,
            session_id: &'a SessionId,
            views: &'a Views<S>,
        }
        let bytes = serde_json::to_vec(&Borrowed {
            schema_version: 1,
            session_id: session,
            views: self,
        })
        .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err("Subagent view storage limit reached".into());
        }
        let path = path(root, session);
        let directory = path.parent().expect("subagent views directory");
        fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        if !fs::symlink_metadata(directory)
            .map_err(|e| e.to_string())?
            .is_dir()
        {
            return Err("Subagent views directory must not be a symlink".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        crate::atomic_file::write(&path, &bytes).map_err(|e| e.to_string())
    }

    pub(crate) fn child_mut(&mut self, id: &str) -> Option<&mut Child<S>> {
        self.children
            .iter_mut()
            .find(|child| child.summary.id == id)
    }

    /// Remember that the person owner-closed `id`. `true` when the record
    /// changed and wants saving. The id need not name a retained child: the
    /// close is gated by the child's live task, whose record this is not.
    pub(crate) fn mark_closed(&mut self, id: &str) -> bool {
        if id.is_empty() || id.len() > 512 || self.closed.iter().any(|closed| closed == id) {
            return false;
        }
        self.closed.push(id.to_owned());
        if self.closed.len() > MAX_CLOSED {
            self.closed.remove(0);
        }
        true
    }

    /// The owner-closed ids, to restore the live gate when a conversation
    /// opens again.
    pub(crate) fn closed_ids(&self) -> &[String] {
        &self.closed
    }

    pub(crate) fn items(&self, id: &str) -> &[SubagentItem] {
        self.children
            .iter()
            .find(|child| child.summary.id == id)
            .map(|child| child.items.as_slice())
            .unwrap_or(&[])
    }

    pub(crate) fn item(&self, id: &str, item_id: &str, turn_id: &str) -> Option<&SubagentItem> {
        self.items(id)
            .iter()
            .find(|item| item.id == item_id && item.turn_id == turn_id)
    }

    pub(crate) fn insert(&mut self, id: &str, parent: &str, name: Option<&str>, source: S) -> bool {
        if crate::native_history::validate_opaque(id, "subagent id", 256).is_err()
            || id == self.parent
            || self.children.iter().any(|child| child.summary.id == id)
            || (parent != self.parent
                && !self.children.iter().any(|child| child.summary.id == parent))
        {
            return false;
        }
        if self.children.len() >= MAX_CHILDREN {
            self.subagents_omitted = true;
            return false;
        }
        self.children.push(Child {
            summary: SubagentSummary {
                model: None,
                reasoning_effort: None,
                id: id.into(),
                parent_id: parent.into(),
                name: name.map(|name| clip(name, 512).0),
                agent_path: None,
                task_id: None,
                status: SubagentStatus::Running,
                created_at_unix_ms: None,
                updated_at_unix_ms: None,
                last_message: None,
                last_message_unavailable_reason: None,
            },
            source,
            items: vec![],
            items_omitted: false,
        });
        true
    }

    pub(crate) fn push(&mut self, id: &str, mut item: SubagentItem) {
        let Some(child) = self.child_mut(id) else {
            return;
        };
        let (text, cut) = clip(&item.text, 4096);
        item.text = text;
        item.content_omitted |= cut;
        child.items_omitted |= item.content_omitted;
        if let Some(previous) = child
            .items
            .iter_mut()
            .find(|previous| previous.id == item.id && previous.turn_id == item.turn_id)
        {
            *previous = item;
        } else {
            child.items.push(item);
        }
        self.bound();
    }

    pub(crate) fn take_items(&mut self, id: &str) -> Vec<SubagentItem> {
        self.child_mut(id)
            .map(|child| std::mem::take(&mut child.items))
            .unwrap_or_default()
    }

    pub(crate) fn has_item(&self, id: &str, item: &SubagentItem) -> bool {
        self.children
            .iter()
            .find(|child| child.summary.id == id)
            .is_some_and(|child| {
                child
                    .items
                    .iter()
                    .any(|known| known.id == item.id && known.turn_id == item.turn_id)
            })
    }

    fn bound(&mut self) {
        // A record another build wrote, or a damaged one, holds no
        // authority past these bounds: unusable or repeated closed ids
        // and all but the newest closes go.
        let mut seen = std::collections::HashSet::new();
        self.closed
            .retain(|id| !id.is_empty() && id.len() <= 512 && seen.insert(id.clone()));
        if self.closed.len() > MAX_CLOSED {
            self.closed.drain(..self.closed.len() - MAX_CLOSED);
        }
        let mut total = 0;
        for child in &mut self.children {
            let mut bytes: usize = child.items.iter().map(item_bytes).sum();
            while child.items.len() > MAX_ITEMS || bytes > MAX_CHILD_BYTES {
                bytes = bytes.saturating_sub(item_bytes(&child.items.remove(0)));
                child.items_omitted = true;
            }
            total += bytes;
        }
        for child in &mut self.children {
            while total > MAX_TEXT_BYTES && !child.items.is_empty() {
                total = total.saturating_sub(item_bytes(&child.items.remove(0)));
                child.items_omitted = true;
            }
            child.summary.last_message = child
                .items
                .iter()
                .rev()
                .find(|item| {
                    matches!(
                        item.kind,
                        SubagentItemKind::UserMessage | SubagentItemKind::AssistantMessage
                    )
                })
                .cloned();
        }
    }

    pub(crate) fn omitted(&mut self, id: &str) {
        if let Some(child) = self.child_mut(id) {
            child.items_omitted = true;
        }
    }

    pub(crate) fn not_loaded(&mut self) {
        for child in &mut self.children {
            if matches!(
                child.summary.status,
                SubagentStatus::Running
                    | SubagentStatus::WaitingForApproval
                    | SubagentStatus::WaitingForInput
            ) {
                child.summary.status = SubagentStatus::NotLoaded;
            }
        }
    }

    fn verify_parent(&self, id: &str) -> Result<(), String> {
        let mut current = id;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..16 {
            if !seen.insert(current) {
                break;
            }
            let child = self
                .children
                .iter()
                .find(|child| child.summary.id == current)
                .ok_or("That subagent does not belong to this conversation")?;
            if child.summary.parent_id == self.parent {
                return Ok(());
            }
            current = &child.summary.parent_id;
        }
        Err("Subagent ancestry is invalid or exceeds the supported depth".into())
    }

    pub(crate) fn list(&self) -> ListSubagentsResponse {
        ListSubagentsResponse {
            subagents: self
                .children
                .iter()
                .map(|child| {
                    let mut summary = child.summary.clone();
                    if let Some(message) = &mut summary.last_message {
                        let (text, cut) = clip(&message.text, 1024);
                        message.text = text;
                        message.content_omitted |= cut;
                    }
                    summary
                })
                .collect(),
            subagents_omitted: self.subagents_omitted,
        }
    }

    pub(crate) fn read(&self, id: &str) -> Result<ReadSubagentResponse, String> {
        self.verify_parent(id)?;
        let child = self
            .children
            .iter()
            .find(|child| child.summary.id == id)
            .expect("verified child");
        Ok(ReadSubagentResponse {
            subagent: child.summary.clone(),
            items: child.items.clone(),
            items_omitted: child.items_omitted,
        })
    }
}

fn item_bytes(item: &SubagentItem) -> usize {
    serde_json::to_vec(item).map_or(MAX_CHILD_BYTES + 1, |bytes| bytes.len())
}
fn path(root: &Path, session: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(session)
    ))
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let directory = root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    if !fs::symlink_metadata(&directory)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "subagent views directory is not a regular directory",
        ));
    }
    let retained: Vec<_> = retained.iter().map(|id| path(root, id)).collect();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && !retained.contains(&entry.path()) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_child_tails_and_identity_survive_reload_without_a_vendor() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        let mut views = Views::<()>::load(root.path(), &session, "native-root").unwrap();
        for index in 0..=MAX_CHILDREN {
            assert_eq!(
                views.insert(&format!("child-{index}"), "native-root", Some("Child"), ()),
                index < MAX_CHILDREN
            );
        }
        for index in 0..200 {
            views.push(
                "child-0",
                SubagentItem {
                    id: index.to_string(),
                    turn_id: "turn".into(),
                    kind: SubagentItemKind::AssistantMessage,
                    text: "日志🌱".repeat(1000),
                    content_omitted: false,
                    started_at_unix_ms: None,
                    completed_at_unix_ms: None,
                },
            );
        }
        views.save(root.path(), &session).unwrap();
        let views = Views::<()>::load(root.path(), &session, "native-root").unwrap();
        let view = views.read("child-0").unwrap();
        assert!(view.items_omitted);
        assert!(view.items.len() <= 100);
        assert!(serde_json::to_vec(&view.items).unwrap().len() <= MAX_CHILD_BYTES);
        assert_eq!(view.items.last().unwrap().id, "199");
        assert!(view.items.last().unwrap().content_omitted);
        assert!(views.list().subagents_omitted);
        assert!(
            views.list().subagents[0]
                .last_message
                .as_ref()
                .unwrap()
                .text
                .len()
                <= 1024
        );
        assert!(Views::<()>::load(root.path(), &session, "different-native-root").is_err());
        assert!(views.read("foreign").is_err());
        prune_except(root.path(), &[]).unwrap();
        assert!(!path(root.path(), &session).exists());
    }

    #[test]
    fn a_record_moves_with_its_conversation_to_the_session_it_is_in() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        let mut views = Views::<()>::load(root.path(), &session, "first").unwrap();
        views.insert("child", "first", None, ());
        views.insert("nested", "child", None, ());
        views.save(root.path(), &session).unwrap();
        let open = |native: &str| {
            Views::<()>::load_moved(root.path(), &session, native, |former| {
                former == "first" || former == "second"
            })
        };
        let moved = open("second").unwrap();
        assert_eq!(moved.parent, "second");
        assert_eq!(moved.read("child").unwrap().subagent.parent_id, "second");
        assert_eq!(moved.read("nested").unwrap().subagent.parent_id, "child");
        moved.save(root.path(), &session).unwrap();
        // Back where it was, and no session it was never in.
        assert_eq!(open("first").unwrap().parent, "first");
        assert!(Views::<()>::load(root.path(), &session, "first").is_err());
        assert!(Views::<()>::load_moved(root.path(), &session, "first", |_| false).is_err());
    }

    #[test]
    fn owner_closed_ids_ride_the_record_and_old_records_have_none() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        let mut views = Views::<()>::load(root.path(), &session, "native-root").unwrap();
        assert!(views.mark_closed("child-1"));
        assert!(!views.mark_closed("child-1"));
        assert!(views.mark_closed("child-2"));
        views.save(root.path(), &session).unwrap();
        let views = Views::<()>::load(root.path(), &session, "native-root").unwrap();
        assert_eq!(views.closed_ids(), ["child-1", "child-2"]);
        assert!(views.closed_ids().iter().any(|id| id == "child-1"));
        assert!(!views.closed_ids().iter().any(|id| id == "child-3"));
        // A record from before the field existed loads with no closes.
        let old = serde_json::json!({
            "schema_version": 1,
            "session_id": session.as_str(),
            "views": {"parent": "native-root", "children": [], "subagents_omitted": false}
        });
        fs::write(
            path(root.path(), &session),
            serde_json::to_vec(&old).unwrap(),
        )
        .unwrap();
        let views = Views::<()>::load(root.path(), &session, "native-root").unwrap();
        assert!(views.closed_ids().is_empty());
    }

    #[test]
    fn nested_parent_cycles_or_broken_records_are_errors_instead_of_empty_lists() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        let mut views = Views::<()>::load(root.path(), &session, "root").unwrap();
        views.insert("first", "root", None, ());
        views.insert("nested", "first", None, ());
        assert_eq!(views.read("nested").unwrap().subagent.parent_id, "first");
        views.children[0].summary.parent_id = "nested".into();
        views.save(root.path(), &session).unwrap();
        assert!(Views::<()>::load(root.path(), &session, "root").is_err());
        fs::write(path(root.path(), &session), "broken record").unwrap();
        assert!(Views::<()>::load(root.path(), &session, "root").is_err());
    }
}

#[cfg(test)]
#[test]
fn subagent_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let id = SessionId::parse("00000000-0000-4000-8000-000000000001").unwrap();
        // Use a fresh in-memory view; loading the previous one would merge
        // its closed IDs into this generation and make it non-deterministic.
        let views = Views::<()> {
            parent: "native-root".into(),
            children: Vec::new(),
            subagents_omitted: false,
            closed: vec![generation.into()],
        };
        views.save(root, &id).unwrap();
        path(root, &id)
    });
}
