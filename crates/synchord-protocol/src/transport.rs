use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use serde_json::Value;
use thiserror::Error;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, Semaphore, mpsc, oneshot};

use crate::{
    INTERNAL_ERROR, RpcError, RpcErrorResponse, RpcId, RpcMessage, RpcNotification, RpcRequest,
    RpcSuccess, decode_message, decode_message_allow_missing_version, encode_message,
};

mod service_scope;

type BoxWriter = Box<dyn AsyncWrite + Send + Unpin>;
type PendingCalls = HashMap<RpcId, oneshot::Sender<Result<Value, RpcError>>>;
const MAX_RPC_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_INBOUND_QUEUE: usize = 64;
const MAX_OVERLOAD_RESPONSES: usize = 16;
/// How long the reader will wait for queue capacity before giving up on a
/// notification.
///
/// A notification carries no id, so there is no overload response to send and
/// no way for either side to learn it was discarded. The throughput round
/// measured what that costs against a real `agentd`: a burst larger than
/// `MAX_INBOUND_QUEUE` loses its excess, a 300-frame burst -- what an ordinary
/// block-buffered Agent produces on one stdout flush -- lost 25-28% of the
/// transcript, and the journal showed no gap because `agentd` numbers only the
/// events it actually processed.
///
/// Waiting instead of discarding costs nothing while the consumer is merely
/// slower than the burst, which is every case measured: the consumer drained at
/// roughly 4,400 events per second, so a 300-frame burst needs about 68 ms. The
/// ceiling exists so a genuinely wedged consumer cannot stall the reader for
/// good; past it the frame is still dropped, but loudly.
const INBOUND_NOTIFICATION_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct RpcClient {
    writer: Arc<Mutex<BoxWriter>>,
    pending: Arc<Mutex<PendingCalls>>,
    next_id: Arc<AtomicI32>,
    service_binding: Arc<std::sync::RwLock<service_scope::Binding>>,
}

impl RpcClient {
    pub async fn call(
        &self,
        method: impl Into<String>,
        params: Value,
    ) -> Result<Value, RpcTransportError> {
        let id = RpcId::Number(self.next_id.fetch_add(1, Ordering::Relaxed));
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().await.insert(id.clone(), sender);

        let message = RpcMessage::Request(RpcRequest::new(id.clone(), method, params));
        if let Err(error) = self.send(message).await {
            self.pending.lock().await.remove(&id);
            return Err(error);
        }

        match receiver.await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(RpcTransportError::Remote {
                code: error.code,
                message: error.message,
                data: error.data,
            }),
            Err(_) => Err(RpcTransportError::ResponseDropped),
        }
    }

    pub async fn notify(
        &self,
        method: impl Into<String>,
        params: Value,
    ) -> Result<(), RpcTransportError> {
        self.send(RpcMessage::Notification(RpcNotification::new(
            method, params,
        )))
        .await
    }

    pub async fn respond_success(&self, id: RpcId, result: Value) -> Result<(), RpcTransportError> {
        self.send(RpcMessage::Success(RpcSuccess::new(id, result)))
            .await
    }

    pub async fn respond_error(
        &self,
        id: RpcId,
        code: i32,
        message: impl Into<String>,
    ) -> Result<(), RpcTransportError> {
        self.send(RpcMessage::Error(RpcErrorResponse::new(id, code, message)))
            .await
    }

    pub async fn respond_error_object(
        &self,
        id: RpcId,
        error: RpcError,
    ) -> Result<(), RpcTransportError> {
        let mut response = RpcErrorResponse::new(id, error.code, &error.message);
        response.error = error;
        self.send(RpcMessage::Error(response)).await
    }

    /// End the peer's input, as closing a child's stdin does: a stdio server
    /// reads the end of its input and exits on its own. Later sends fail.
    pub async fn close(&self) {
        let mut writer = self.writer.lock().await;
        let _ = writer.shutdown().await;
        *writer = Box::new(ClosedWriter);
    }

    async fn send(&self, mut message: RpcMessage) -> Result<(), RpcTransportError> {
        if let Some(scope) = self.service_scope() {
            message.set_service_scope(scope);
        }
        let mut line = encode_message(&message)?;
        line.push('\n');
        let mut writer = self.writer.lock().await;
        writer.write_all(line.as_bytes()).await?;
        writer.flush().await?;
        Ok(())
    }
}

/// What `RpcClient::close` leaves in place of the peer's input: every write
/// fails, as it would on a closed pipe.
struct ClosedWriter;

