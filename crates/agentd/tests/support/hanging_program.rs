use std::path::{Path, PathBuf};
pub fn install(root: &Path, name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let path = root.join(format!("{name}.exe"));
        std::fs::copy(env!("CARGO_BIN_EXE_agentd-native-fixture"), &path).unwrap();
        path
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = root.join(name);
        std::fs::write(&path, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}
pub fn isolate(command: &mut tokio::process::Command, root: &Path) {
    #[cfg(windows)]
    {
        command
            .env("HOME", root)
            .env("USERPROFILE", root)
            .env("APPDATA", root.join("Roaming"))
            .env("LOCALAPPDATA", root.join("Local"))
            .env("CODEX_HOME", root.join("codex-home"))
            .env("SYNCHORD_FIXTURE_MODE", "hang")
            .env("SYNCHORD_FIXTURE_PIDS", root.join("pids.jsonl"));
        for agent in ["CODEX", "CLAUDE", "MUSE", "GROK", "ANTIGRAVITY_SERVER"] {
            command.env(format!("SYNCHORD_{agent}_PATH"), root.join("missing.exe"));
        }
    }
    #[cfg(not(windows))]
    let _ = (command, root);
}
