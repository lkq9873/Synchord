use super::*;

use crate::path_guard::{contains_folder, contains_workspace, relative_folder, same_folder};

pub(crate) const PROJECT_REQUIRED: &str =
    "This folder does not belong to a project. Add it as a project to change directories.";

pub(crate) struct DirectoryChange {
    pub(crate) destination: StoredSessionIdentity,
    new_projects: Vec<StoredProject>,
    pub(crate) project_added: bool,
}

impl DurableStore {
    pub(crate) fn plan_directory_change(
        &self,
        source: &StoredSessionIdentity,
        path: AgentPath,
        add_project: bool,
    ) -> Result<DirectoryChange, DurableStoreError> {
        validate_text("workspace path", path.as_str(), MAX_PATH_BYTES)
            .map_err(DurableStoreError::Capacity)?;
        let mut destination = source.clone();
        let canonical = Path::new(path.as_str());
        let owned = self.root.join(PROJECTLESS_DIRECTORY);
        if contains_folder(&owned, canonical) {
            let folder = projectless_directory::enclosing(&owned, canonical);
            let belongs = |session: &StoredSessionIdentity| {
                let path = Path::new(session.workspace_path.as_str());
                session.projectless
                    && match &folder {
                        Some(folder) => contains_folder(folder, path),
                        None => same_folder(&owned, path),
                    }
            };
            destination.workspace_path = path;
            destination.workspace_root = std::iter::once(source)
                .chain(&self.state.sessions)
                .find(|session| belongs(session))
                .map_or_else(WorkspaceRootId::new, |session| {
                    session.workspace_root.clone()
                });
            destination.projectless = true;
            if !belongs(source) {
                destination.project_id = None;
                destination.section_id = None;
                destination.section_position = None;
            }
            return Ok(DirectoryChange {
                destination,
                new_projects: Vec::new(),
                project_added: false,
            });
        }

        let managed = crate::worktree::containing_managed(&self.root, &path);
        let matching = self
            .state
            .projects
            .iter()
            .filter(|project| {
                managed.as_ref().is_none_or(|(worktree, _)| {
                    contains_workspace(worktree, &project.workspace_path)
                })
            })
            .filter_map(|project| {
                let relative =
                    relative_folder(Path::new(project.workspace_path.as_str()), canonical)?;
                let source_project =
                    !source.projectless && source.workspace_root == project.workspace_root;
                Some((source_project, project, relative))
            })
            .max_by_key(|(source_project, _, relative)| {
                (
                    *source_project,
                    std::cmp::Reverse(relative.components().count()),
                )
            });
        let mut new_projects = Vec::new();
        let (execution, workspace_path) = match matching {
            Some((_, project, relative)) => (
                project.workspace_root.clone(),
                anchored_path(&project.workspace_path, relative)?,
            ),
            None if add_project || managed.is_some() => {
                let project_path = managed.as_ref().map_or(&path, |(worktree, _)| worktree);
                (new_project(&mut new_projects, project_path), path)
            }
            None => return Err(DurableStoreError::Invalid(PROJECT_REQUIRED.into())),
        };
        validate_text("workspace path", workspace_path.as_str(), MAX_PATH_BYTES)
            .map_err(DurableStoreError::Capacity)?;
        destination.workspace_path = workspace_path;
        destination.workspace_root = execution.clone();
        destination.projectless = false;
        if source.projectless || source.workspace_root != destination.workspace_root {
            let listing = match managed {
                Some((_, repository)) => {
                    if let Some(project) = self.state.projects.iter().find(|project| {
                        same_folder(
                            Path::new(project.workspace_path.as_str()),
                            Path::new(repository.as_str()),
                        )
                    }) {
                        project.workspace_root.clone()
                    } else if add_project {
                        new_project(&mut new_projects, &repository)
                    } else {
                        return Err(DurableStoreError::Invalid(PROJECT_REQUIRED.into()));
                    }
                }
                None => execution,
            };
            destination.list_under(listing);
        }
        let listing = destination.listing_project();
        let project_added = new_projects
            .iter()
            .any(|project| listing.as_ref() == Some(&project.workspace_root));
        Ok(DirectoryChange {
            destination,
            new_projects,
            project_added,
        })
    }