impl AsyncWrite for ClosedWriter {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        _: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::task::Poll::Ready(Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "RPC connection closed",
        )))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

#[derive(Clone, Debug)]
pub enum RpcInbound {
    Request(RpcRequest),
    Notification(RpcNotification),
    ProtocolError(String),
}

pub struct RpcInbox {
    receiver: mpsc::Receiver<RpcInbound>,
}

impl RpcInbox {
    pub async fn recv(&mut self) -> Option<RpcInbound> {
        self.receiver.recv().await
    }

    pub fn try_recv(&mut self) -> Option<RpcInbound> {
        self.receiver.try_recv().ok()
    }
}

pub fn connect_rpc<R, W>(reader: R, writer: W) -> (RpcClient, RpcInbox)
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let writer: BoxWriter = Box::new(writer);
    let pending = Arc::new(Mutex::new(HashMap::new()));
    let (sender, receiver) = mpsc::channel(MAX_INBOUND_QUEUE);
    let client = RpcClient {
        writer: Arc::new(Mutex::new(writer)),
        pending: Arc::clone(&pending),
        next_id: Arc::new(AtomicI32::new(1)),
        service_binding: service_scope::binding(),
    };

    tokio::spawn(read_loop(
        reader,
        pending,
        Sink::Queue(sender),
        client.clone(),
        false,
    ));

    (client, RpcInbox { receiver })
}

/// Where a routed connection's reader hands each inbound frame, in the order
/// it arrived; `None` once the peer's output has ended. It runs on the reader
/// and must not block.
pub type InboundRoute = Arc<dyn Fn(&RpcClient, Option<RpcInbound>) + Send + Sync>;

/// Connects with inbound frames handed to `route` by the reader itself: a
/// notification is routed before a response that followed it on the wire
/// reaches its call, as it would be queued in an inbox. For one process whose
/// frames go to several consumers.
pub fn connect_rpc_routed<R, W>(
    reader: R,
    writer: W,
    allow_missing_version: bool,
    route: InboundRoute,
) -> RpcClient
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let writer: BoxWriter = Box::new(writer);
    let pending = Arc::new(Mutex::new(HashMap::new()));
    let client = RpcClient {
        writer: Arc::new(Mutex::new(writer)),
        pending: Arc::clone(&pending),
        next_id: Arc::new(AtomicI32::new(1)),
        service_binding: service_scope::binding(),
    };
    tokio::spawn(read_loop(
        reader,
        pending,
        Sink::Route(route),
        client.clone(),
        allow_missing_version,
    ));
    client
}

/// A reader's inbound frames: queued for an inbox, or routed on the spot.
enum Sink {
    Queue(mpsc::Sender<RpcInbound>),
    Route(InboundRoute),
}

impl Sink {
    /// Admit one frame, and say whether the reader should keep going.
    async fn admit(
        &self,
        client: &RpcClient,
        overload_slots: &Arc<Semaphore>,
        inbound: RpcInbound,
    ) -> bool {
        match self {
            Self::Queue(sender) => try_queue_inbound(sender, client, overload_slots, inbound).await,
            Self::Route(route) => {
                route(client, Some(inbound));
                true
            }
        }
    }
}

/// Connects to an observed native peer that omits `jsonrpc` on inbound frames.
/// Outbound frames remain standard JSON-RPC 2.0.
pub fn connect_rpc_allow_missing_version<R, W>(reader: R, writer: W) -> (RpcClient, RpcInbox)
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let writer: BoxWriter = Box::new(writer);
    let pending = Arc::new(Mutex::new(HashMap::new()));
    let (sender, receiver) = mpsc::channel(MAX_INBOUND_QUEUE);
    let client = RpcClient {
        writer: Arc::new(Mutex::new(writer)),
        pending: Arc::clone(&pending),
        next_id: Arc::new(AtomicI32::new(1)),
        service_binding: service_scope::binding(),
    };

    tokio::spawn(read_loop(
        reader,
        pending,
        Sink::Queue(sender),
        client.clone(),
        true,
    ));

    (client, RpcInbox { receiver })
}

