use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use synchord_protocol::{AttachmentSummary, ToolImage, TurnAttachment, TurnOrigin};

/// Legacy CLI attachments remain part of durable session pruning. New image
/// inputs use the tool-image store and do not write this directory.
pub(crate) const DIRECTORY: &str = "attachments";

// Reserve room for the event envelope, attachment summaries and skill metadata.
const MAX_PROMPT_BYTES: usize = crate::event_journal::MAX_EVENT_BYTES - 64 * 1024;
const MAX_ATTACHMENTS: usize = 8;
const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct PreparedTurn {
    pub prompt: String,
    pub attachments: Vec<TurnAttachment>,
    pub skill: Option<crate::skills::ResolvedSkill>,
    pub(crate) allow_commands: bool,
    /// Why a turn the user did not send began: Synchord's own turns.
    pub origin: Option<TurnOrigin>,
    pub(crate) model_for_turn: Option<String>,
    pub(crate) mentions: Vec<synchord_protocol::ContextMention>,
    /// What a lead is told with this turn, out of the transcript, where its
    /// transport carries such context: Codex's developer context.
    pub team_context: Option<String>,
    /// Each attachment's stored copy, where `keep_images` kept one.
    kept: Vec<Option<ToolImage>>,
    /// A PDF or Office file sent as the text Synchord read from it: the
    /// file's own type and size, for its summary (`deliver_files`).
    read_as_text: Vec<Option<(String, u64)>>,
}

pub struct NativeTurn {
    pub display_prompt: String,
    pub skill: Option<crate::skills::ResolvedSkill>,
    pub prompt: String,
    pub attachments: Vec<AttachmentSummary>,
    pub(crate) allow_commands: bool,
    pub origin: Option<TurnOrigin>,
    pub(crate) model_for_turn: Option<String>,
    /// Direct images for transports that accept them as native input parts.
    pub images: Vec<NativeImage>,
    /// PDF and Office files a transport takes as the file; the session
    /// has turned any other into its text, or refused it, before this.
    pub files: Vec<NativeFile>,
    pub team_context: Option<String>,
}

pub struct NativeImage {
    pub media_type: String,
    pub data_base64: String,
}

pub struct NativeFile {
    pub name: String,
    pub media_type: String,
    pub data_base64: String,
}

impl PreparedTurn {
    pub fn has_images(&self) -> bool {
        self.attachments
            .iter()
            .any(|attachment| matches!(attachment, TurnAttachment::Image { .. }))
    }

    pub fn has_files(&self) -> bool {
        self.attachments
            .iter()
            .any(|attachment| matches!(attachment, TurnAttachment::File { .. }))
    }

    /// Ready this turn's PDF and Office files for an Agent taking `native`
    /// as the file: those stay files; an Office file it does not take
    /// becomes the text Synchord reads from it, its summary still the
    /// file's; a PDF it does not take refuses the turn, naming the file.
    /// Reads each file's text, within the reader's bounds: run it off the
    /// async runtime.
    pub(crate) fn deliver_files(
        &mut self,
        native: &[String],
        agent_name: &str,
    ) -> Result<(), String> {
        self.read_as_text.resize(self.attachments.len(), None);
        for (index, attachment) in self.attachments.iter_mut().enumerate() {
            let TurnAttachment::File {
                name,
                media_type,
                data_base64,
            } = attachment
            else {
                continue;
            };
            if native.iter().any(|kind| kind == media_type) {
                continue;
            }
            if !crate::file_input::is_office(media_type) {
                return Err(crate::file_input::pdf_refusal(agent_name, name));
            }
            let bytes = STANDARD
                .decode(&*data_base64)
                .map_err(|_| format!("{name} is not valid base64 file data"))?;
            let text = crate::workspace::office_text(name, media_type, &bytes)
                .map_err(|error| format!("Synchord could not read the text of {name}: {error}"))?;
            let name = name.clone();
            self.read_as_text[index] = Some((media_type.clone(), bytes.len() as u64));
            *attachment = TurnAttachment::Text {
                name,
                media_type: "text/plain".to_owned(),
                text,
            };
        }
        Ok(())
    }