    pub(crate) fn commit_directory_change(
        &mut self,
        source: &StoredSessionIdentity,
        change: &DirectoryChange,
    ) -> Result<(), DurableStoreError> {
        let mut next = self.state.clone();
        let at = next_timestamp(&next)?;
        let current = next
            .sessions
            .iter_mut()
            .find(|s| s.session_id == source.session_id)
            .filter(|s| {
                s.workspace_path == source.workspace_path
                    && s.workspace_root == source.workspace_root
                    && s.projectless == source.projectless
                    && s.native_session_id == source.native_session_id
                    && !s.has_queued_prompts()
            })
            .ok_or_else(|| {
                DurableStoreError::Invalid(
                    "The conversation changed while its directory was being updated.".into(),
                )
            })?;
        let destination = &change.destination;
        if current.native_session_id != destination.native_session_id {
            validate_text(
                "native session ID",
                &destination.native_session_id,
                MAX_NATIVE_ID_BYTES,
            )
            .map_err(DurableStoreError::Capacity)?;
            current
                .native_session_id
                .clone_from(&destination.native_session_id);
        }
        let previous_listing = current.listing_project();
        let same_project = current.projectless == destination.projectless
            && current.workspace_root == destination.workspace_root;
        current.workspace_path = destination.workspace_path.clone();
        current.workspace_root = destination.workspace_root.clone();
        current.projectless = destination.projectless;
        if !same_project {
            current.project_id.clone_from(&destination.project_id);
            if previous_listing != current.listing_project() {
                current.section_id = None;
                current.section_position = None;
            }
        }
        current.updated_at_unix_ms = at;
        let listing = current.listing_project();
        next.projects
            .extend(change.new_projects.iter().cloned().map(|mut project| {
                project.last_opened_at_unix_ms = at;
                project
            }));
        let project_changed = || {
            DurableStoreError::Invalid(
                "The destination project changed while the directory was being updated.".into(),
            )
        };
        if !destination.projectless {
            let project = next
                .projects
                .iter_mut()
                .find(|p| p.workspace_root == destination.workspace_root)
                .ok_or_else(project_changed)?;
            project.last_opened_at_unix_ms = at;
        }
        if let Some(listing) = listing
            && !next.projects.iter().any(|p| p.workspace_root == listing)
        {
            return Err(project_changed());
        }
        // A worktree can require both its execution record and a listing
        // project. Refuse before retention can evict any conversation.
        if next.projects.len() > MAX_PROJECTS
            && next
                .projects
                .iter()
                .filter(|project| project_in_use(&next, &project.workspace_root))
                .count()
                > MAX_PROJECTS
        {
            return Err(DurableStoreError::Capacity(PROJECT_LIMIT.into()));
        }
        normalize_section_positions(&mut next);
        normalize_retention(&mut next);
        self.commit(next)
    }
}

fn new_project(projects: &mut Vec<StoredProject>, path: &AgentPath) -> WorkspaceRootId {
    let workspace_root = WorkspaceRootId::new();
    projects.push(StoredProject {
        workspace_root: workspace_root.clone(),
        workspace_path: path.clone(),
        last_opened_at_unix_ms: 0,
    });
    workspace_root
}

fn anchored_path(root: &AgentPath, relative: PathBuf) -> Result<AgentPath, DurableStoreError> {
    if relative.as_os_str().is_empty() {
        return Ok(root.clone());
    }
    let anchored = Path::new(root.as_str()).join(relative);
    AgentPath::new(anchored.to_string_lossy().into_owned())
        .map_err(|error| DurableStoreError::Invalid(error.to_string()))
}