async fn read_loop<R>(
    reader: R,
    pending: Arc<Mutex<PendingCalls>>,
    sink: Sink,
    client: RpcClient,
    allow_missing_version: bool,
) where
    R: AsyncRead + Send + Unpin + 'static,
{
    let mut reader = BufReader::new(reader);
    let overload_slots = Arc::new(Semaphore::new(MAX_OVERLOAD_RESPONSES));
    loop {
        match read_bounded_line(&mut reader, MAX_RPC_FRAME_BYTES).await {
            Ok(Some(line)) => {
                let decoded = if allow_missing_version {
                    decode_message_allow_missing_version(&line)
                } else {
                    decode_message(&line)
                };
                if let Ok(message) = &decoded
                    && let Some(keep_reading) =
                        service_scope::reject(&client, &sink, &overload_slots, message).await
                {
                    if !keep_reading {
                        break;
                    }
                    continue;
                }
                match decoded {
                    Ok(RpcMessage::Request(request)) => {
                        if !sink
                            .admit(&client, &overload_slots, RpcInbound::Request(request))
                            .await
                        {
                            break;
                        }
                    }
                    Ok(RpcMessage::Notification(notification)) => {
                        if !sink
                            .admit(
                                &client,
                                &overload_slots,
                                RpcInbound::Notification(notification),
                            )
                            .await
                        {
                            break;
                        }
                    }
                    Ok(RpcMessage::Success(response)) => {
                        if let Some(call) = pending.lock().await.remove(&response.id) {
                            let _ = call.send(Ok(response.result));
                        }
                    }
                    Ok(RpcMessage::Error(response)) => {
                        if let Some(call) = pending.lock().await.remove(&response.id) {
                            let _ = call.send(Err(response.error));
                        }
                    }
                    Err(error) => {
                        if !sink
                            .admit(
                                &client,
                                &overload_slots,
                                RpcInbound::ProtocolError(error.to_string()),
                            )
                            .await
                        {
                            break;
                        }
                    }
                }
            }
            Ok(None) => break,
            Err(error) => {
                let inbound = RpcInbound::ProtocolError(error.to_string());
                match &sink {
                    Sink::Queue(sender) => {
                        let _ = sender.try_send(inbound);
                    }
                    Sink::Route(route) => route(&client, Some(inbound)),
                }
                break;
            }
        }
    }
    if let Sink::Route(route) = &sink {
        route(&client, None);
    }

    let mut calls = pending.lock().await;
    for (_, call) in calls.drain() {
        let _ = call.send(Err(RpcError {
            code: INTERNAL_ERROR,
            message: "RPC connection closed".to_owned(),
            data: None,
        }));
    }
}

/// Admit one inbound frame, and say whether the reader should keep going.
///
/// A **request** that does not fit is refused with a bounded overload response:
/// it has an id, so the sender learns about it, and the reader must not wait on
/// a full queue for something it can answer immediately.
///
/// A **notification** that does not fit is *waited* for, up to
/// `INBOUND_NOTIFICATION_WAIT`. It has no id and no failure channel, so
/// discarding it silently is invisible to both sides -- for `session/update`
/// that means transcript content gone with nothing to attribute it to.
///
/// Waiting here cannot deadlock, and the reason is worth stating rather than
/// remembering. Responses never pass through this queue at all: `read_loop`
/// routes them straight to the pending-call table, so a reverse response is
/// never behind a queued frame in the sense that matters. What a wait can delay
/// is a response arriving *after* an unadmitted notification on the same pipe,
/// and that is only a deadlock if the consumer needs that response to drain.
/// None of them do: `agentd`'s main loop dispatches to a task set, the ACP inbox
/// loop's per-event work is a journal append plus a Desktop notification, and
/// An earlier change moved the one place that awaited the Desktop -- approval answering --
/// off that loop. The ceiling covers the case where that reasoning is wrong
/// anyway.
async fn try_queue_inbound(
    sender: &mpsc::Sender<RpcInbound>,
    client: &RpcClient,
    overload_slots: &Arc<Semaphore>,
    inbound: RpcInbound,
) -> bool {
    let pending = match sender.try_send(inbound) {
        Ok(()) => return true,
        Err(mpsc::error::TrySendError::Closed(_)) => return false,
        Err(mpsc::error::TrySendError::Full(RpcInbound::Request(request))) => {
            if let Ok(permit) = Arc::clone(overload_slots).try_acquire_owned() {
                let client = client.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ = client
                        .respond_error(
                            request.id,
                            INTERNAL_ERROR,
                            "RPC inbound request capacity exceeded",
                        )
                        .await;
                });
            }
            return true;
        }
        Err(mpsc::error::TrySendError::Full(pending)) => pending,
    };
    let described = match &pending {
        RpcInbound::Notification(notification) => notification.method.clone(),
        RpcInbound::ProtocolError(_) => "protocol error".to_owned(),
        RpcInbound::Request(_) => unreachable!("requests are answered above"),
    };
    match sender
        .send_timeout(pending, INBOUND_NOTIFICATION_WAIT)
        .await
    {
        Ok(()) => true,
        Err(mpsc::error::SendTimeoutError::Closed(_)) => false,
        Err(mpsc::error::SendTimeoutError::Timeout(_)) => {
            // Still dropped, because the alternative is an unbounded queue or a
            // reader that never resumes. Loud, because the previous version of
            // this was the silent half of the defect.
            eprintln!(
                "RPC inbound queue stalled for {}s; dropped a {described} notification",
                INBOUND_NOTIFICATION_WAIT.as_secs()
            );
            true
        }
    }
}

