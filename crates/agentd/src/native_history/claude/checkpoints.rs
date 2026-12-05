use std::io::{BufReader, Read};
use std::path::Path;
use std::time::{Duration, Instant};

use synchord_protocol::{AgentPath, TurnId};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessageHeader {
    #[serde(rename = "type")]
    kind: Option<String>,
    uuid: Option<String>,
    cwd: Option<String>,
    #[serde(default)]
    is_sidechain: bool,
}

/// A user's message is recorded with its own cwd and its Synchord turn id.
/// Read just the header so older turns can be found in long transcripts.
pub(crate) fn workspace(transcript: &Path, turn: &TurnId) -> Option<AgentPath> {
    let file = std::fs::File::open(transcript).ok()?;
    let reader = BufReader::new(file.take(super::MAX_COPY_BYTES));
    let deadline = Instant::now() + Duration::from_secs(25);
    for header in serde_json::Deserializer::from_reader(reader).into_iter::<MessageHeader>() {
        let header = header.ok()?;
        if header.kind.as_deref() == Some("user")
            && header.uuid.as_deref() == Some(turn.as_str())
            && !header.is_sidechain
        {
            return AgentPath::new(header.cwd?).ok();
        }
        if Instant::now() >= deadline {
            return None;
        }
    }
    None
}
