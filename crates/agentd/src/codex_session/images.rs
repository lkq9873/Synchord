//! Vendor content parsing stays inside the Codex adapter.
use crate::tool_images::ToolImageStore;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use synchord_protocol::{SessionEventKind, ToolDetail, ToolImage, ToolImageUnavailableReason};

const MAX_IMAGES_PER_TOOL: usize = 4;

pub(super) fn attach_images(
    event: &mut SessionEventKind,
    item: &Value,
    store: Option<&ToolImageStore>,
) {
    let SessionEventKind::ToolCall {
        detail: Some(detail),
        ..
    } = event
    else {
        return;
    };
    let (target, content, block_type) = match detail {
        // Codex 0.160.0's `imageGeneration` item (app-server schema): the
        // image saved at `savedPath`, and as base64 in `result`.
        ToolDetail::GeneratedMedia { images, .. } if item["type"] == "imageGeneration" => {
            let saved = match store {
                None => Err(ToolImageUnavailableReason::LimitReached),
                Some(store) => match item["savedPath"].as_str().filter(|path| !path.is_empty()) {
                    Some(path) => store.save_file(std::path::Path::new(path)),
                    None => STANDARD
                        .decode(item["result"].as_str().unwrap_or(""))
                        .map_err(|_| ToolImageUnavailableReason::InvalidData)
                        .and_then(|bytes| store.save_bytes(&bytes)),
                },
            };
            let failed = item["status"] == "failed" || !item["failure"].is_null();
            if !failed {
                *images =
                    Some(vec![saved.unwrap_or_else(|reason| {
                        ToolImage::Unavailable { reason, count: 1 }
                    })]);
            }
            return;
        }
        ToolDetail::Mcp { images, .. } => (images, item.pointer("/result/content"), "image"),
        ToolDetail::Text { images, .. } if item["type"] == "dynamicToolCall" => {
            (images, item.get("contentItems"), "inputImage")
        }
        _ => return,
    };
    let Some(content) = content.and_then(Value::as_array) else {
        return;
    };
    let blocks: Vec<_> = content
        .iter()
        .filter(|block| block["type"] == block_type)
        .collect();
    let mut images = Vec::new();
    for block in blocks.iter().take(MAX_IMAGES_PER_TOOL) {
        let saved = if let Some(store) = store {
            if block_type == "image" {
                match (block["mimeType"].as_str(), block["data"].as_str()) {
                    (Some(mime), Some(data)) => store.save(mime, data),
                    _ => Err(ToolImageUnavailableReason::InvalidData),
                }
            } else {
                save_data_url(store, block["imageUrl"].as_str().unwrap_or(""))
            }
        } else {
            // The temporary surface has zero capacity for retained image files.
            Err(ToolImageUnavailableReason::LimitReached)
        };
        images.push(saved.unwrap_or_else(|reason| ToolImage::Unavailable { reason, count: 1 }));
    }
    if blocks.len() > MAX_IMAGES_PER_TOOL {
        images.push(ToolImage::Unavailable {
            reason: ToolImageUnavailableReason::LimitReached,
            count: (blocks.len() - MAX_IMAGES_PER_TOOL)
                .try_into()
                .unwrap_or(u32::MAX),
        });
    }
    if !images.is_empty() {
        *target = Some(images);
    }
}

fn save_data_url(
    store: &ToolImageStore,
    url: &str,
) -> Result<ToolImage, ToolImageUnavailableReason> {
    let Some(data) = url.strip_prefix("data:") else {
        return Err(ToolImageUnavailableReason::RemoteUrl);
    };
    let (mime, bytes) = data
        .split_once(";base64,")
        .ok_or(ToolImageUnavailableReason::InvalidData)?;
    store.save(mime, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use synchord_protocol::SessionId;

    /// The `imageGeneration` item of the 0.160.0 schema: saved, or in
    /// `result` only.
    #[test]
    fn a_generated_image_is_its_row() {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";
        let root = tempfile::tempdir().unwrap();
        let store = ToolImageStore::new(root.path(), &SessionId::new());
        let saved = root.path().join("ig_1.png");
        std::fs::write(&saved, STANDARD.decode(PNG).unwrap()).unwrap();
        for item in [
            json!({"type": "imageGeneration", "id": "ig_1", "status": "completed",
                   "revisedPrompt": "A small green square.", "result": PNG,
                   "savedPath": saved.to_str().unwrap()}),
            json!({"type": "imageGeneration", "id": "ig_2", "status": "completed", "result": PNG}),
        ] {
            let mut event = super::super::codex_tool_event(&item, true).unwrap();
            attach_images(&mut event, &item, Some(&store));
            let value = serde_json::to_value(&event).unwrap();
            assert_eq!(value["detail"]["type"], "generated_media");
            assert_eq!(value["detail"]["media"], "image");
            assert_eq!(value["detail"]["images"][0]["type"], "stored", "{value}");
        }
        let failed = json!({"type": "imageGeneration", "id": "ig_3", "status": "failed", "result": "",
                            "failure": {"message": "blocked"}});
        let mut event = super::super::codex_tool_event(&failed, true).unwrap();
        attach_images(&mut event, &failed, Some(&store));
        let value = serde_json::to_value(&event).unwrap();
        assert!(value["detail"].get("images").is_none(), "{value}");
        assert_eq!(value["status"], "failed");
    }

    #[test]
    fn temporary_conversations_explain_why_images_are_not_retained() {
        let item = json!({"type":"dynamicToolCall","id":"a","tool":"screenshot",
            "contentItems":[{"type":"inputImage","imageUrl":"data:image/png;base64,AAAA"}]});
        let mut event = super::super::codex_tool_event(&item, true).unwrap();
        attach_images(&mut event, &item, None);
        let value = serde_json::to_value(event).unwrap();
        assert_eq!(value["detail"]["images"][0]["reason"], "limit_reached");
    }

    #[test]
    fn bounds_image_count_and_does_not_fetch_remote_urls() {
        let root = tempfile::tempdir().unwrap();
        let store = ToolImageStore::new(root.path(), &SessionId::new());
        let item = json!({"type":"dynamicToolCall","id":"a","tool":"screenshot","contentItems":
            (0..7).map(|_| json!({"type":"inputImage","imageUrl":"https://example.com/private.png"})).collect::<Vec<_>>()});
        let mut event = super::super::codex_tool_event(&item, true).unwrap();
        attach_images(&mut event, &item, Some(&store));
        let SessionEventKind::ToolCall {
            detail:
                Some(ToolDetail::Text {
                    images: Some(images),
                    ..
                }),
            ..
        } = event
        else {
            panic!()
        };
        assert_eq!(images.len(), 5);
        assert_eq!(
            images[0],
            ToolImage::Unavailable {
                reason: ToolImageUnavailableReason::RemoteUrl,
                count: 1
            }
        );
        assert_eq!(
            images[4],
            ToolImage::Unavailable {
                reason: ToolImageUnavailableReason::LimitReached,
                count: 3
            }
        );
    }
}
