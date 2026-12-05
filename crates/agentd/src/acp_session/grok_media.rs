//! What Grok Build's Imagine tools made, shown as the picture itself.
//!
//! Measured on 1.0.46 with loopback model and Imagine endpoints
//! (a local measurement):
//! `image_gen` opens as `tool_call` titled `image_gen` with `rawInput
//! {prompt, aspect_ratio}`, is retitled `imagine: <prompt>` with `rawInput
//! {variant: "ImageGen", prompt, aspect_ratio}`, and ends with `rawOutput
//! {type: "ImageGen", path, filename, session_folder}` -- the image saved
//! under Grok's session folder, `<session>/images/<n>.jpg` -- and the same as
//! JSON text telling the model not to show it again. `image_edit` reports
//! `ImageEdit`; the video tools (`image_to_video`, `reference_to_video`)
//! `ImageToVideo` and `ReferenceToVideo` with a video's path, or
//! `uploaded_url` when it was kept remotely (upstream `acp_conversion.rs`,
//! `MediaGenOutput`).

use std::{collections::HashMap, path::Path};

use serde_json::Value;
use synchord_protocol::{
    GeneratedMediaKind, SessionEventKind, ToolCallId, ToolDetail, ToolImage,
    ToolImageUnavailableReason,
};

use crate::tool_images::ToolImageStore;

/// Prompts of the media calls still running, for their final row; Grok
/// sends the prompt only before the result.
pub(super) type MediaPrompts = HashMap<ToolCallId, String>;

/// Calls remembered at most: more never run at once.
const PROMPTS_KEPT: usize = 64;
const PROMPT_LIMIT: usize = 2_000;
const PATH_LIMIT: usize = 4_096;

fn media_of(variant: Option<&str>) -> Option<GeneratedMediaKind> {
    match variant? {
        "ImageGen" | "ImageEdit" => Some(GeneratedMediaKind::Image),
        "ImageToVideo" | "ReferenceToVideo" => Some(GeneratedMediaKind::Video),
        _ => None,
    }
}