    pub fn workspace_references(&self) -> Vec<synchord_protocol::RelPath> {
        self.attachments
            .iter()
            .filter_map(|attachment| match attachment {
                TurnAttachment::WorkspaceFile { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    #[cfg(test)]
    pub fn new(prompt: String, attachments: Vec<TurnAttachment>) -> Result<Self, String> {
        Self::with_skill(prompt, attachments, None)
    }

    pub fn with_skill(
        prompt: String,
        attachments: Vec<TurnAttachment>,
        skill: Option<crate::skills::ResolvedSkill>,
    ) -> Result<Self, String> {
        if serde_json::to_vec(&prompt)
            .map_err(|e| e.to_string())?
            .len()
            > MAX_PROMPT_BYTES
        {
            return Err("This message is too large to save (limit: 960 KiB after text escaping). Shorten it or attach it as a text file.".to_owned());
        }
        if prompt.trim().is_empty() && attachments.is_empty() && skill.is_none() {
            return Err("a turn requires a prompt or attachment".to_owned());
        }
        if skill.is_none() && prompt.trim_start().starts_with('/') && !attachments.is_empty() {
            return Err("slash commands cannot be combined with attachments".to_owned());
        }
        if attachments.len() > MAX_ATTACHMENTS {
            return Err(format!(
                "a turn supports at most {MAX_ATTACHMENTS} attachments"
            ));
        }
        let mut total = 0usize;
        for attachment in &attachments {
            let (name, size) = match attachment {
                TurnAttachment::Text {
                    name,
                    media_type,
                    text,
                } => {
                    validate_media_type(media_type)?;
                    let size = text.len();
                    if size > MAX_TEXT_BYTES {
                        return Err(format!("{name} exceeds the 512 KiB text attachment limit"));
                    }
                    if text.contains('\0') {
                        return Err(format!("{name} contains binary NUL data"));
                    }
                    (name, size)
                }
                TurnAttachment::Image {
                    name,
                    media_type,
                    data_base64,
                } => {
                    validate_media_type(media_type)?;
                    if !matches!(
                        media_type.as_str(),
                        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                    ) {
                        return Err(format!(
                            "{name} has an unsupported image type: {media_type}"
                        ));
                    }
                    if data_base64.len() > (MAX_IMAGE_BYTES * 4).div_ceil(3) + 4 {
                        return Err(format!("{name} exceeds the 4 MiB image attachment limit"));
                    }
                    let decoded = STANDARD
                        .decode(data_base64)
                        .map_err(|_| format!("{name} is not valid base64 image data"))?;
                    if decoded.len() > MAX_IMAGE_BYTES {
                        return Err(format!("{name} exceeds the 4 MiB image attachment limit"));
                    }
                    (name, decoded.len())
                }
                TurnAttachment::WorkspaceFile {
                    path, media_type, ..
                } => {
                    validate_media_type(media_type)?;
                    let name = path.as_str().rsplit('/').next().unwrap_or(path.as_str());
                    validate_name(name)?;
                    continue;
                }
                TurnAttachment::File {
                    name,
                    media_type,
                    data_base64,
                } => {
                    use crate::file_input::{MAX_FILE_BYTES, extension_for, header_matches};
                    validate_media_type(media_type)?;
                    let extension = name
                        .rsplit_once('.')
                        .map(|(_, extension)| extension.to_ascii_lowercase());
                    if extension.is_none() || extension.as_deref() != extension_for(media_type) {
                        return Err(format!(
                            "{name} is not a PDF, Word, Excel or PowerPoint file Synchord sends"
                        ));
                    }
                    if data_base64.len() > (MAX_FILE_BYTES * 4).div_ceil(3) + 4 {
                        return Err(format!("{name} exceeds the 8 MiB file attachment limit"));
                    }
                    let decoded = STANDARD
                        .decode(data_base64)
                        .map_err(|_| format!("{name} is not valid base64 file data"))?;
                    if decoded.len() > MAX_FILE_BYTES {
                        return Err(format!("{name} exceeds the 8 MiB file attachment limit"));
                    }
                    if !header_matches(&decoded, media_type) {
                        return Err(format!("{name} is not the file its name says"));
                    }
                    (name, decoded.len())
                }
            };
            validate_name(name)?;
            total = total.saturating_add(size);
        }
        if total > MAX_TOTAL_BYTES {
            return Err("attachments exceed the 8 MiB total limit".to_owned());
        }
        Ok(Self {
            prompt,
            skill,
            attachments,
            allow_commands: false,
            origin: None,
            team_context: None,
            model_for_turn: None,
            mentions: Vec::new(),
            kept: Vec::new(),
            read_as_text: Vec::new(),
        })
    }

    /// Keep this turn's pictures with the conversation, so that the message
    /// that sent them can show them: its record names each by an id, and the
    /// bytes stay out of the journal. One the store does not take -- its
    /// limit is reached, or the bytes are not the image they claim to be --
    /// is sent all the same, and shown by its name alone.
    pub(crate) fn keep_images(&mut self, store: &crate::tool_images::ToolImageStore) {
        self.kept = self
            .attachments
            .iter()
            .map(|attachment| match attachment {
                TurnAttachment::Image {
                    media_type,
                    data_base64,
                    ..
                } => store.save(media_type, data_base64).ok(),
                _ => None,
            })
            .collect();
    }

    /// What `keep_images` stored, to take back if the turn does not start.
    pub(crate) fn kept_images(&self) -> Vec<String> {
        self.kept
            .iter()
            .filter_map(|image| match image {
                Some(ToolImage::Stored { image_id, .. }) => Some(image_id.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn with_team_context(mut self, context: Option<String>) -> Self {
        self.team_context = context;
        self
    }

    /// A turn Synchord begins for its own reason, which the transcript names.
    pub(crate) fn with_source(mut self, source: crate::turn_source::TurnSource) -> Self {
        self.allow_commands = source.allows_commands();
        self.origin = source.origin().cloned();
        self
    }

    pub fn summaries(&self) -> Vec<AttachmentSummary> {
        self.attachments
            .iter()
            .enumerate()
            .map(|(index, attachment)| match attachment {
                TurnAttachment::Text {
                    name,
                    media_type,
                    text,
                } => match self.read_as_text.get(index).cloned().flatten() {
                    Some((file_type, file_size)) => AttachmentSummary {
                        name: name.clone(),
                        media_type: file_type,
                        size_bytes: file_size,
                        image: None,
                        read_as_text: true,
                    },
                    None => AttachmentSummary {
                        name: name.clone(),
                        media_type: media_type.clone(),
                        size_bytes: text.len() as u64,
                        image: None,
                        read_as_text: false,
                    },
                },
                TurnAttachment::Image {
                    name,
                    media_type,
                    data_base64,
                } => AttachmentSummary {
                    name: name.clone(),
                    media_type: media_type.clone(),
                    size_bytes: STANDARD.decode(data_base64).map_or(0, |data| data.len()) as u64,
                    image: self.kept.get(index).cloned().flatten(),
                    read_as_text: false,
                },
                TurnAttachment::File {
                    name,
                    media_type,
                    data_base64,
                } => AttachmentSummary {
                    name: name.clone(),
                    media_type: media_type.clone(),
                    size_bytes: STANDARD.decode(data_base64).map_or(0, |data| data.len()) as u64,
                    image: None,
                    read_as_text: false,
                },
                TurnAttachment::WorkspaceFile {
                    path,
                    media_type,
                    size_bytes,
                } => AttachmentSummary {
                    name: path.as_str().to_owned(),
                    media_type: media_type.clone(),
                    size_bytes: *size_bytes,
                    image: None,
                    read_as_text: false,
                },
            })
            .collect()
    }

    /// The prompt with text attachments and workspace references appended.
    /// Images are not part of it: a transport that takes them sends them as
    /// their own input items.
    fn native_text(&self) -> String {
        let mut prompt = self
            .skill
            .as_ref()
            .map_or_else(|| self.prompt.clone(), |s| s.prompt(&self.prompt));
        for attachment in &self.attachments {
            if let TurnAttachment::Text {
                name,
                media_type,
                text,
            } = attachment
            {
                prompt.push_str(&format!("\n\n--- Attached file: {name} ({media_type}) ---\n{text}\n--- End attached file: {name} ---"));
            } else if let TurnAttachment::WorkspaceFile {
                path, media_type, ..
            } = attachment
            {
                prompt.push_str(&format!("\n\nWorkspace attachment reference: {} ({media_type}). This path is relative to the session workspace and was containment-checked by Synchord. Read it with the Agent's workspace tools if needed.", path.as_str()));
            }
        }
        prompt
    }

    /// The turn for a native transport: its text, with the text attachments
    /// and workspace references in it, and its images apart.
    pub fn into_native(self) -> NativeTurn {
        let images = self
            .attachments
            .iter()
            .filter_map(|attachment| match attachment {
                TurnAttachment::Image {
                    media_type,
                    data_base64,
                    ..
                } => Some(NativeImage {
                    media_type: media_type.clone(),
                    data_base64: data_base64.clone(),
                }),
                _ => None,
            })
            .collect();
        let files = self
            .attachments
            .iter()
            .filter_map(|attachment| match attachment {
                TurnAttachment::File {
                    name,
                    media_type,
                    data_base64,
                } => Some(NativeFile {
                    name: name.clone(),
                    media_type: media_type.clone(),
                    data_base64: data_base64.clone(),
                }),
                _ => None,
            })
            .collect();
        NativeTurn {
            display_prompt: self.prompt.clone(),
            attachments: self.summaries(),
            prompt: self.native_text(),
            images,
            files,
            skill: self.skill,
            allow_commands: self.allow_commands,
            origin: self.origin,
            model_for_turn: self.model_for_turn,
            team_context: self.team_context,
        }
    }

    /// The prompt's ACP content blocks; images as `image` blocks, or with
    /// `images_as_resources` as embedded resources named by their file name.
    pub fn acp_json_blocks(&self, images_as_resources: bool) -> Vec<Value> {
        let mut blocks = vec![
            json!({"type": "text", "text": self.skill.as_ref().map_or_else(|| self.prompt.clone(), |s| s.prompt(&self.prompt))}),
        ];
        for attachment in &self.attachments {
            match attachment {
                TurnAttachment::Text { name, media_type, text } => blocks.push(json!({
                    "type": "text", "text": format!("Attached file: {name} ({media_type})\n\n{text}")
                })),
                TurnAttachment::Image { name, media_type, data_base64 } if images_as_resources => blocks.push(json!({
                    "type": "resource", "resource": {
                        "uri": format!("attachment:///{}", uri_segment(name)), "mimeType": media_type, "blob": data_base64
                    }
                })),
                TurnAttachment::Image { media_type, data_base64, .. } => blocks.push(json!({
                    "type": "image", "data": data_base64, "mimeType": media_type
                })),
                TurnAttachment::WorkspaceFile { path, media_type, .. } => blocks.push(json!({
                    "type": "text", "text": format!("Workspace attachment reference: {} ({media_type}). This relative path was containment-checked by Synchord.", path.as_str())
                })),
                // No ACP Agent takes one (`file_input::native_types`): the
                // session turned it into its text or refused it before this.
                TurnAttachment::File { name, media_type, data_base64 } => blocks.push(json!({
                    "type": "resource", "resource": {
                        "uri": format!("attachment:///{}", uri_segment(name)), "mimeType": media_type, "blob": data_base64
                    }
                })),
            }
        }
        blocks
    }
}

/// `name` as one URI path segment: unreserved characters as they are, every
/// other byte percent-encoded.
fn uri_segment(name: &str) -> String {
    name.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn validate_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.contains(['/', '\\', '\0']) {
        return Err(
            "attachment names must be non-empty base names of at most 128 bytes".to_owned(),
        );
    }
    let lower = trimmed.to_ascii_lowercase();
    let credential_shaped = lower == ".env"
        || lower.starts_with(".env.")
        || matches!(
            lower.as_str(),
            "id_rsa" | "id_ed25519" | "credentials" | "credentials.json"
        )
        || [".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| lower.ends_with(suffix));
    if credential_shaped {
        return Err(format!(
            "Synchord refuses to attach credential-shaped file {trimmed}"
        ));
    }
    Ok(())
}

fn validate_media_type(media_type: &str) -> Result<(), String> {
    if media_type.is_empty()
        || media_type.len() > 128
        || !media_type.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err("attachment media types must be 1-128 visible ASCII bytes".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_attachments_are_bounded_and_render_for_native_agents() {
        let turn = PreparedTurn::new(
            "Review this".to_owned(),
            vec![TurnAttachment::Text {
                name: "notes.txt".to_owned(),
                media_type: "text/plain".to_owned(),
                text: "hello".to_owned(),
            }],
        )
        .unwrap();
        assert!(
            turn.clone()
                .into_native()
                .prompt
                .contains("Attached file: notes.txt")
        );
        assert_eq!(turn.summaries()[0].size_bytes, 5);
    }

    #[test]
    fn a_turn_s_pictures_are_kept_and_named_by_its_record() {
        // One-pixel PNG.
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";
        let root = tempfile::tempdir().unwrap();
        let store = crate::tool_images::ToolImageStore::new(
            root.path(),
            &synchord_protocol::SessionId::new(),
        );
        let mut turn = PreparedTurn::new(
            "compare these".to_owned(),
            vec![
                TurnAttachment::Text {
                    name: "notes.md".to_owned(),
                    media_type: "text/markdown".to_owned(),
                    text: "context".to_owned(),
                },
                TurnAttachment::Image {
                    name: "dot.png".to_owned(),
                    media_type: "image/png".to_owned(),
                    data_base64: PNG.to_owned(),
                },
                // Named a PNG, but not one: sent all the same, and not kept.
                TurnAttachment::Image {
                    name: "not.png".to_owned(),
                    media_type: "image/png".to_owned(),
                    data_base64: STANDARD.encode(b"plain words"),
                },
            ],
        )
        .unwrap();
        // Before anything is kept, the record names no picture.
        assert!(turn.summaries().iter().all(|item| item.image.is_none()));
        turn.keep_images(&store);
        let summaries = turn.summaries();
        assert_eq!(summaries[0].image, None);
        assert_eq!(summaries[2].image, None);
        let Some(ToolImage::Stored {
            image_id,
            mime_type,
            byte_len,
        }) = &summaries[1].image
        else {
            panic!("the picture is kept: {summaries:?}")
        };
        assert_eq!(mime_type, "image/png");
        assert_eq!(*byte_len, summaries[1].size_bytes);
        assert_eq!(store.read(image_id).unwrap().data_base64, PNG);
        assert_eq!(turn.kept_images(), std::slice::from_ref(image_id));
        // The Agent is still given all three as they were sent.
        assert_eq!(turn.clone().into_native().images.len(), 2);
        assert_eq!(turn.into_native().attachments[1].image, summaries[1].image);
    }

    #[test]
    fn credential_names_are_rejected() {
        assert!(
            PreparedTurn::new(
                "x".to_owned(),
                vec![TurnAttachment::Text {
                    name: ".env".to_owned(),
                    media_type: "text/plain".to_owned(),
                    text: "SECRET=x".to_owned(),
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn a_native_turn_keeps_the_images_apart_from_the_text() {
        let turn = PreparedTurn::new(
            "compare these".to_owned(),
            vec![
                TurnAttachment::Image {
                    name: "a.png".to_owned(),
                    media_type: "image/png".to_owned(),
                    data_base64: STANDARD.encode(b"png"),
                },
                TurnAttachment::Text {
                    name: "notes.md".to_owned(),
                    media_type: "text/markdown".to_owned(),
                    text: "context".to_owned(),
                },
            ],
        )
        .unwrap();
        let native = turn.into_native();
        assert_eq!(native.images.len(), 1);
        assert_eq!(native.images[0].media_type, "image/png");
        assert!(native.prompt.starts_with("compare these"));
        assert!(native.prompt.contains("Attached file: notes.md"));
        assert_eq!(native.display_prompt, "compare these");
        assert_eq!(native.attachments.len(), 2);
    }

    #[test]
    fn acp_images_go_as_image_blocks_or_as_named_resources() {
        let turn = PreparedTurn::new(
            "what is this?".to_owned(),
            vec![TurnAttachment::Image {
                name: "my shot.png".to_owned(),
                media_type: "image/png".to_owned(),
                data_base64: STANDARD.encode(b"png"),
            }],
        )
        .unwrap();
        assert_eq!(
            turn.acp_json_blocks(false)[1],
            json!({"type": "image", "data": "cG5n", "mimeType": "image/png"})
        );
        // The shape Grok Build 1.0.44 saved and read.
        assert_eq!(
            turn.acp_json_blocks(true)[1],
            json!({"type": "resource", "resource": {
                "uri": "attachment:///my%20shot.png", "mimeType": "image/png", "blob": "cG5n"
            }})
        );
    }
    /// A workbook of one sheet: "name" and 12 in its first row.
    fn workbook() -> Vec<u8> {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for (part, content) in [
            (
                "_rels/.rels",
                r#"<Relationships><Relationship Id="r1" Type="x/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="r1" Type="x/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="r"><sheets><sheet name="Data" sheetId="1" r:id="r1"/></sheets></workbook>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>name</t></is></c><c r="B1"><v>12</v></c></row></sheetData></worksheet>"#,
            ),
        ] {
            writer.start_file(part, options).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn a_file_goes_as_itself_as_its_text_or_not_at_all() {
        use crate::file_input::{PDF, XLSX};
        let file = |name: &str, media_type: &str, bytes: &[u8]| TurnAttachment::File {
            name: name.to_owned(),
            media_type: media_type.to_owned(),
            data_base64: STANDARD.encode(bytes),
        };
        let pdf = b"%PDF-1.4\n%%EOF\n";
        // Its name, type and first bytes must agree.
        assert!(PreparedTurn::new("read".into(), vec![file("paper.docx", PDF, pdf)]).is_err());
        let refused =
            PreparedTurn::new("read".into(), vec![file("paper.pdf", PDF, b"plain")]).unwrap_err();
        assert_eq!(refused, "paper.pdf is not the file its name says");

        // A PDF stays the file for an Agent that reads one, and is refused,
        // naming it, for one that does not.
        let turn = PreparedTurn::new("read".into(), vec![file("paper.pdf", PDF, pdf)]).unwrap();
        let mut for_claude = turn.clone();
        for_claude
            .deliver_files(&[PDF.to_owned()], "Claude Code")
            .unwrap();
        let native = for_claude.into_native();
        assert_eq!(
            (native.files.len(), native.files[0].name.as_str()),
            (1, "paper.pdf")
        );
        assert!(!native.prompt.contains("paper.pdf"));
        assert_eq!(
            turn.clone().deliver_files(&[], "Codex").unwrap_err(),
            "paper.pdf was not sent: Codex cannot read a PDF. Claude Code and Antigravity can."
        );

        // A workbook goes to an Agent that does not read it as its text, its
        // record still the file's, marked so.
        let book = workbook();
        let mut turn =
            PreparedTurn::new("sum it".into(), vec![file("book.xlsx", XLSX, &book)]).unwrap();
        turn.deliver_files(&[PDF.to_owned()], "Claude Code")
            .unwrap();
        let native = turn.into_native();
        assert!(native.files.is_empty());
        assert!(
            native
                .prompt
                .contains("Synchord read this text from book.xlsx, an Excel workbook")
        );
        assert!(
            native
                .prompt
                .contains("## Sheet Data: 1 rows, 2 columns\nname\t12\n")
        );
        assert_eq!(
            (
                native.attachments[0].media_type.as_str(),
                native.attachments[0].size_bytes,
                native.attachments[0].read_as_text
            ),
            (XLSX, book.len() as u64, true)
        );
    }
}
