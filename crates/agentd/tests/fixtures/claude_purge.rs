use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub(super) fn run(args: &[OsString]) {
    if args == ["--version"] {
        println!("2.1.329 (Claude Code)");
        return;
    }
    let config = PathBuf::from(std::env::var_os("CLAUDE_CONFIG_DIR").unwrap());
    if args.first().is_some_and(|arg| arg == "-p") {
        conversation(&config, args);
        return;
    }
    let [purge, option, separator, workspace] = args else {
        panic!("unexpected Claude Code arguments: {args:?}");
    };
    assert_eq!(purge, "purge");
    assert_eq!(separator, "--");
    let workspace = workspace.to_str().unwrap();
    let directories = plan(&config);
    let count = directories.len();
    println!("\nPurge plan for {workspace}:\n");
    for directory in &directories {
        assert!(directory.is_dir());
        println!("  dir:    {}", directory.display());
        println!("           project transcripts (.jsonl) and memory/\n");
    }
    println!("Purging deletes data only on this computer, not anything stored by Anthropic.");
    if option == "--dry-run" {
        println!("Dry run: {count} item(s) would be deleted.");
    } else {
        assert_eq!(option, "--yes");
        hold(&config, "purge");
        for directory in directories {
            fs::remove_dir_all(directory).unwrap();
        }
        println!("Purged {count} item for {workspace}.");
    }
}

fn plan(config: &Path) -> Vec<PathBuf> {
    // The test supplies the exact plan; nothing is discovered outside its config.
    let directories: Vec<PathBuf> =
        serde_json::from_slice(&fs::read(config.join("test-purge-plan.json")).unwrap()).unwrap();
    let projects = config.join("projects");
    assert!(
        directories
            .iter()
            .all(|directory| directory.parent() == Some(projects.as_path()))
    );
    directories
}

fn conversation(config: &Path, args: &[OsString]) {
    if let Some(resume) = args.windows(2).find(|pair| pair[0] == "--resume") {
        fs::write(config.join("resume-started"), "").unwrap();
        let id: uuid::Uuid = resume[1].to_str().unwrap().parse().unwrap();
        let project = &plan(config)[0];
        let record = fs::read_to_string(project.join(format!("{id}.jsonl")))
            .expect("fixture cannot resume without its transcript");
        assert!(record.contains(&id.to_string()));
        hold(config, "resume");
    }

    for line in io::stdin().lock().lines() {
        let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let reply = match frame["type"].as_str() {
            Some("control_request") => {
                let response = if frame["request"]["subtype"] == "initialize" {
                    json!({"models":[{"value":"default","displayName":"Fixture"}]})
                } else {
                    json!({})
                };
                json!({"type":"control_response","response":{"subtype":"success",
                    "request_id":frame["request_id"],"response":response}})
            }
            Some("user") => json!({"type":"result","subtype":"success",
                "result":"done","is_error":false,"stop_reason":"end_turn"}),
            _ => continue,
        };
        println!("{reply}");
        io::stdout().flush().unwrap();
    }
}

fn hold(config: &Path, stage: &str) {
    if !config.join(format!("hold-{stage}")).is_file() {
        return;
    }
    fs::write(config.join(format!("{stage}-held")), "").unwrap();
    let release = config.join(format!("release-{stage}"));
    let deadline = Instant::now() + Duration::from_secs(8);
    while !release.is_file() {
        assert!(Instant::now() < deadline, "{stage} was never released");
        thread::sleep(Duration::from_millis(10));
    }
}
