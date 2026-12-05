//! Native test program: no shell/Python/credentials/model, finite lifetimes.
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(windows)]
mod claude_purge;
#[cfg(windows)]
mod grok_history;

fn record(role: &str) {
    record_id(role, std::process::id());
}
fn record_id(role: &str, pid: u32) {
    if let Some(path) = std::env::var_os("SYNCHORD_FIXTURE_PIDS") {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(file, "{}", json!({"pid":pid,"role":role})).unwrap();
        file.sync_all().unwrap();
    }
}
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(windows)]
    {
        if let [command, path, ready] = args.as_slice()
            && command == "--hold-grok-history"
        {
            grok_history::hold(path.as_ref(), ready.as_ref());
            return;
        }
        match std::env::var("SYNCHORD_FIXTURE_MODE").as_deref() {
            Ok("claude-purge") => return claude_purge::run(&args),
            Ok("grok-history") => return grok_history::run(&args),
            _ => {}
        }
    }
    if args.first().is_some_and(|arg| arg == "--version") {
        println!("codex-cli 0.164.0-native-fixture");
        return;
    }
    if std::env::var("SYNCHORD_FIXTURE_MODE").as_deref() == Ok("auth-ready") {
        record("auth");
        println!("https://example.invalid/device\r\nCODE-1234");
        std::io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(90));
        return;
    }
    if args.first().is_some_and(|arg| arg == "--leaf") {
        record("leaf");
        std::thread::sleep(Duration::from_secs(90));
        return;
    }
    record("native");
    #[cfg(windows)]
    if std::env::var_os("SYNCHORD_FIXTURE_RECORD_ANCESTORS").is_some() {
        let parent = synchord_platform::parent_process_id(std::process::id())
            .unwrap()
            .unwrap();
        let grandparent = synchord_platform::parent_process_id(parent)
            .unwrap()
            .unwrap();
        record_id("powershell", parent);
        record_id("cmd", grandparent);
    }
    let mut leaf = Command::new(std::env::current_exe().unwrap())
        .arg("--leaf")
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mode = std::env::var("SYNCHORD_FIXTURE_MODE").unwrap_or_else(|_| "codex".into());
    if mode == "leader-exit" {
        // Keep stdout in the child after the launcher exits: cleanup must use
        // retained Job ownership, never taskkill's now-missing parent PID.
        let gate = std::path::PathBuf::from(std::env::var_os("SYNCHORD_FIXTURE_PIDS").unwrap())
            .with_extension("release");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !gate.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Deliberately leave the descendant and its stdout alive for the
        // supervisor's retained Job to reap; this is the behavior under test.
        std::process::exit(0);
    }
    if mode == "hang" {
        std::thread::sleep(Duration::from_secs(90));
        let _ = leaf.kill();
        let _ = leaf.wait();
        return;
    }
    let stdin = std::io::stdin();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let Ok(frame) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = frame.get("id") else { continue };
        let params = &frame["params"];
        let result = match frame["method"].as_str().unwrap_or("") {
            "initialize" => {
                json!({"userAgent":"codex-cli 0.164.0 fixture","platformFamily":"windows"})
            }
            "config/read" => {
                // Codex reports user and system layers even without a project config.
                let config_home = std::env::var_os("CODEX_HOME")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| std::env::current_dir().unwrap().join(".codex"));
                json!({
                    "config": {},
                    "origins": {},
                    "layers": [
                        {"name":{"type":"user","file":config_home.join("config.toml"),"profile":null},
                         "config":{},"version":"fixture"},
                        {"name":{"type":"system","file":config_home.join("system").join("config.toml")},
                         "config":{},"version":"fixture"}
                    ]
                })
            }
            "model/list" => {
                json!({"data":[{"id":"gpt-fixture","model":"gpt-fixture","displayName":"Fixture",
                "defaultReasoningEffort":"low","supportedReasoningEfforts":[{"reasoningEffort":"low","description":"Fixture"}],"isDefault":true}]})
            }
            "thread/start" | "thread/resume" => {
                let id = params["threadId"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                json!({"thread":{"id":id,
                "cwd":params["cwd"],"model":"gpt-fixture","status":{"type":"idle"}},
                "model":"gpt-fixture","modelProvider":"fixture","reasoningEffort":"low",
                "approvalPolicy":"never","approvalsReviewer":"user","sandbox":{"type":"dangerFullAccess"}})
            }
            "thread/read" => {
                json!({"thread":{"id":params["threadId"],"turns":[]}})
            }
            _ => json!({}),
        };
        println!("{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
        std::io::stdout().flush().unwrap();
    }
    let _ = leaf.kill();
    let _ = leaf.wait();
}
