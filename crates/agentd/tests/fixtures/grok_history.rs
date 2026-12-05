//! The native ACP history and holder fixture runs without an account.

use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

pub(super) fn hold(path: &Path, ready: &Path) {
    // The default Windows shares include FILE_SHARE_DELETE. A simple attempt
    // to delete the file could succeed while this process still writes it.
    let _file = OpenOptions::new().append(true).open(path).unwrap();
    fs::write(ready, std::process::id().to_string()).unwrap();
    std::thread::sleep(Duration::from_secs(45));
}

pub(super) fn run(args: &[OsString]) {
    if args == ["--version"] {
        println!("grok 1.0.89 (fixture)");
        return;
    }
    let home = PathBuf::from(std::env::var_os("GROK_HOME").unwrap());
    let directory = home.join("sessions/bucket/grok-native-1");
    if args.is_empty() {
        // The test terminal runs this fixture as its shell. Start the file
        // holder below that shell, with no dependency on a user's profile.
        let mut holder = Command::new(std::env::current_exe().unwrap())
            .arg("--hold-grok-history")
            .arg(directory.join("events.jsonl"))
            .arg(home.join("holder-ready"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        assert!(holder.wait().unwrap().success());
        return;
    }
    let session = "grok-native-1";
    let mut held = None;
    for line in io::stdin().lock().lines() {
        let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let method = frame["method"].as_str().unwrap();
        let params = &frame["params"];
        let mut log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(home.join("calls.jsonl"))
            .unwrap();
        writeln!(log, "{}", json!({"pid":std::process::id(),"method":method})).unwrap();
        if frame.get("id").is_none() {
            continue;
        }
        let result = match method {
            "initialize" => json!({
                "protocolVersion":1,"agentCapabilities":{"loadSession":true},"authMethods":[]
            }),
            // As on measured Windows versions, the adapter adds omitted disk rows.
            "session/list" => json!({"sessions":[]}),
            "session/new" => {
                held = Some(
                    OpenOptions::new()
                        .append(true)
                        .open(directory.join("events.jsonl"))
                        .unwrap(),
                );
                json!({"sessionId":session,"models":{"currentModelId":"grok-fixture",
                    "availableModels":[{"modelId":"grok-fixture","name":"Fixture"}]}})
            }
            "session/prompt" => {
                assert_eq!(
                    params["prompt"],
                    json!([{"type":"text","text":"/always-approve off"}])
                );
                json!({"stopReason":"end_turn","_meta":{"totalTokens":0}})
            }
            "session/close" => {
                drop(held.take());
                json!({"_meta":{"x.ai/closeOutcome":"closed"}})
            }
            "_x.ai/session/delete" => {
                assert_eq!(params["sessionId"], session);
                drop(held.take());
                fs::remove_dir_all(&directory).unwrap();
                json!({"success":true})
            }
            "_x.ai/commands/list" => json!({"availableCommands":[]}),
            _ => json!({}),
        };
        println!(
            "{}",
            json!({"jsonrpc":"2.0","id":frame["id"],"result":result})
        );
        io::stdout().flush().unwrap();
    }
}
