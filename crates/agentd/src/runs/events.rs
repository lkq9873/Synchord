//! Compact invalidations for bounded transports, beside the desktop's full run.
use crate::ServerState;
use serde_json::json;
use synchord_protocol::{
    CollaborationRun, RunChangedNotification, RunDeletedNotification, RunId,
    RunInvalidatedNotification,
};

pub(super) async fn notify(state: &ServerState, run: &CollaborationRun) {
    // The phone host can forward this without copying task, transcript, diffs
    // or checks into a relay WebSocket message. It must fetch the full data.
    let _ = state
        .desktop
        .notify(
            "run.invalidated",
            json!(RunInvalidatedNotification {
                run_id: run.run_id.clone(),
                version: run.version,
            }),
        )
        .await;
    let _ = state
        .desktop
        .notify(
            "run.changed",
            json!(RunChangedNotification { run: run.clone() }),
        )
        .await;
}

pub(super) async fn notify_deleted(state: &ServerState, run_id: &RunId, version: u64) {
    let _ = state
        .desktop
        .notify(
            "run.deleted",
            json!(RunDeletedNotification {
                run_id: run_id.clone(),
                version,
            }),
        )
        .await;
}