async fn read_bounded_line<R>(reader: &mut R, maximum: usize) -> std::io::Result<Option<String>>
where
    R: AsyncBufRead + Unpin,
{
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if bytes.is_empty() {
                return Ok(None);
            }
            break;
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let content = newline.unwrap_or(available.len());
        if bytes.len().saturating_add(content) > maximum {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("RPC frame exceeds the {maximum}-byte limit"),
            ));
        }
        bytes.extend_from_slice(&available[..content]);
        let consumed = content + usize::from(newline.is_some());
        reader.consume(consumed);
        if newline.is_some() {
            break;
        }
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    String::from_utf8(bytes).map(Some).map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("RPC frame is not UTF-8: {error}"),
        )
    })
}

#[derive(Debug, Error)]
pub enum RpcTransportError {
    #[error("RPC I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("RPC JSON encoding failed: {0}")]
    Encode(#[from] serde_json::Error),
    #[error("remote RPC error {code}: {message}")]
    Remote {
        code: i32,
        message: String,
        /// The error object's `data`, where a peer puts what its message
        /// only spells: MSP's `kind` and `reason`, for one.
        data: Option<Value>,
    },
    #[error("RPC response channel closed before a response arrived")]
    ResponseDropped,
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex, split};

    use super::*;

    #[tokio::test]
    async fn both_peers_can_issue_requests() {
        let (side_a, side_b) = duplex(4096);
        let (read_a, write_a) = split(side_a);
        let (read_b, write_b) = split(side_b);
        let (client_a, mut inbox_a) = connect_rpc(read_a, write_a);
        let (client_b, mut inbox_b) = connect_rpc(read_b, write_b);

        let responder_a = client_a.clone();
        let task_a = tokio::spawn(async move {
            if let Some(RpcInbound::Request(request)) = inbox_a.recv().await {
                assert_eq!(request.method, "from-b");
                responder_a
                    .respond_success(request.id, json!({"peer": "a"}))
                    .await
                    .unwrap();
            }
        });
        let responder_b = client_b.clone();
        let task_b = tokio::spawn(async move {
            if let Some(RpcInbound::Request(request)) = inbox_b.recv().await {
                assert_eq!(request.method, "from-a");
                responder_b
                    .respond_success(request.id, json!({"peer": "b"}))
                    .await
                    .unwrap();
            }
        });

        let (reply_a, reply_b) = tokio::join!(
            client_a.call("from-a", json!({})),
            client_b.call("from-b", json!({}))
        );
        assert_eq!(reply_a.unwrap(), json!({"peer": "b"}));
        assert_eq!(reply_b.unwrap(), json!({"peer": "a"}));
        task_a.await.unwrap();
        task_b.await.unwrap();
    }

    /// Closing ends the peer's input, as closing a child's stdin does, and
    /// every clone's later sends fail rather than reach it.
    #[tokio::test]
    async fn close_ends_the_peers_input() {
        let (side_a, side_b) = duplex(4096);
        let (read_a, write_a) = split(side_a);
        let (read_b, _write_b) = split(side_b);
        let (client, _inbox) = connect_rpc(read_a, write_a);
        let clone = client.clone();
        client.notify("before", json!({})).await.unwrap();
        client.close().await;
        let mut lines = BufReader::new(read_b).lines();
        assert!(lines.next_line().await.unwrap().unwrap().contains("before"));
        assert_eq!(lines.next_line().await.unwrap(), None);
        assert!(clone.notify("after", json!({})).await.is_err());
        assert!(clone.call("after", json!({})).await.is_err());
    }

