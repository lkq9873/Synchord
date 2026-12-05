//! Grok Build 1.0.62 owns one native directory under an encoded cwd bucket.
//!
//! 2.x has no such bucket, and a conversation it keeps stays in its folder:
//! 2.0.6 loaded one with another folder, and its next command still ran in the
//! first. 1.x refuses that load. Moving such a conversation would
//! show one folder while Grok Build changed another, so it is refused.
use crate::relocation::snapshot::{self as snap, Result};
use std::fs;
use std::path::Path;

const STAYS_IN_2X: &str = "Grok Build 2.x keeps working in the folder a conversation was made in, whichever folder it is opened with, so this conversation cannot be moved to another one.";

fn encoded(path: &str) -> String {
    path.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
pub(crate) fn relocate_native(id: &str, from: &str, to: &str, apply: bool) -> Result<()> {
    uuid::Uuid::parse_str(id).map_err(|_| "Grok Build native identity is not a UUID")?;
    let base = crate::native_history::grok::sessions_root()
        .ok_or("Grok Build needs an absolute Agent home")?;
    relocate_in(&base, id, from, to, apply)
}

fn relocate_in(base: &Path, id: &str, from: &str, to: &str, apply: bool) -> Result<()> {
    if let Some(folder) = crate::native_history::grok::folder_in_2x(base, id) {
        // Every reopening of a conversation moved before looks again whether
        // it is where it should be: one 2.x has there is.
        return if folder?.as_deref() == Some(to) {
            Ok(())
        } else {
            Err(STAYS_IN_2X.into())
        };
    }
    let old = base.join(encoded(from)).join(id);
    let new = base.join(encoded(to)).join(id);
    if old.exists() && new.exists() {
        return Err(
            "Grok Build already has this native ID at both roots; no history was overwritten"
                .into(),
        );
    }
    let folder = if old.exists() { &old } else { &new };
    for p in [
        base.to_owned(),
        old.parent().unwrap().into(),
        new.parent().unwrap().into(),
        old.clone(),
        new.clone(),
        folder.join("summary.json"),
    ] {
        if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err("Grok Build owned history path contains a symlink".into());
        }
    }
    let path = folder.join("summary.json");
    if fs::metadata(&path).map_err(snap::err)?.len() > 1024 * 1024 {
        return Err("Grok Build summary exceeds the relocation limit".into());
    }
    let mut summary: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).map_err(snap::err)?).map_err(snap::err)?;
    if summary.pointer("/info/id").and_then(|v| v.as_str()) != Some(id)
        || !summary
            .pointer("/info/cwd")
            .and_then(|v| v.as_str())
            .is_some_and(|p| p == from || p == to)
    {
        return Err(
            "Grok Build native summary ownership/root does not match this conversation".into(),
        );
    }
    if !apply || (folder == &new && summary["info"]["cwd"] == to) {
        return Ok(());
    }
    if folder == &old {
        fs::create_dir_all(new.parent().unwrap()).map_err(snap::err)?;
        fs::rename(&old, &new).map_err(snap::err)?;
    }
    summary["info"]["cwd"] = serde_json::json!(to);
    snap::save_json(&new, "summary.json", &summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A conversation on 2.x stays where 2.x has it, a carried one too, whose
    /// 1.x record would still move. With 1.x installed it moves as before.
    #[cfg(unix)]
    #[test]
    fn a_conversation_2x_keeps_is_not_moved_and_is_still_found_where_it_is() {
        let id = "01a205fe-5029-75e0-9ee1-eb023362854e";
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let base = home.join("sessions");
        let old = base.join(encoded("/a/old")).join(id);
        fs::create_dir_all(&old).unwrap();
        let summary = serde_json::json!({"info": {"id": id, "cwd": "/a/old"}}).to_string();
        fs::write(old.join("summary.json"), &summary).unwrap();
        let install = |program: &str| {
            fs::create_dir_all(home.join("bin")).unwrap();
            fs::create_dir_all(home.join("downloads")).unwrap();
            fs::write(home.join("downloads").join(program), "").unwrap();
            let _ = fs::remove_file(home.join("bin/grok"));
            std::os::unix::fs::symlink(format!("../downloads/{program}"), home.join("bin/grok"))
                .unwrap();
        };
        let store = home.join("agent-host/sessions").join(id);
        fs::create_dir_all(&store).unwrap();
        let meta = |value: serde_json::Value| {
            fs::write(store.join("meta.json"), value.to_string()).unwrap();
        };
        install("agent-host-2.0.6-linux-x86_64");
        meta(serde_json::json!({"sessionId": id, "workspacePaths": ["/a/old"]}));
        for apply in [false, true] {
            assert_eq!(
                relocate_in(&base, id, "/a/old", "/a/new", apply)
                    .unwrap_err()
                    .to_string(),
                STAYS_IN_2X
            );
            // It was moved to where it is, and is looked for again.
            assert!(relocate_in(&base, id, "/a/first", "/a/old", apply).is_ok());
        }
        // Where its folder is not known, nothing says it is where it should be.
        for unknown in [
            serde_json::json!({"sessionId": id, "workspacePaths": []}),
            serde_json::json!({"sessionId": "another", "workspacePaths": ["/a/new"]}),
            serde_json::json!("not a record"),
        ] {
            meta(unknown);
            assert!(relocate_in(&base, id, "/a/old", "/a/new", true).is_err());
        }
        assert_eq!(
            fs::read_to_string(old.join("summary.json")).unwrap(),
            summary
        );

        install("grok-1.0.97-linux-x86_64");
        relocate_in(&base, id, "/a/old", "/a/new", true).unwrap();
        assert!(!old.exists());
        assert!(base.join(encoded("/a/new")).join(id).is_dir());
    }

    /// The bucket name has to be a legal directory on Windows: colon, backslash
    /// and the space in `C:\Users\SAMPLE USER` are percent-encoded. Which spelling
    /// the Windows binary stores for cwd was not measured.
    #[test]
    fn grok_on_windows_encodes_a_drive_path_as_a_directory_name() {
        assert_eq!(
            encoded(r"C:\Users\SAMPLE USER\repo"),
            "C%3A%5CUsers%5CSAMPLE%20USER%5Crepo"
        );
    }
}
