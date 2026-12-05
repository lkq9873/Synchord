use super::*;
use crate::{SERVICE_SCOPE_MISMATCH, ServiceScope};
use std::sync::RwLock;

#[derive(Default)]
pub(super) struct Binding {
    scope: Option<ServiceScope>,
    required: bool,
}

impl RpcClient {
    /// Pin this pipe to one process incarnation. Binding cannot be replaced;
    /// requiring scopes is sticky. Native vendor pipes remain unconfigured.
    pub fn bind_service_scope(&self, scope: ServiceScope, required: bool) -> Result<(), String> {
        let mut binding = self
            .service_binding
            .write()
            .expect("service binding poisoned");
        if binding.scope.as_ref().is_some_and(|old| old != &scope) {
            return Err(
                "A live RPC connection cannot be rebound to another service instance".into(),
            );
        }
        binding.scope = Some(scope);
        binding.required |= required;
        Ok(())
    }

    pub fn service_scope(&self) -> Option<ServiceScope> {
        self.service_binding
            .read()
            .expect("service binding poisoned")
            .scope
            .clone()
    }

    /// Also checked at dispatch: a frame can already be queued when the
    /// initialization request upgrades this connection to require scopes.
    pub fn validate_service_scope(&self, received: Option<&ServiceScope>) -> Result<(), RpcError> {
        let binding = self
            .service_binding
            .read()
            .expect("service binding poisoned");
        let Some(expected) = binding.scope.as_ref() else {
            return Ok(());
        };
        if received == Some(expected) || (received.is_none() && !binding.required) {
            return Ok(());
        }
        Err(RpcError {
            code: SERVICE_SCOPE_MISMATCH,
            message: "This message belongs to another Synchord service or an expired service instance; use its original connection".into(),
            data: Some(serde_json::json!({
                "kind":"service_scope_mismatch", "expected":expected, "received":received
            })),
        })
    }
}

pub(super) fn binding() -> Arc<RwLock<Binding>> {
    Arc::new(RwLock::new(Binding::default()))
}

/// None: valid. Some(true): rejected, continue reading. Some(false): closed.
/// A foreign response never consumes a pending approval/question with the same
/// numeric RPC ID. Its original owner's correctly scoped reply can still win.
pub(super) async fn reject(
    client: &RpcClient,
    sink: &Sink,
    slots: &Arc<Semaphore>,
    message: &RpcMessage,
) -> Option<bool> {
    let error = client
        .validate_service_scope(message.service_scope())
        .err()?;
    if let RpcMessage::Request(request) = message {
        Some(matches!(
            tokio::time::timeout(
                Duration::from_secs(2),
                client.respond_error_object(request.id.clone(), error)
            )
            .await,
            Ok(Ok(()))
        ))
    } else {
        Some(
            sink.admit(client, slots, RpcInbound::ProtocolError(error.message))
                .await,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex, split};
    use tokio::time::timeout;

    fn scope() -> ServiceScope {
        ServiceScope {
            service_id: crate::ServiceId::new(),
            instance_id: crate::ServiceInstanceId::new(),
        }
    }

    #[tokio::test]
    async fn foreign_success_and_error_cannot_settle_an_approval_with_the_same_rpc_id() {
        let (local, remote) = duplex(16_384);
        let (read, write) = split(local);
        let (remote_read, mut remote_write) = split(remote);
        let (client, mut inbox) = connect_rpc(read, write);
        let owner = scope();
        client.bind_service_scope(owner.clone(), true).unwrap();
        let mut reader = BufReader::new(remote_read);
        let caller = client.clone();
        let call = tokio::spawn(async move {
            caller
                .call("approval.request", json!({"sessionId":"same-local-id"}))
                .await
        });
        let mut line = String::new();
        timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["serviceScope"], json!(owner));
        for field in ["result", "error"] {
            let value = if field == "result" {
                json!({"optionId":"accept"})
            } else {
                json!({"code":-1,"message":"wrong source"})
            };
            let mut response = json!({"jsonrpc":"2.0","id":request["id"],"serviceScope":scope()});
            response[field] = value;
            remote_write
                .write_all(format!("{response}\n").as_bytes())
                .await
                .unwrap();
            assert!(matches!(
                timeout(Duration::from_secs(2), inbox.recv()).await.unwrap(),
                Some(RpcInbound::ProtocolError(_))
            ));
            assert!(
                !call.is_finished(),
                "foreign {field} consumed the owner's pending approval"
            );
        }
        let correct = json!({"jsonrpc":"2.0","id":request["id"],"serviceScope":owner,"result":{"optionId":"decline"}});
        remote_write
            .write_all(format!("{correct}\n").as_bytes())
            .await
            .unwrap();
        assert_eq!(
            timeout(Duration::from_secs(2), call)
                .await
                .unwrap()
                .unwrap()
                .unwrap()["optionId"],
            "decline"
        );
    }

    #[tokio::test]
    async fn requests_notifications_and_replies_are_bound_and_cannot_be_downgraded_or_rebound() {
        let (local, remote) = duplex(16_384);
        let (read, write) = split(local);
        let (remote_read, mut remote_write) = split(remote);
        let (client, mut inbox) = connect_rpc(read, write);
        let owner = scope();
        client.bind_service_scope(owner.clone(), true).unwrap();
        client.bind_service_scope(owner.clone(), false).unwrap();
        assert!(client.bind_service_scope(scope(), true).is_err());
        assert!(client.validate_service_scope(None).is_err());
        let mut reader = BufReader::new(remote_read);
        let bad = json!({"jsonrpc":"2.0","id":7,"method":"terminal.close","params":{},"serviceScope":scope()});
        remote_write
            .write_all(format!("{bad}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        let error: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(error["error"]["code"], SERVICE_SCOPE_MISMATCH);
        assert_eq!(error["serviceScope"], json!(owner));
        // A foreign notification is diagnosed, never delivered as terminal data.
        let bad =
            json!({"jsonrpc":"2.0","method":"terminal.output","params":{},"serviceScope":scope()});
        remote_write
            .write_all(format!("{bad}\n").as_bytes())
            .await
            .unwrap();
        assert!(matches!(
            timeout(Duration::from_secs(2), inbox.recv()).await.unwrap(),
            Some(RpcInbound::ProtocolError(_))
        ));
        client
            .notify("terminal.output", json!({"data":"owned"}))
            .await
            .unwrap();
        client
            .respond_success(RpcId::Number(8), json!({}))
            .await
            .unwrap();
        client
            .respond_error(RpcId::Number(9), -1, "owned")
            .await
            .unwrap();
        for _ in 0..3 {
            line.clear();
            timeout(Duration::from_secs(2), reader.read_line(&mut line))
                .await
                .unwrap()
                .unwrap();
            let message: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(message["serviceScope"], json!(owner));
        }
    }
}