    #[tokio::test]
    async fn queued_requests_do_not_block_a_reverse_call_response() {
        let (side_a, side_b) = duplex(256 * 1024);
        let (read_a, write_a) = split(side_a);
        let (read_b, mut write_b) = split(side_b);
        let (client_a, mut inbox_a) = connect_rpc(read_a, write_a);

        let reverse =
            tokio::spawn(async move { client_a.call("client.approval", json!({})).await });
        let mut lines = BufReader::new(read_b).lines();
        let outbound = lines.next_line().await.unwrap().unwrap();
        let outbound: RpcMessage = serde_json::from_str(&outbound).unwrap();
        let RpcMessage::Request(outbound) = outbound else {
            panic!("expected reverse request");
        };

        for id in 0..MAX_INBOUND_QUEUE {
            let request = RpcMessage::Request(RpcRequest::new(
                RpcId::Number(10_000 + i32::try_from(id).unwrap()),
                "queued.request",
                json!({}),
            ));
            let mut line = encode_message(&request).unwrap();
            line.push('\n');
            write_b.write_all(line.as_bytes()).await.unwrap();
        }
        let overflow = RpcMessage::Request(RpcRequest::new(
            RpcId::Number(20_000),
            "overflow.request",
            json!({}),
        ));
        let mut overflow_line = encode_message(&overflow).unwrap();
        overflow_line.push('\n');
        write_b.write_all(overflow_line.as_bytes()).await.unwrap();
        let response = RpcMessage::Success(RpcSuccess::new(outbound.id, json!({"ok": true})));
        let mut line = encode_message(&response).unwrap();
        line.push('\n');
        write_b.write_all(line.as_bytes()).await.unwrap();
        write_b.flush().await.unwrap();

        let result = tokio::time::timeout(std::time::Duration::from_secs(1), reverse)
            .await
            .expect("reverse response must not wait for the request consumer")
            .unwrap()
            .unwrap();
        assert_eq!(result, json!({"ok": true}));
        for _ in 0..MAX_INBOUND_QUEUE {
            assert!(matches!(inbox_a.recv().await, Some(RpcInbound::Request(_))));
        }
        let overload_response = lines.next_line().await.unwrap().unwrap();
        let overload_response: RpcMessage = serde_json::from_str(&overload_response).unwrap();
        let RpcMessage::Error(overload_response) = overload_response else {
            panic!("expected overload response");
        };
        assert_eq!(overload_response.id, RpcId::Number(20_000));
    }

    /// Feed more notifications than the inbound queue holds, then drain.
    ///
    /// The throughput round measured this against a real `agentd`: a burst
    /// larger than `MAX_INBOUND_QUEUE` loses its excess, and because `agentd`
    /// assigns a sequence number only to an event it actually processed, the
    /// journal shows no gap. A block-buffered Agent -- the ordinary case for a
    /// CLI writing to a pipe -- produces exactly such a burst, and 300 frames
    /// measured 25-28% of the transcript silently gone.
    ///
    /// A notification is not a request: there is no id to answer with an
    /// overload error, so accepting and discarding it is invisible to both
    /// sides. That is what makes this different from the request path, which
    /// `queued_requests_do_not_block_a_reverse_call_response` covers.
    #[tokio::test]
    async fn a_burst_larger_than_the_queue_still_delivers_every_notification() {
        let burst = MAX_INBOUND_QUEUE * 3;
        let (side_a, side_b) = duplex(1024 * 1024);
        let (read_a, write_a) = split(side_a);
        let (read_b, mut write_b) = split(side_b);
        let (_client_a, mut inbox_a) = connect_rpc(read_a, write_a);
        drop(read_b);

        for index in 0..burst {
            let notification = RpcMessage::Notification(RpcNotification::new(
                "session/update",
                json!({"index": index}),
            ));
            let mut line = encode_message(&notification).unwrap();
            line.push('\n');
            write_b.write_all(line.as_bytes()).await.unwrap();
        }
        write_b.flush().await.unwrap();
        // Let the reader move the whole burst before anything is drained, which
        // is what a buffered Agent's single flush does.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        let mut seen = Vec::new();
        while seen.len() < burst {
            match tokio::time::timeout(std::time::Duration::from_secs(2), inbox_a.recv()).await {
                Ok(Some(RpcInbound::Notification(notification))) => {
                    seen.push(notification.params["index"].as_u64().unwrap());
                }
                Ok(Some(_)) => continue,
                _ => break,
            }
        }
        assert_eq!(
            seen.len(),
            burst,
            "{} of {burst} notifications were accepted and discarded",
            burst - seen.len()
        );
        assert!(
            seen.iter().copied().eq(0..burst as u64),
            "the burst arrived out of order"
        );
    }