/// Makes a media call's row the media: while it runs, what was asked for;
/// once done, the picture as Synchord keeps it and where Grok saved it.
pub(super) fn attach(
    event: &mut SessionEventKind,
    update: &Value,
    prompts: &mut MediaPrompts,
    store: &ToolImageStore,
) {
    let SessionEventKind::ToolCall {
        tool_call_id,
        detail,
        ..
    } = event
    else {
        return;
    };
    let raw_input = update.get("rawInput");
    if let Some(media) = media_of(
        raw_input
            .and_then(|input| input.get("variant"))
            .and_then(Value::as_str),
    ) {
        let prompt = raw_input
            .and_then(|input| input.get("prompt"))
            .and_then(Value::as_str)
            .map(|prompt| crate::tool_text::truncate_line(prompt, PROMPT_LIMIT));
        if let Some(prompt) = &prompt {
            if prompts.len() >= PROMPTS_KEPT {
                prompts.clear();
            }
            prompts.insert(tool_call_id.clone(), prompt.clone());
        }
        *detail = Some(ToolDetail::GeneratedMedia {
            media,
            prompt,
            path: None,
            images: None,
        });
        return;
    }
    let Some(raw) = update.get("rawOutput") else {
        return;
    };
    let Some(media) = media_of(raw.get("type").and_then(Value::as_str)) else {
        return;
    };
    let path = raw
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty());
    let uploaded = raw
        .get("uploaded_url")
        .and_then(Value::as_str)
        .filter(|url| !url.is_empty());
    let images = (media == GeneratedMediaKind::Image).then(|| {
        let image = match (path, uploaded) {
            (Some(path), _) => store.save_file(Path::new(path)),
            (None, Some(_)) => Err(ToolImageUnavailableReason::RemoteUrl),
            (None, None) => Err(ToolImageUnavailableReason::InvalidData),
        };
        vec![image.unwrap_or_else(|reason| ToolImage::Unavailable { reason, count: 1 })]
    });
    *detail = Some(ToolDetail::GeneratedMedia {
        media,
        prompt: prompts.remove(tool_call_id),
        path: path
            .or(uploaded)
            .map(|path| crate::tool_text::truncate_line(path, PATH_LIMIT)),
        images,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use serde_json::json;
    use synchord_protocol::{SessionId, ToolCallStatus};

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";

    fn row(
        id: &ToolCallId,
        update: &Value,
        prompts: &mut MediaPrompts,
        store: &ToolImageStore,
    ) -> Option<ToolDetail> {
        let mut event = SessionEventKind::tool_call(
            id.clone(),
            "imagine".to_owned(),
            ToolCallStatus::InProgress,
        );
        attach(&mut event, update, prompts, store);
        match event {
            SessionEventKind::ToolCall { detail, .. } => detail,
            _ => None,
        }
    }

    /// The updates Grok 1.0.46 sent for an `image_gen` call.
    #[test]
    fn an_image_grok_made_is_its_row() {
        let root = tempfile::tempdir().unwrap();
        let store = ToolImageStore::new(root.path(), &SessionId::new());
        let saved = root.path().join("1.jpg");
        std::fs::write(
            &saved,
            base64::engine::general_purpose::STANDARD
                .decode(PNG)
                .unwrap(),
        )
        .unwrap();
        let id = ToolCallId::parse("call-1").unwrap();
        let mut prompts = MediaPrompts::new();
        // Opened under the tool's name: not yet known as media.
        assert_eq!(
            row(
                &id,
                &json!({"title": "image_gen", "rawInput": {"prompt": "a red square"}}),
                &mut prompts,
                &store
            ),
            None
        );
        let running = row(
            &id,
            &json!({"title": "imagine: a red square", "kind": "other",
                    "rawInput": {"variant": "ImageGen", "prompt": "a red square", "aspect_ratio": "1:1"}}),
            &mut prompts,
            &store,
        );
        assert_eq!(
            running,
            Some(ToolDetail::GeneratedMedia {
                media: GeneratedMediaKind::Image,
                prompt: Some("a red square".to_owned()),
                path: None,
                images: None
            })
        );
        let path = saved.to_str().unwrap();
        let done = row(
            &id,
            &json!({"status": "completed",
                    "content": [{"type": "content", "content": {"type": "text", "text": "{\"path\":\"...\"}"}}],
                    "rawOutput": {"type": "ImageGen", "path": path, "filename": "1.jpg", "session_folder": "images"}}),
            &mut prompts,
            &store,
        );
        let Some(ToolDetail::GeneratedMedia {
            media: GeneratedMediaKind::Image,
            prompt: Some(prompt),
            path: Some(shown),
            images: Some(images),
        }) = done
        else {
            panic!("{done:?}")
        };
        assert_eq!((prompt.as_str(), shown.as_str()), ("a red square", path));
        assert!(matches!(images[..], [ToolImage::Stored { .. }]));
        assert!(prompts.is_empty());
    }

    #[test]
    fn a_video_names_where_it_went_and_a_remote_image_says_so() {
        let root = tempfile::tempdir().unwrap();
        let store = ToolImageStore::new(root.path(), &SessionId::new());
        let id = ToolCallId::parse("call-2").unwrap();
        let mut prompts = MediaPrompts::new();
        let video = row(
            &id,
            &json!({"status": "completed", "rawOutput": {"type": "ImageToVideo", "path": "/s/videos/3.mp4"}}),
            &mut prompts,
            &store,
        );
        assert_eq!(
            video,
            Some(ToolDetail::GeneratedMedia {
                media: GeneratedMediaKind::Video,
                prompt: None,
                path: Some("/s/videos/3.mp4".to_owned()),
                images: None
            })
        );
        let remote = row(
            &id,
            &json!({"status": "completed", "rawOutput": {"type": "ImageEdit", "path": "", "uploaded_url": "https://x/y"}}),
            &mut prompts,
            &store,
        );
        let Some(ToolDetail::GeneratedMedia {
            images: Some(images),
            ..
        }) = remote
        else {
            panic!()
        };
        assert_eq!(
            images,
            [ToolImage::Unavailable {
                reason: ToolImageUnavailableReason::RemoteUrl,
                count: 1
            }]
        );
        // Anything else is left as it was.
        assert_eq!(
            row(
                &id,
                &json!({"status": "completed", "rawOutput": {"type": "Text"}}),
                &mut prompts,
                &store
            ),
            None
        );
    }
}
