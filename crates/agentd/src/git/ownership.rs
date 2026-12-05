use synchord_protocol::{GitErrorData, RpcClient, RpcError, RpcId, RpcTransportError};

/// Git uses exit 128 for this refusal as well as for a non-repository. The
/// suggested command also identifies localized variants of the diagnostic.
pub(crate) fn classify(message: &str) -> Option<GitErrorData> {
    (message.starts_with("fatal: detected dubious ownership in repository at ")
        || message.lines().any(|line| {
            line.trim_start()
                .starts_with("git config --global --add safe.directory ")
        }))
    .then_some(GitErrorData::DubiousOwnership)
}

pub(crate) async fn respond(
    client: &RpcClient,
    id: RpcId,
    code: i32,
    message: String,
) -> Result<(), RpcTransportError> {
    let data = classify(&message).map(|kind| serde_json::json!(kind));
    client
        .respond_error_object(
            id,
            RpcError {
                code,
                message,
                data,
            },
        )
        .await
}
