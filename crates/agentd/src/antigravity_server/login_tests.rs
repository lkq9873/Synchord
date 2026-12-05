use std::sync::Mutex;

use tokio::{sync::oneshot, task::JoinHandle};

use super::*;

struct State {
    auth: Option<bool>,
    email: Option<&'static str>,
    methods: Vec<String>,
    invalid_auth_reads: usize,
    answer: Option<oneshot::Receiver<Value>>,
    /// Codes handed to `SubmitLoginAuthCode`, in order.
    codes: Vec<String>,
}

struct Server {
    client: Client,
    state: Arc<Mutex<State>>,
    task: JoinHandle<()>,
    answer: Option<oneshot::Sender<Value>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    async fn new(auth: Option<bool>, email: Option<&'static str>) -> Self {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = oneshot::channel();
        let state = Arc::new(Mutex::new(State {
            auth,
            email,
            methods: vec![],
            invalid_auth_reads: 0,
            answer: Some(rx),
            codes: vec![],
        }));
        let server_state = state.clone();
        let task = tokio::spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    socket = listener.accept() => {
                        let (socket, _) = socket.unwrap();
                        let state = server_state.clone();
                        requests.spawn(async move { respond(socket, state).await; });
                    }
                    result = requests.join_next(), if !requests.is_empty() => {
                        // A request's assertion still fails the test; a
                        // connection the client gave up on (its status
                        // read timed out under load) ends only itself.
                        if let Some(Err(error)) = result && error.is_panic() {
                            std::panic::resume_unwind(error.into_panic());
                        }
                    }
                }
            }
        });
        Self {
            client: Client::new(port, "fixture".into(), 1).unwrap(),
            state,
            task,
            answer: Some(tx),
        }
    }

    fn change(&self, auth: Option<bool>, email: Option<&'static str>) {
        let mut state = self.state.lock().unwrap();
        state.auth = auth;
        state.email = email;
    }

    async fn calls(&self, method: &str, count: usize) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if self
                    .state
                    .lock()
                    .unwrap()
                    .methods
                    .iter()
                    .filter(|m| m.as_str() == method)
                    .count()
                    >= count
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
    }

    fn reply(&mut self, value: Value) {
        self.answer.take().unwrap().send(value).unwrap();
    }

    async fn invalid_auth_read(&self) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.state.lock().unwrap().invalid_auth_reads == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the invalid authentication phase must be observed");
    }

    fn assert_no_logout(&self) {
        assert!(self.state.lock().unwrap().methods.iter().all(|m| matches!(
            m.as_str(),
            "Login"
                | "GetAuthStatus"
                | "GetUserStatus"
                | "SwitchLoginToAuthCode"
                | "SubmitLoginAuthCode"
        )));
    }
}

