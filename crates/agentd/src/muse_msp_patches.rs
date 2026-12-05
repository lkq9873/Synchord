//! Muse's server-authored structured patch, fetched through item/readOutput.
//! References are opaque ids; their filesystem path/URI is never followed.
use std::collections::VecDeque;

use serde_json::{Value, json};
use synchord_protocol::{FileChangeKind, RpcClient, ToolFileChange};

const MAX_PATCH: u64 = 4 * 1024 * 1024;
const PAGE: u64 = 256 * 1024;

#[derive(Default)]
pub(crate) struct Patches(VecDeque<(String, String)>);

impl Patches {
    pub(crate) async fn read(
        &mut self,
        client: &RpcClient,
        session: &str,
        item: &Value,
    ) -> Result<Option<Vec<ToolFileChange>>, String> {
        let Some(reference) = item.get("patchRef") else {
            return Ok(None);
        };
        if reference.get("availability").and_then(Value::as_str) != Some("available") {
            return Ok(None);
        }
        let item_id = item
            .get("itemId")
            .and_then(Value::as_str)
            .ok_or("Muse patch has no item id")?;
        let stored = reference
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 1024)
            .ok_or("Muse patch has no bounded reference")?;
        if self
            .0
            .iter()
            .any(|(id, patch)| id == item_id && patch == stored)
        {
            return Ok(None);
        }
        self.0.push_back((item_id.into(), stored.into()));
        if self.0.len() > 512 {
            self.0.pop_front();
        }
        if reference.get("kind").and_then(Value::as_str) != Some("tool_patch")
            || reference.get("mediaType").and_then(Value::as_str) != Some("application/json")
            || reference
                .get("byteLen")
                .and_then(Value::as_u64)
                .is_none_or(|n| n > MAX_PATCH)
        {
            return Err("Muse patch is unavailable in the bounded JSON display format".into());
        }
        let body = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let mut bytes = String::new();
            let mut offset = 0;
            loop {
                let page = client
                    .call(
                        "item/readOutput",
                        json!({
                            "sessionId":session,"itemId":item_id,"outputRef":stored,
                            "offsetBytes":offset,"lengthBytes":PAGE,
                        }),
                    )
                    .await
                    .map_err(|error| error.to_string())?;
                let text = page
                    .get("content")
                    .and_then(Value::as_str)
                    .ok_or("Muse patch page has no text")?;
                let count = page
                    .get("byteLen")
                    .and_then(Value::as_u64)
                    .ok_or("Muse patch page has no byte count")?;
                if page.get("encoding").and_then(Value::as_str) != Some("utf8")
                    || page.get("mediaType").and_then(Value::as_str) != Some("application/json")
                    || page.get("offsetBytes").and_then(Value::as_u64) != Some(offset)
                    || count != text.len() as u64
                    || count > PAGE
                    || offset.saturating_add(count) > MAX_PATCH
                {
                    return Err(
                        "Muse patch page has invalid identity, encoding or byte bounds".to_owned(),
                    );
                }
                bytes.push_str(text);
                offset += count;
                match page.get("eof").and_then(Value::as_bool) {
                    Some(true) => break,
                    Some(false) if count > 0 => {}
                    _ => return Err("Muse patch page did not finish or advance".into()),
                }
            }
            Ok(bytes)
        })
        .await
        .map_err(|_| "Muse did not send the patch in time".to_owned())??;
        let body = serde_json::from_str(&body).map_err(|_| "Muse patch is not valid JSON")?;
        project(&body).map(Some)
    }
}

fn project(body: &Value) -> Result<Vec<ToolFileChange>, String> {
    let files = body
        .get("files")
        .and_then(Value::as_array)
        .ok_or("Muse patch has no files")?;
    if files.len() > crate::tool_text::FILE_CHANGES_MAX {
        return Err("Muse patch file capacity reached".into());
    }
    let mut changes = Vec::new();
    let mut budget = crate::tool_text::FILE_DIFF_BUDGET;
    for file in files {
        let path = file
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| p.len() <= 4096)
            .ok_or("Muse patch has no bounded file path")?;
        let mut patch = crate::file_diffs::headers(path, &FileChangeKind::Modified, None);
        let hunks = file
            .get("hunks")
            .and_then(Value::as_array)
            .ok_or("Muse patch has no hunks")?;
        for hunk in hunks {
            let number = |key| {
                hunk.get(key)
                    .and_then(Value::as_u64)
                    .ok_or("Muse patch has an invalid hunk range")
            };
            patch.push_str(&format!(
                "@@ -{},{} +{},{} @@\n",
                number("oldStart")?,
                number("oldLines")?,
                number("newStart")?,
                number("newLines")?
            ));
            let lines = hunk
                .get("lines")
                .and_then(Value::as_array)
                .ok_or("Muse patch has no hunk lines")?;
            for line in lines {
                let line = line.as_str().ok_or("Muse patch has a non-text hunk line")?;
                if !line.starts_with(['+', '-', ' ', '\\']) || line.contains('\n') {
                    return Err("Muse patch has an invalid hunk line".into());
                }
                patch.push_str(line);
                patch.push('\n');
            }
        }
        let diff = crate::tool_text::head(&patch, crate::tool_text::FILE_DIFF_LIMIT.min(budget));
        budget = budget.saturating_sub(diff.text.len());
        changes.push(ToolFileChange {
            path: path.into(),
            change: FileChangeKind::Modified,
            move_path: None,
            diff: Some(diff),
        });
    }
    Ok(changes)
}