    /// A consumer that never drains must not stall the reader for good.
    ///
    /// This is the other half of making notification admission wait. The wait
    /// has a ceiling, so a wedged consumer costs a bounded delay and a loud
    /// diagnostic rather than a reader that never resumes. The assertion is not
    /// "it did not hang" -- it is that the reader gave up on the frames it could
    /// not admit and went on to a later one, which is the contract the ceiling
    /// exists to provide. Without the ceiling this test hangs instead of
    /// failing, which is how it was verified.
    #[tokio::test(start_paused = true)]
    async fn a_consumer_that_never_drains_does_not_stall_the_reader_for_good() {
        let (side_a, side_b) = duplex(1024 * 1024);
        let (read_a, write_a) = split(side_a);
        let (read_b, mut write_b) = split(side_b);
        let (_client_a, mut inbox_a) = connect_rpc(read_a, write_a);
        drop(read_b);

        let write = async |write_b: &mut (dyn tokio::io::AsyncWrite + Send + Unpin), index: u64| {
            let notification = RpcMessage::Notification(RpcNotification::new(
                "session/update",
                json!({"index": index}),
            ));
            let mut line = encode_message(&notification).unwrap();
            line.push('\n');
            write_b.write_all(line.as_bytes()).await.unwrap();
            write_b.flush().await.unwrap();
        };

        // Exactly fills the queue, then two the reader cannot admit.
        for index in 0..(MAX_INBOUND_QUEUE as u64 + 2) {
            write(&mut write_b, index).await;
        }
        // The paused clock advances while every task is parked, so both
        // ceilings expire here without the test waiting ten real seconds.
        tokio::time::sleep(INBOUND_NOTIFICATION_WAIT * 3).await;
        write(&mut write_b, 999).await;
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;

        let mut seen = Vec::new();
        while let Some(inbound) = inbox_a.try_recv() {
            if let RpcInbound::Notification(notification) = inbound {
                seen.push(notification.params["index"].as_u64().unwrap());
            }
        }
        assert_eq!(
            seen.len(),
            MAX_INBOUND_QUEUE,
            "the queue admitted a different number of frames than it holds"
        );
        assert!(
            seen.iter().copied().eq(0..MAX_INBOUND_QUEUE as u64),
            "the admitted prefix is not the frames that arrived first"
        );

        // The reader moved past the two it could not admit rather than staying
        // blocked on them: draining one slot lets the *later* frame in.
        let Some(RpcInbound::Notification(next)) = inbox_a.try_recv().or_else(|| {
            // One slot is free now; give the reader a moment to use it.
            None
        }) else {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let Some(RpcInbound::Notification(next)) = inbox_a.try_recv() else {
                panic!("the reader never admitted the frame written after the stall");
            };
            assert_eq!(next.params["index"].as_u64().unwrap(), 999);
            return;
        };
        assert_eq!(next.params["index"].as_u64().unwrap(), 999);
    }

    /// Arrival order is the order the consumer sees, and `agentd` depends on it:
    /// `emit` assigns `seq` in consumption order, so reordering here would
    /// reorder the durable transcript.
    #[tokio::test]
    async fn notifications_keep_their_arrival_order() {
        let count = MAX_INBOUND_QUEUE / 2;
        let (side_a, side_b) = duplex(1024 * 1024);
        let (read_a, write_a) = split(side_a);
        let (read_b, mut write_b) = split(side_b);
        let (_client_a, mut inbox_a) = connect_rpc(read_a, write_a);
        drop(read_b);

        for index in 0..count {
            let notification = RpcMessage::Notification(RpcNotification::new(
                "session/update",
                json!({"index": index}),
            ));
            let mut line = encode_message(&notification).unwrap();
            line.push('\n');
            write_b.write_all(line.as_bytes()).await.unwrap();
        }
        write_b.flush().await.unwrap();

        for index in 0..count {
            let Some(RpcInbound::Notification(notification)) = inbox_a.recv().await else {
                panic!("notification {index} never arrived");
            };
            assert_eq!(notification.params["index"].as_u64().unwrap(), index as u64);
        }
    }

    #[tokio::test]
    async fn oversized_frames_stop_without_allocating_the_full_line() {
        let input = b"123456789\n";
        let mut reader = BufReader::new(&input[..]);
        let error = read_bounded_line(&mut reader, 8).await.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("8-byte limit"));
    }
}