async fn respond(socket: TcpStream, state: Arc<Mutex<State>>) {
    let mut socket = BufReader::new(socket);
    let mut line = String::new();
    // A client that gave up before or while sending leaves nothing to answer.
    if !matches!(socket.read_line(&mut line).await, Ok(read) if read > 0) {
        return;
    }
    let method = line
        .split_whitespace()
        .nth(1)
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let mut length = 0;
    let mut csrf = false;
    loop {
        line.clear();
        if !matches!(socket.read_line(&mut line).await, Ok(read) if read > 0) {
            return;
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                length = value.trim().parse().unwrap();
            }
            if name.eq_ignore_ascii_case("x-codeium-csrf-token") {
                csrf = value.trim() == "fixture";
            }
        }
    }
    assert!(csrf);
    let mut body = vec![0; length];
    if socket.read_exact(&mut body).await.is_err() {
        return;
    }
    let body = serde_json::from_slice::<Value>(&body).unwrap();
    if method != "SubmitLoginAuthCode" {
        assert_eq!(body, json!({}));
    }
    let (value, answer) = {
        let mut state = state.lock().unwrap();
        state.methods.push(method.clone());
        if method == "GetAuthStatus" && state.auth == Some(false) {
            state.invalid_auth_reads += 1;
        }
        match method.as_str() {
            "Login" => (None, state.answer.take()),
            "GetAuthStatus" => (
                Some(match state.auth {
                    Some(true) => json!({"authResult":{"hasValidAuth":true}}),
                    // Native protobuf JSON may omit the false default entirely.
                    Some(false) => json!({"authResult":{}}),
                    None => json!({"code":"unavailable"}),
                }),
                None,
            ),
            "GetUserStatus" => (
                Some(match state.email {
                    Some(email) => json!({"userStatus":{"email":email}}),
                    None => json!({"userStatus":{"name":"unchanged display name"}}),
                }),
                None,
            ),
            // 2.31.0's page that ends on a code, its prompt as the server gives it.
            "SwitchLoginToAuthCode" => (
                Some(
                    json!({"authUrl":"https://accounts.google.com/o/oauth2/v2/auth?prompt=consent&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback"}),
                ),
                None,
            ),
            // The right code signs another account in; any other is refused
            // as the server refuses one (its words when the link has expired).
            "SubmitLoginAuthCode" => {
                let code = body["code"].as_str().unwrap().to_owned();
                let accepted = code == "4/fixture-code";
                state.codes.push(code);
                if accepted {
                    state.auth = Some(true);
                    state.email = Some("after@example.invalid");
                    (Some(json!({})), None)
                } else {
                    (
                        Some(json!({"retryError":"Sign-in session is no longer active."})),
                        None,
                    )
                }
            }
            _ => panic!("unexpected login method"),
        }
    };
    let value = match answer {
        Some(answer) => match answer.await {
            Ok(value) => value,
            Err(_) => return,
        },
        None => value.unwrap(),
    };
    let status = if value.get("code").is_some() {
        "503 Service Unavailable"
    } else {
        "200 OK"
    };
    let body = serde_json::to_vec(&value).unwrap();
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if socket.get_mut().write_all(header.as_bytes()).await.is_ok() {
        let _ = socket.get_mut().write_all(&body).await;
    }
}

fn timing() -> Timing {
    Timing {
        poll: Duration::from_millis(10),
        status: Duration::from_secs(1),
        login: Duration::from_secs(5),
        submit: Duration::from_secs(1),
    }
}

struct Flow {
    task: JoinHandle<LoginOutcome>,
    output: BufReader<TcpStream>,
    urls: broadcast::Sender<String>,
}

impl Flow {
    async fn start(server: &Server, timing: Timing) -> Self {
        Self::begin(server, timing, false).await
    }

    async fn begin(server: &Server, timing: Timing, paste_code: bool) -> Self {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (relay, _) = listener.accept().await.unwrap();
        let client = server.client.clone();
        let (urls, rx) = broadcast::channel(8);
        let task = tokio::spawn(async move {
            run_login(&client, BufReader::new(relay), rx, timing, paste_code).await
        });
        Self {
            task,
            output: BufReader::new(socket),
            urls,
        }
    }

