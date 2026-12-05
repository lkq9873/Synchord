//! PDF and Office files sent with a turn: which types Synchord carries,
//! and which of them each Agent takes as the file itself.
//!
//! Measured on 2026-10-18, each Agent's cheapest model, one small file each
//! holding a code word:
//! - Claude Code 2.1.300 read a PDF sent as a `document` block; a Word file
//!   sent the same way "could not be processed and was removed".
//! - Antigravity's server (2.19.1, Gemini 3.8 Flash) read a PDF, a Word and a
//!   PowerPoint file in its `media` input; an Excel file failed every attempt
//!   with the API's INTERNAL error.
//! - Codex 0.162.1 and Muse Code 1.4.10 have no document part in their input:
//!   Codex takes text, images, audio, skills and mentions; Muse text, images,
//!   skills and video.
//! - Grok Build 1.0.62 kept a PDF sent as an embedded resource among its
//!   attachments, could not read it with its tools, and answered with a code
//!   word the file did not hold.
//!
//! An Office file goes to every other Agent as the text Synchord reads from
//! it (`workspace::office_text`), marked so in the transcript. A PDF goes to
//! no other Agent: it is refused with the reason before anything is sent.

use synchord_protocol::AgentKind;

pub(crate) const PDF: &str = "application/pdf";
pub(crate) const DOCX: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
pub(crate) const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
pub(crate) const PPTX: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.presentation";

/// One file, decoded: the whole of a turn's attachment allowance. Its
/// base64 still fits a queued message's stored body and one RPC frame.
pub(crate) const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;

pub(crate) fn is_office(media_type: &str) -> bool {
    matches!(media_type, DOCX | XLSX | PPTX)
}

/// The extension a carried type is named by; none for a type a
/// `TurnAttachment::File` does not carry.
pub(crate) fn extension_for(media_type: &str) -> Option<&'static str> {
    match media_type {
        PDF => Some("pdf"),
        DOCX => Some("docx"),
        XLSX => Some("xlsx"),
        PPTX => Some("pptx"),
        _ => None,
    }
}

/// The bytes begin as their type does: a PDF's header within its first
/// kilobyte, an Office Open XML package's ZIP signature.
pub(crate) fn header_matches(bytes: &[u8], media_type: &str) -> bool {
    match media_type {
        PDF => bytes[..bytes.len().min(1024)]
            .windows(5)
            .any(|window| window == b"%PDF-"),
        DOCX | XLSX | PPTX => bytes.starts_with(b"PK\x03\x04"),
        _ => false,
    }
}

/// The types this Agent takes as the file itself, as measured above.
pub(crate) fn native_types(agent: AgentKind) -> &'static [&'static str] {
    match agent {
        AgentKind::Claude => &[PDF],
        AgentKind::Antigravity => &[PDF, DOCX, PPTX],
        AgentKind::Codex | AgentKind::Grok | AgentKind::Muse => &[],
    }
}

/// Why a PDF is not sent to an Agent that does not read one.
pub(crate) fn pdf_refusal(agent_name: &str, name: &str) -> String {
    format!("{name} was not sent: {agent_name} cannot read a PDF. Claude Code and Antigravity can.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pdf_and_office_open_xml_are_named_and_their_headers_must_agree() {
        assert_eq!(extension_for(XLSX), Some("xlsx"));
        assert_eq!(extension_for("application/msword"), None);
        assert!(header_matches(b"\n%PDF-1.7\n", PDF));
        assert!(!header_matches(b"PK\x03\x04rest", PDF));
        assert!(header_matches(b"PK\x03\x04rest", PPTX));
        assert!(!header_matches(b"%PDF-1.7", DOCX));
        assert!(!header_matches(b"", PDF));
    }

    #[test]
    fn each_agent_takes_what_it_was_measured_reading() {
        assert_eq!(native_types(AgentKind::Claude), &[PDF]);
        assert!(native_types(AgentKind::Antigravity).contains(&DOCX));
        assert!(!native_types(AgentKind::Antigravity).contains(&XLSX));
        for agent in [AgentKind::Codex, AgentKind::Grok, AgentKind::Muse] {
            assert!(native_types(agent).is_empty());
        }
        assert_eq!(
            pdf_refusal("Codex", "paper.pdf"),
            "paper.pdf was not sent: Codex cannot read a PDF. Claude Code and Antigravity can."
        );
    }
}
