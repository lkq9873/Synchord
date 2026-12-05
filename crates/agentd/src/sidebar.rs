//! Sidebar organization over the durable store: custom sections, their
//! order, the manual order of a section's conversations, and bounded batch
//! filing. Everything here is Synchord-owned metadata in `state.json`; no
//! Agent is called and no conversation's execution folder ever moves.
use std::sync::Arc;

use synchord_protocol::{
    BatchSessionOutcome, BatchUpdateSessionsParams, BatchUpdateSessionsResponse,
    CreateSidebarSectionParams, CreateSidebarSectionResponse, DeleteSidebarSectionParams,
    RenameSidebarSectionParams, ReorderSidebarSectionSessionsParams,
    ReorderSidebarSectionSessionsResponse, ReorderSidebarSectionsParams, RpcClient, RpcRequest,
    SidebarSectionsResponse,
};

use crate::{ServerState, persistence::DurableStoreError};

const INVALID_PARAMS: i32 = -32602;
const NOT_FOUND: i32 = -32004;

fn store_error(error: DurableStoreError) -> (i32, String) {
    let message = error.to_string();
    let code = match &error {
        DurableStoreError::Invalid(reason) if reason.contains("not found") => NOT_FOUND,
        DurableStoreError::Invalid(_) | DurableStoreError::Capacity(_) => INVALID_PARAMS,
        _ => -32603,
    };
    (code, message)
}

fn invalid_params(error: serde_json::Error) -> (i32, String) {
    (INVALID_PARAMS, format!("invalid params: {error}"))
}

async fn handle(
    state: &Arc<ServerState>,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, (i32, String)> {
    let value = match method {
        "sidebar.createSection" => {
            let params: CreateSidebarSectionParams =
                serde_json::from_value(params).map_err(invalid_params)?;
            let (section, sections) = state
                .durable_store
                .lock()
                .await
                .create_section(params.name)
                .map_err(store_error)?;
            serde_json::to_value(CreateSidebarSectionResponse { section, sections })
        }
        "sidebar.renameSection" => {
            let params: RenameSidebarSectionParams =
                serde_json::from_value(params).map_err(invalid_params)?;
            let sections = state
                .durable_store
                .lock()
                .await
                .rename_section(&params.section_id, params.name)
                .map_err(store_error)?;
            serde_json::to_value(SidebarSectionsResponse { sections })
        }
        "sidebar.deleteSection" => {
            let params: DeleteSidebarSectionParams =
                serde_json::from_value(params).map_err(invalid_params)?;
            let sections = state
                .durable_store
                .lock()
                .await
                .delete_section(&params.section_id)
                .map_err(store_error)?;
            serde_json::to_value(SidebarSectionsResponse { sections })
        }
        "sidebar.reorderSections" => {
            let params: ReorderSidebarSectionsParams =
                serde_json::from_value(params).map_err(invalid_params)?;
            let sections = state
                .durable_store
                .lock()
                .await
                .reorder_sections(params.section_ids)
                .map_err(store_error)?;
            serde_json::to_value(SidebarSectionsResponse { sections })
        }
        "sidebar.reorderSectionSessions" => {
            let params: ReorderSidebarSectionSessionsParams =
                serde_json::from_value(params).map_err(invalid_params)?;
            let mut sessions = state
                .durable_store
                .lock()
                .await
                .reorder_section_sessions(&params.section_id, params.session_ids)
                .map_err(store_error)?;
            let links = state.teams.links();
            for session in &mut sessions {
                session.team_lead = links.get(&session.session_id).cloned();
            }
            serde_json::to_value(ReorderSidebarSectionSessionsResponse { sessions })
        }
        "session.batchUpdate" => {
            let params: BatchUpdateSessionsParams =
                serde_json::from_value(params).map_err(invalid_params)?;
            let outcomes = state
                .durable_store
                .lock()
                .await
                .batch_update_sessions(
                    &params.session_ids,
                    params.project_id,
                    params.section_id,
                    params.clear_section,
                    params.archived,
                )
                .map_err(store_error)?;
            // Each filed conversation as `session.update` answers for it,
            // its team tie included.
            let links = state.teams.links();
            let results = outcomes
                .into_iter()
                .map(|(session_id, outcome)| match outcome {
                    Ok(mut session) => {
                        session.team_lead = links.get(&session.session_id).cloned();
                        BatchSessionOutcome {
                            session_id,
                            succeeded: true,
                            error: None,
                            session: Some(session),
                        }
                    }
                    Err(error) => BatchSessionOutcome {
                        session_id,
                        succeeded: false,
                        error: Some(error),
                        session: None,
                    },
                })
                .collect();
            serde_json::to_value(BatchUpdateSessionsResponse { results })
        }
        _ => return Err((-32601, "Unknown sidebar method".into())),
    };
    value.map_err(|error| (-32603, error.to_string()))
}

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> crate::RequestOutcome {
    match handle(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, error)) => client.respond_error(request.id, code, error).await?,
    }
    Ok(true)
}