    /// The terminal's lines up to and including one that contains `words`.
    async fn read_until(&mut self, words: &str) -> String {
        let mut text = String::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let mut line = String::new();
                assert!(
                    self.output.read_line(&mut line).await.unwrap() > 0,
                    "{text}"
                );
                text.push_str(&line);
                if line.contains(words) {
                    return;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no line with {words:?} in {text:?}"));
        text
    }

    /// What the person types into the terminal (the helper's lines).
    async fn type_line(&mut self, line: &str) {
        self.output
            .get_mut()
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn finish(self, expected: LoginOutcome) -> String {
        let Self {
            task,
            mut output,
            urls: _urls,
        } = self;
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap(),
            expected
        );
        let mut text = String::new();
        output.read_to_string(&mut text).await.unwrap();
        let success = expected == LoginOutcome::Succeeded;
        assert_eq!(text.matches(outcome(success)).count(), 1, "{text}");
        assert!(!text.contains(outcome(!success)), "{text}");
        text
    }
}

#[tokio::test]
async fn a_valid_different_account_finishes_without_a_login_reply_or_link() {
    let server = Server::new(Some(true), Some("before@example.invalid")).await;
    let flow = Flow::start(&server, timing()).await;
    server.calls("Login", 1).await;
    server.change(Some(true), Some("after@example.invalid"));
    let text = flow.finish(LoginOutcome::Succeeded).await;
    assert!(!text.contains("example.invalid"));
    server.assert_no_logout();
}

#[tokio::test]
async fn the_same_account_waits_for_login_even_after_multiple_valid_polls() {
    let mut server = Server::new(Some(true), Some(" Same@Example.invalid ")).await;
    let flow = Flow::start(&server, timing()).await;
    server.calls("Login", 1).await;
    server.change(Some(true), Some("same@example.invalid"));
    server.calls("GetUserStatus", 4).await;
    assert!(!flow.task.is_finished());
    server.reply(json!({"authResult":{"hasValidAuth":true}}));
    flow.finish(LoginOutcome::Succeeded).await;
    server.assert_no_logout();
}

#[tokio::test]
async fn a_late_failed_login_cannot_replace_an_account_change_success() {
    let mut server = Server::new(Some(true), Some("before@example.invalid")).await;
    let flow = Flow::start(&server, timing()).await;
    server.calls("Login", 1).await;
    server.change(Some(true), Some("after@example.invalid"));
    flow.finish(LoginOutcome::Succeeded).await;
    server.reply(json!({"authResult":{"hasValidAuth":false}}));
    server.assert_no_logout();
}

#[tokio::test]
async fn login_timeout_performs_a_final_identity_check_and_accepts_a_change() {
    let server = Server::new(Some(true), Some("before@example.invalid")).await;
    let mut timing = timing();
    timing.poll = Duration::from_secs(60);
    timing.login = Duration::from_secs(1);
    let flow = Flow::start(&server, timing).await;
    server.calls("Login", 1).await;
    server.calls("GetUserStatus", 2).await;
    server.change(Some(true), Some("after@example.invalid"));
    flow.finish(LoginOutcome::Succeeded).await;
    server.assert_no_logout();
}

#[tokio::test]
async fn login_failure_accepts_a_changed_valid_account_in_its_final_read() {
    let mut server = Server::new(Some(true), Some("before@example.invalid")).await;
    let mut timing = timing();
    timing.poll = Duration::from_secs(60);
    let flow = Flow::start(&server, timing).await;
    server.calls("Login", 1).await;
    server.calls("GetUserStatus", 2).await;
    server.change(Some(true), Some("after@example.invalid"));
    server.reply(json!({"code":"permission_denied"}));
    flow.finish(LoginOutcome::Succeeded).await;
}

#[tokio::test]
async fn unchanged_or_unknown_identity_is_incomplete_after_timeout() {
    for email in [Some("before@example.invalid"), None] {
        let server = Server::new(Some(true), email).await;
        let mut timing = timing();
        timing.login = Duration::from_millis(100);
        let flow = Flow::start(&server, timing).await;
        server.calls("Login", 1).await;
        // Learning an identity later is not evidence that an unknown initial
        // identity belonged to another account.
        server.change(Some(true), Some("before@example.invalid"));
        flow.finish(LoginOutcome::Incomplete).await;
        server.assert_no_logout();
    }
}

#[tokio::test]
async fn an_account_change_requires_valid_authentication() {
    let server = Server::new(Some(true), Some("before@example.invalid")).await;
    let flow = Flow::start(&server, timing()).await;
    server.calls("Login", 1).await;
    server.change(Some(false), Some("after@example.invalid"));
    server.invalid_auth_read().await;
    assert!(!flow.task.is_finished());
    server.change(Some(true), Some("after@example.invalid"));
    flow.finish(LoginOutcome::Succeeded).await;
    server.assert_no_logout();
}

#[tokio::test]
async fn missing_initial_auth_measurement_cannot_masquerade_as_a_fresh_sign_in() {
    let server = Server::new(None, Some("before@example.invalid")).await;
    let mut timing = timing();
    timing.login = Duration::from_millis(100);
    let flow = Flow::start(&server, timing).await;
    server.calls("Login", 1).await;
    server.change(Some(true), Some("after@example.invalid"));
    flow.urls
        .send("https://accounts.google.com/fixture".into())
        .unwrap();
    flow.finish(LoginOutcome::Incomplete).await;
}

#[tokio::test]
async fn a_fresh_sign_in_keeps_its_link_gate_and_finishes_without_login_reply() {
    let server = Server::new(Some(false), None).await;
    let flow = Flow::start(&server, timing()).await;
    server.calls("Login", 1).await;
    server.change(Some(true), Some("after@example.invalid"));
    server.calls("GetUserStatus", 2).await;
    assert!(!flow.task.is_finished());
    flow.urls
        .send("https://accounts.google.com/fixture".into())
        .unwrap();
    let text = flow.finish(LoginOutcome::Succeeded).await;
    assert!(text.contains("https://accounts.google.com/fixture"));
    server.assert_no_logout();
}

#[tokio::test]
async fn closing_the_terminal_withdraws_the_pending_login_without_logout() {
    let server = Server::new(Some(true), Some("before@example.invalid")).await;
    let flow = Flow::start(&server, timing()).await;
    server.calls("Login", 1).await;
    let Flow {
        task,
        output,
        urls: _urls,
    } = flow;
    drop(output);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap(),
        LoginOutcome::Withdrawn
    );
    server.assert_no_logout();
}

#[tokio::test]
async fn a_code_pasted_from_another_device_signs_in_on_the_running_server() {
    let server = Server::new(Some(true), Some("before@example.invalid")).await;
    let mut flow = Flow::begin(&server, timing(), true).await;
    server.calls("Login", 1).await;
    // Before its link, a code has nowhere to go.
    flow.type_line("4/too-early").await;
    flow.read_until("has not come yet").await;
    // The server's own link ends in this computer's browser; the page with
    // a code is given instead, with Google's account chooser.
    flow.urls
        .send("https://accounts.google.com/o/oauth2/v2/auth?redirect_uri=http%3A%2F%2Flocalhost%3A4242".into())
        .unwrap();
    let link = flow.read_until("oauth-callback").await;
    assert!(link.contains("prompt=select_account%20consent"), "{link}");
    assert!(!link.contains("localhost"), "{link}");
    // The server prints its link again: nothing more is said.
    flow.urls
        .send("https://accounts.google.com/second-link".into())
        .unwrap();
    flow.type_line("  ").await;
    flow.type_line("4/expired-code").await;
    let refused = flow.read_until("did not take that code").await;
    assert!(
        refused.contains("Sign-in session is no longer active. Paste it again"),
        "{refused}"
    );
    assert!(!refused.contains("expired-code"), "{refused}");
    assert!(!refused.contains("second-link"), "{refused}");
    flow.type_line(" 4/fixture-code ").await;
    flow.read_until("Code accepted").await;
    let text = flow.finish(LoginOutcome::Succeeded).await;
    assert!(
        !text.contains("example.invalid") && !text.contains("fixture-code"),
        "{text}"
    );
    assert_eq!(
        server.state.lock().unwrap().codes,
        ["4/expired-code", "4/fixture-code"]
    );
    server.assert_no_logout();
}

#[tokio::test]
async fn without_pasting_a_code_typing_still_withdraws_and_no_code_page_is_asked() {
    let server = Server::new(Some(true), Some("before@example.invalid")).await;
    let mut flow = Flow::start(&server, timing()).await;
    server.calls("Login", 1).await;
    flow.urls
        .send("https://accounts.google.com/fixture".into())
        .unwrap();
    flow.read_until("https://accounts.google.com/fixture").await;
    flow.type_line("4/fixture-code").await;
    // The terminal stays open: the typing alone withdrew it.
    let Flow {
        task,
        output: _output,
        urls: _urls,
    } = flow;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap(),
        LoginOutcome::Withdrawn
    );
    let methods = server.state.lock().unwrap().methods.clone();
    assert!(
        !methods.iter().any(|m| m.contains("AuthCode")),
        "{methods:?}"
    );
}

#[test]
fn the_helper_forwards_each_typed_line_trimmed_and_bounded() {
    let mut relay = Vec::new();
    let long = "x".repeat(TYPED_LIMIT + 10);
    forward_typed(
        std::io::Cursor::new(format!(" 4/code \r\n\n{long}\n")),
        &mut relay,
    );
    let text = String::from_utf8(relay).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "4/code");
    assert_eq!(lines[1], "");
    assert_eq!(lines[2].len(), TYPED_LIMIT);
}
