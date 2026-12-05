//! Bounded read-only previews of PDF and Office Open XML workspace files.
//!
//! A PDF goes to the desktop whole and is drawn by its own viewer (Chromium's,
//! measured on Electron 44.4.1). A Word, Excel or PowerPoint file is read for
//! what it records: paragraphs and tables, each cell's stored value (a
//! formula's last result), each slide's text. Nothing in a file runs: no
//! macro, formula, external link or embedded object is evaluated or followed,
//! and nothing is written. The file, the package's parts and what they
//! inflate to, rows, columns, text and time are all capped; past a cap the
//! file is refused, or the answer says it was cut short.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{Cursor, Read, Seek};
use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine;
use chrono::{Days, NaiveDate};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use synchord_protocol::{
    DocumentBlock, FilePreview, PreviewSheet, PreviewSlide, PreviewWorkspaceFileResponse, RelPath,
};
use zip::ZipArchive;

use super::{WorkspaceError, canonical_target, observed_path_state};

const MIB: u64 = 1024 * 1024;
/// Its base64 must fit one 16 MiB RPC frame with room to spare.
const MAX_PDF_BYTES: u64 = 10 * MIB;
/// Office packages are read part by part, so their pictures cost nothing.
const MAX_PACKAGE_BYTES: u64 = 100 * MIB;
const MAX_PARTS: usize = 10_000;
const MAX_PART_BYTES: u64 = 32 * MIB;
const MAX_INFLATED_BYTES: u64 = 128 * MIB;
const BUDGET: Duration = Duration::from_secs(10);
const MAX_ROWS: usize = 200;
const MAX_COLUMNS: usize = 32;
const MAX_CELL_CHARS: usize = 512;
const MAX_BLOCKS: usize = 2_000;
const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_SLIDES: usize = 500;
const MAX_SHEET_NAMES: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pdf,
    Word,
    Excel,
    PowerPoint,
}

impl Kind {
    fn of(path: &str) -> Option<Self> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let (_, extension) = name.rsplit_once('.')?;
        match extension.to_ascii_lowercase().as_str() {
            "pdf" => Some(Self::Pdf),
            "docx" | "docm" => Some(Self::Word),
            "xlsx" | "xlsm" => Some(Self::Excel),
            "pptx" | "pptm" => Some(Self::PowerPoint),
            _ => None,
        }
    }
}

pub(super) fn preview_sync(
    workspace_root: &Path,
    path: RelPath,
    sheet: Option<String>,
) -> Result<PreviewWorkspaceFileResponse, WorkspaceError> {
    let started = Instant::now();
    let kind = Kind::of(path.as_str()).ok_or_else(|| {
        WorkspaceError::new("preview reads PDF, Word, Excel and PowerPoint files")
    })?;
    let target = canonical_target(workspace_root, Some(&path))?;
    let mut file = File::open(&target).map_err(|error| {
        WorkspaceError::new(format!("cannot read {}: {error}", target.display()))
    })?;
    // One handle for the size, the revision and the bytes, so they agree.
    let metadata = file.metadata().map_err(|error| {
        WorkspaceError::new(format!("cannot inspect {}: {error}", target.display()))
    })?;
    if !metadata.is_file() {
        return Err(WorkspaceError::new("requested path is not a regular file"));
    }
    let limit = if kind == Kind::Pdf {
        MAX_PDF_BYTES
    } else {
        MAX_PACKAGE_BYTES
    };
    if metadata.len() > limit {
        return Err(WorkspaceError::new(format!(
            "the file is over the {} MiB preview limit; it was not read",
            limit / MIB
        )));
    }
    let revision = observed_path_state(path.clone(), &metadata)
        .revision
        .unwrap_or_default();
    let (preview, truncated) = if kind == Kind::Pdf {
        (pdf(&mut file)?, false)
    } else {
        let mut package = Package::open(file, started)?;
        match kind {
            Kind::Word => word(&mut package)?,
            Kind::Excel => excel(&mut package, sheet.as_deref())?,
            _ => slides(&mut package)?,
        }
    };
    Ok(PreviewWorkspaceFileResponse {
        path,
        byte_len: metadata.len(),
        revision,
        preview,
        truncated,
    })
}

fn pdf(file: &mut File) -> Result<FilePreview, WorkspaceError> {
    let mut bytes = Vec::new();
    file.take(MAX_PDF_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| WorkspaceError::new(format!("cannot read the PDF: {error}")))?;
    if bytes.len() as u64 > MAX_PDF_BYTES {
        return Err(WorkspaceError::new(
            "the file is over the 10 MiB preview limit; it was not read",
        ));
    }
    // Readers accept the header anywhere in the first kilobyte.
    if !bytes[..bytes.len().min(1024)]
        .windows(5)
        .any(|window| window == b"%PDF-")
    {
        return Err(WorkspaceError::new(
            "the file does not begin as a PDF does; it was not read",
        ));
    }
    Ok(FilePreview::Pdf {
        data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

/// The most worksheets an Excel file's text reads.
const MAX_TEXT_SHEETS: usize = 16;

/// The text of a Word, Excel or PowerPoint file sent with a message to an
/// Agent that does not read the file itself (`deliver_files`), read
/// with the preview's bounds. It says what it is and what it leaves out.
pub(crate) fn office_text(name: &str, media_type: &str, bytes: &[u8]) -> Result<String, String> {
    use crate::file_input::{DOCX, PPTX, XLSX};
    let mut package =
        Package::open(Cursor::new(bytes), Instant::now()).map_err(|e| e.to_string())?;
    let mut text = String::new();
    let mut truncated;
    match media_type {
        DOCX => {
            let (preview, cut) = word(&mut package).map_err(|e| e.to_string())?;
            truncated = cut;
            let _ = writeln!(
                text,
                "Synchord read this text from {name}, a Word document; pictures and formatting are left out."
            );
            if let FilePreview::Document { blocks } = preview {
                for block in blocks {
                    text.push('\n');
                    match block {
                        DocumentBlock::Paragraph {
                            text: words,
                            heading: Some(level),
                            ..
                        } => {
                            let _ = writeln!(text, "{} {words}", "#".repeat(usize::from(level)));
                        }
                        DocumentBlock::Paragraph {
                            text: words,
                            list_item: true,
                            ..
                        } => {
                            let _ = writeln!(text, "- {words}");
                        }
                        DocumentBlock::Paragraph { text: words, .. } => {
                            let _ = writeln!(text, "{words}");
                        }
                        DocumentBlock::Table { rows } => {
                            for row in rows {
                                let cells: Vec<String> =
                                    row.iter().map(|cell| cell.replace('\n', " / ")).collect();
                                let _ = writeln!(text, "| {} |", cells.join(" | "));
                            }
                        }
                    }
                    if text.len() > MAX_TEXT_BYTES {
                        truncated = true;
                        break;
                    }
                }
            }
        }
        XLSX => {
            let workbook = Workbook::open(&mut package).map_err(|e| e.to_string())?;
            let shown = workbook.shown();
            let _ = writeln!(
                text,
                "Synchord read this text from {name}, an Excel workbook: each worksheet's stored values, tab-separated. Formulas were not evaluated (each shows its last result); charts, pictures and formatting are left out."
            );
            truncated = shown.len() > MAX_TEXT_SHEETS;
            for entry in shown.into_iter().take(MAX_TEXT_SHEETS) {
                let (sheet, cut) = workbook
                    .sheet(&mut package, entry)
                    .map_err(|e| e.to_string())?;
                let width = sheet.rows.first().map_or(0, Vec::len);
                let _ = write!(
                    text,
                    "\n## Sheet {}: {} rows, {} columns",
                    sheet.name, sheet.row_count, sheet.column_count
                );
                if cut {
                    truncated = true;
                    let _ = write!(
                        text,
                        " (the first {} rows and {} columns here)",
                        sheet.rows.len(),
                        width
                    );
                }
                text.push('\n');
                for row in &sheet.rows {
                    let last = row
                        .iter()
                        .rposition(|cell| !cell.is_empty())
                        .map_or(0, |at| at + 1);
                    let cells: Vec<String> = row[..last]
                        .iter()
                        .map(|cell| cell.replace(['\t', '\n'], " "))
                        .collect();
                    let _ = writeln!(text, "{}", cells.join("\t"));
                }
                if text.len() > MAX_TEXT_BYTES {
                    truncated = true;
                    break;
                }
            }
        }
        PPTX => {
            let (preview, cut) = slides(&mut package).map_err(|e| e.to_string())?;
            truncated = cut;
            let _ = writeln!(
                text,
                "Synchord read this text from {name}, a PowerPoint presentation: each slide's text in order; pictures and formatting are left out."
            );
            if let FilePreview::Slides { slides } = preview {
                for slide in slides {
                    match &slide.title {
                        Some(title) => {
                            let _ = writeln!(text, "\n## Slide {}: {title}", slide.number);
                        }
                        None => {
                            let _ = writeln!(text, "\n## Slide {}", slide.number);
                        }
                    }
                    for paragraph in &slide.paragraphs {
                        let _ = writeln!(text, "{paragraph}");
                    }
                }
            }
        }
        _ => return Err("it is not a Word, Excel or PowerPoint file".to_owned()),
    }
    if text.len() > MAX_TEXT_BYTES {
        let mut cut = MAX_TEXT_BYTES;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        truncated = true;
    }
    if truncated {
        text.push_str(
            "\n\n(Synchord read only part of this file: it runs past the reader's limits.)",
        );
    }
    Ok(text)
}

struct Relationship {
    target: String,
    kind: String,
}

/// An Office Open XML package, read one bounded part at a time.
struct Package<R> {
    archive: ZipArchive<R>,
    inflated: u64,
    started: Instant,
}

impl<R: Read + Seek> Package<R> {
    fn open(file: R, started: Instant) -> Result<Self, WorkspaceError> {
        let archive = ZipArchive::new(file).map_err(|_| {
            WorkspaceError::new(
                "the file is not an Office Open XML package (a password-protected Office file is not one either); it was not read",
            )
        })?;
        if archive.len() > MAX_PARTS {
            return Err(WorkspaceError::new(format!(
                "the package holds over {MAX_PARTS} parts; it was not read"
            )));
        }
        Ok(Self {
            archive,
            inflated: 0,
            started,
        })
    }

    fn in_time(&self) -> Result<(), WorkspaceError> {
        if self.started.elapsed() > BUDGET {
            Err(WorkspaceError::new(
                "the preview stopped at its 10 second limit",
            ))
        } else {
            Ok(())
        }
    }

    /// A part by name; part names are case-insensitive in a package.
    fn part(&mut self, name: &str) -> Result<Option<Vec<u8>>, WorkspaceError> {
        self.in_time()?;
        let found = if self.archive.index_for_name(name).is_some() {
            name.to_owned()
        } else {
            match self
                .archive
                .file_names()
                .find(|candidate| candidate.eq_ignore_ascii_case(name))
            {
                Some(candidate) => candidate.to_owned(),
                None => return Ok(None),
            }
        };
        let unreadable = || WorkspaceError::new(format!("cannot read the package's {name}"));
        let mut entry = self.archive.by_name(&found).map_err(|_| unreadable())?;
        if entry.encrypted() {
            return Err(unreadable());
        }
        if entry.size() > MAX_PART_BYTES {
            return Err(WorkspaceError::new(format!(
                "the package's {name} inflates past {} MiB; it was not read",
                MAX_PART_BYTES / MIB
            )));
        }
        let mut bytes = Vec::new();
        // The declared size can lie; the reader's own bound cannot.
        (&mut entry)
            .take(MAX_PART_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unreadable())?;
        if bytes.len() as u64 > MAX_PART_BYTES {
            return Err(WorkspaceError::new(format!(
                "the package's {name} inflates past {} MiB; it was not read",
                MAX_PART_BYTES / MIB
            )));
        }
        self.inflated += bytes.len() as u64;
        if self.inflated > MAX_INFLATED_BYTES {
            return Err(WorkspaceError::new(format!(
                "the package inflates past {} MiB; the preview stopped",
                MAX_INFLATED_BYTES / MIB
            )));
        }
        Ok(Some(bytes))
    }

    /// The relationships of `source`, by id, their targets as part names.
    fn relationships(
        &mut self,
        source: &str,
    ) -> Result<HashMap<String, Relationship>, WorkspaceError> {
        let (directory, file) = source.rsplit_once('/').unwrap_or(("", source));
        let rels = if directory.is_empty() {
            format!("_rels/{file}.rels")
        } else {
            format!("{directory}/_rels/{file}.rels")
        };
        let mut found = HashMap::new();
        let Some(bytes) = self.part(&rels)? else {
            return Ok(found);
        };
        let mut reader = xml(&bytes);
        loop {
            match next(&mut reader, &rels)? {
                Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == b"Relationship" => {
                    if attribute(&e, b"TargetMode", false).as_deref() == Some("External") {
                        continue;
                    }
                    if let (Some(id), Some(target)) =
                        (attribute(&e, b"Id", false), attribute(&e, b"Target", false))
                    {
                        found.insert(
                            id,
                            Relationship {
                                target: resolve(directory, &target),
                                kind: attribute(&e, b"Type", false).unwrap_or_default(),
                            },
                        );
                    }
                }
                Event::Eof => return Ok(found),
                _ => {}
            }
        }
    }

    /// The package's main part (the officeDocument relationship), or `usual`.
    fn main_part(&mut self, usual: &str) -> Result<String, WorkspaceError> {
        Ok(self
            .relationships("")?
            .into_values()
            .find(|relationship| relationship.kind.ends_with("/officeDocument"))
            .map(|relationship| relationship.target)
            .unwrap_or_else(|| usual.to_owned()))
    }

    fn required(&mut self, name: &str) -> Result<Vec<u8>, WorkspaceError> {
        self.part(name)?.ok_or_else(|| {
            WorkspaceError::new(format!(
                "the package has no {name}; it is not the file its name says"
            ))
        })
    }
}

/// A relationship target as a part name: absolute from the package root, or
/// relative to the source part's directory.
fn resolve(directory: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') || directory.is_empty() {
        Vec::new()
    } else {
        directory.split('/').collect()
    };
    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            segment => parts.push(segment),
        }
    }
    parts.join("/")
}

fn xml(bytes: &[u8]) -> Reader<&[u8]> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    reader
}

fn next<'a>(reader: &mut Reader<&'a [u8]>, part: &str) -> Result<Event<'a>, WorkspaceError> {
    reader.read_event().map_err(|error| {
        WorkspaceError::new(format!("the package's {part} is not well-formed: {error}"))
    })
}

/// An attribute by local name; `prefixed` tells `r:id` from a plain `id`.
fn attribute(element: &BytesStart, local: &[u8], prefixed: bool) -> Option<String> {
    element
        .attributes()
        .flatten()
        .find(|attribute| {
            attribute.key.local_name().as_ref() == local
                && attribute.key.prefix().is_some() == prefixed
        })
        .and_then(|attribute| attribute.unescape_value().ok().map(Cow::into_owned))
}

/// An attribute by local name, whatever its prefix (WordprocessingML's `w:val`).
fn any_attribute(element: &BytesStart, local: &[u8]) -> Option<String> {
    element
        .attributes()
        .flatten()
        .find(|attribute| attribute.key.local_name().as_ref() == local)
        .and_then(|attribute| attribute.unescape_value().ok().map(Cow::into_owned))
}

/// The characters an event carries, with references resolved.
fn characters<'a>(event: &Event<'a>) -> Option<Cow<'a, str>> {
    match event {
        Event::Text(text) => text.xml_content().ok(),
        Event::CData(data) => data.decode().ok(),
        Event::GeneralRef(reference) => match reference.resolve_char_ref() {
            Ok(Some(character)) => Some(Cow::Owned(character.to_string())),
            _ => reference
                .decode()
                .ok()
                .and_then(|name| quick_xml::escape::resolve_xml_entity(&name))
                .map(Cow::Borrowed),
        },
        _ => None,
    }
}

fn clip(mut text: String, chars: usize) -> String {
    if let Some((cut, _)) = text.char_indices().nth(chars) {
        text.truncate(cut);
        text.push('…');
    }
    text
}

/// Content written twice: alternate content again for older readers
/// (`mc:Fallback`), and a tracked move's text where it came from (`w:moveFrom`).
struct Fallback(usize);

impl Fallback {
    /// Whether this event lies inside such a copy and is to be passed over.
    fn skips(&mut self, event: &Event) -> bool {
        match event {
            Event::Start(e)
                if self.0 > 0 || matches!(e.local_name().as_ref(), b"Fallback" | b"moveFrom") =>
            {
                self.0 += 1;
                true
            }
            Event::End(_) if self.0 > 0 => {
                self.0 -= 1;
                true
            }
            _ => self.0 > 0,
        }
    }
}

// ---- Word ----

#[derive(Default)]
struct Paragraph {
    text: String,
    style: Option<String>,
    outline: Option<u8>,
    list_item: bool,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<String>>,
    row: Vec<String>,
    cell: String,
}

fn word<R: Read + Seek>(package: &mut Package<R>) -> Result<(FilePreview, bool), WorkspaceError> {
    let main = package.main_part("word/document.xml")?;
    let relationships = package.relationships(&main)?;
    let styles = match relationships
        .values()
        .find(|relationship| relationship.kind.ends_with("/styles"))
    {
        Some(relationship) => {
            let name = relationship.target.clone();
            match package.part(&name)? {
                Some(bytes) => heading_styles(&bytes, &name)?,
                None => HashMap::new(),
            }
        }
        None => HashMap::new(),
    };
    let bytes = package.required(&main)?;
    let mut reader = xml(&bytes);
    let mut fallback = Fallback(0);
    let mut blocks = Vec::new();
    let mut paragraphs: Vec<Paragraph> = Vec::new();
    let mut tables: Vec<Table> = Vec::new();
    let mut text_depth = 0usize;
    let mut run_depth = 0usize;
    let mut properties = 0usize;
    let mut written = 0usize;
    let mut events = 0usize;
    let mut truncated = false;
    loop {
        events += 1;
        if events.is_multiple_of(4096) {
            package.in_time()?;
        }
        let event = next(&mut reader, &main)?;
        if matches!(event, Event::Eof) {
            break;
        }
        if fallback.skips(&event) {
            continue;
        }
        match &event {
            Event::Start(e) => match e.local_name().as_ref() {
                b"p" => paragraphs.push(Paragraph::default()),
                b"pPr" => properties += 1,
                b"r" => run_depth += 1,
                b"t" => text_depth += 1,
                b"tbl" => tables.push(Table::default()),
                b"tr" => {
                    if let Some(table) = tables.last_mut() {
                        table.row.clear();
                    }
                }
                b"tc" => {
                    if let Some(table) = tables.last_mut() {
                        table.cell.clear();
                    }
                }
                b"numPr" if properties == 1 => {
                    if let Some(paragraph) = paragraphs.last_mut() {
                        paragraph.list_item = true;
                    }
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"tab" if run_depth > 0 => push_text(&mut paragraphs, "\t"),
                b"br" | b"cr" if run_depth > 0 => push_text(&mut paragraphs, "\n"),
                b"pStyle" if properties == 1 => {
                    if let Some(paragraph) = paragraphs.last_mut() {
                        paragraph.style = any_attribute(e, b"val");
                    }
                }
                b"outlineLvl" if properties == 1 => {
                    if let Some(paragraph) = paragraphs.last_mut() {
                        paragraph.outline = any_attribute(e, b"val")
                            .and_then(|level| level.parse::<u8>().ok())
                            .filter(|level| *level < 6)
                            .map(|level| level + 1);
                    }
                }
                b"numPr" if properties == 1 => {
                    if let Some(paragraph) = paragraphs.last_mut() {
                        paragraph.list_item = true;
                    }
                }
                _ => {}
            },
            Event::End(e) => match e.local_name().as_ref() {
                b"t" => text_depth = text_depth.saturating_sub(1),
                b"r" => run_depth = run_depth.saturating_sub(1),
                b"pPr" => properties = properties.saturating_sub(1),
                b"p" => {
                    let Some(paragraph) = paragraphs.pop() else {
                        continue;
                    };
                    let text = paragraph.text.trim_end().to_owned();
                    if let Some(table) = tables.last_mut() {
                        if !text.is_empty() {
                            if !table.cell.is_empty() {
                                table.cell.push('\n');
                            }
                            table.cell.push_str(&text);
                        }
                        continue;
                    }
                    if text.trim().is_empty() {
                        continue;
                    }
                    written += text.len();
                    let heading = paragraph.outline.or_else(|| {
                        paragraph
                            .style
                            .as_deref()
                            .and_then(|style| styles.get(style).copied())
                    });
                    blocks.push(DocumentBlock::Paragraph {
                        text,
                        heading,
                        list_item: paragraph.list_item && heading.is_none(),
                    });
                }
                b"tc" => {
                    if let Some(table) = tables.last_mut() {
                        let cell = clip(std::mem::take(&mut table.cell), MAX_CELL_CHARS);
                        if table.row.len() < MAX_COLUMNS {
                            table.row.push(cell);
                        } else {
                            truncated = true;
                        }
                    }
                }
                b"tr" => {
                    if let Some(table) = tables.last_mut() {
                        let row = std::mem::take(&mut table.row);
                        if table.rows.len() < MAX_ROWS {
                            table.rows.push(row);
                        } else {
                            truncated = true;
                        }
                    }
                }
                b"tbl" => {
                    let Some(table) = tables.pop() else {
                        continue;
                    };
                    let flat = || {
                        table
                            .rows
                            .iter()
                            .map(|row| row.join(" | "))
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    if let Some(outer) = tables.last_mut() {
                        let text = flat();
                        if !outer.cell.is_empty() && !text.is_empty() {
                            outer.cell.push('\n');
                        }
                        outer.cell.push_str(&text);
                    } else if !table.rows.is_empty() {
                        written += table.rows.iter().flatten().map(String::len).sum::<usize>();
                        blocks.push(DocumentBlock::Table { rows: table.rows });
                    }
                }
                _ => {}
            },
            other if text_depth > 0 => {
                if let Some(text) = characters(other) {
                    push_text(&mut paragraphs, &text);
                }
            }
            _ => {}
        }
        if blocks.len() >= MAX_BLOCKS || written >= MAX_TEXT_BYTES {
            truncated = true;
            break;
        }
    }
    Ok((FilePreview::Document { blocks }, truncated))
}

fn push_text(paragraphs: &mut [Paragraph], text: &str) {
    if let Some(paragraph) = paragraphs.last_mut()
        && paragraph.text.len() < MAX_TEXT_BYTES
    {
        paragraph.text.push_str(text);
    }
}

/// Paragraph style ids that are headings, and their level: by the style's
/// name ("heading 2", "Title"), its outline level, or the style it is based on.
fn heading_styles(bytes: &[u8], part: &str) -> Result<HashMap<String, u8>, WorkspaceError> {
    struct Style {
        level: Option<u8>,
        based_on: Option<String>,
    }
    let mut styles: HashMap<String, Style> = HashMap::new();
    let mut current: Option<(String, Style)> = None;
    let mut reader = xml(bytes);
    loop {
        match next(&mut reader, part)? {
            Event::Start(e) if e.local_name().as_ref() == b"style" => {
                current = (any_attribute(&e, b"type").as_deref() == Some("paragraph"))
                    .then(|| any_attribute(&e, b"styleId"))
                    .flatten()
                    .map(|id| {
                        (
                            id,
                            Style {
                                level: None,
                                based_on: None,
                            },
                        )
                    });
            }
            Event::Empty(e) => {
                let Some((_, style)) = current.as_mut() else {
                    continue;
                };
                match e.local_name().as_ref() {
                    b"name" => {
                        let name = any_attribute(&e, b"val").unwrap_or_default().to_lowercase();
                        if name == "title" {
                            style.level = style.level.or(Some(1));
                        } else if let Some(level) = name
                            .strip_prefix("heading ")
                            .and_then(|level| level.trim().parse::<u8>().ok())
                            .filter(|level| (1..=6).contains(level))
                        {
                            style.level = Some(level);
                        }
                    }
                    b"outlineLvl" => {
                        if let Some(level) = any_attribute(&e, b"val")
                            .and_then(|level| level.parse::<u8>().ok())
                            .filter(|level| *level < 6)
                        {
                            style.level = style.level.or(Some(level + 1));
                        }
                    }
                    b"basedOn" => style.based_on = any_attribute(&e, b"val"),
                    _ => {}
                }
            }
            Event::End(e) if e.local_name().as_ref() == b"style" => {
                if let Some((id, style)) = current.take() {
                    styles.insert(id, style);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut levels = HashMap::new();
    for id in styles.keys() {
        let mut at = id.as_str();
        for _ in 0..8 {
            let Some(style) = styles.get(at) else { break };
            if let Some(level) = style.level {
                levels.insert(id.clone(), level);
                break;
            }
            match style.based_on.as_deref() {
                Some(parent) => at = parent,
                None => break,
            }
        }
    }
    Ok(levels)
}

// ---- Excel ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Plain,
    Percent,
    Date {
        time: bool,
        seconds: bool,
        date: bool,
    },
}

/// A workbook's worksheets and what reading any of them needs.
struct Workbook {
    /// Name, relationship id and whether hidden, in the workbook's order.
    sheets: Vec<(String, String, bool)>,
    relationships: HashMap<String, Relationship>,
    strings: Vec<String>,
    formats: Vec<Shown>,
    date1904: bool,
}

impl Workbook {
    fn open<R: Read + Seek>(package: &mut Package<R>) -> Result<Self, WorkspaceError> {
        let main = package.main_part("xl/workbook.xml")?;
        let relationships = package.relationships(&main)?;
        let bytes = package.required(&main)?;
        let mut reader = xml(&bytes);
        let mut sheets: Vec<(String, String, bool)> = Vec::new();
        let mut date1904 = false;
        loop {
            match next(&mut reader, &main)? {
                Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                    b"workbookPr" => {
                        date1904 = matches!(
                            attribute(&e, b"date1904", false).as_deref(),
                            Some("1" | "true")
                        );
                    }
                    b"sheet" => {
                        let hidden = matches!(
                            attribute(&e, b"state", false).as_deref(),
                            Some("hidden" | "veryHidden")
                        );
                        if let (Some(name), Some(id)) =
                            (attribute(&e, b"name", false), attribute(&e, b"id", true))
                            && relationships.get(&id).is_some_and(|relationship| {
                                relationship.kind.ends_with("/worksheet")
                            })
                        {
                            sheets.push((name, id, hidden));
                        }
                    }
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
        }
        let strings = match relationships
            .values()
            .find(|relationship| relationship.kind.ends_with("/sharedStrings"))
            .map(|relationship| relationship.target.clone())
        {
            Some(name) => match package.part(&name)? {
                Some(bytes) => shared_strings(&bytes, &name)?,
                None => Vec::new(),
            },
            None => Vec::new(),
        };
        let formats = match relationships
            .values()
            .find(|relationship| relationship.kind.ends_with("/styles"))
            .map(|relationship| relationship.target.clone())
        {
            Some(name) => match package.part(&name)? {
                Some(bytes) => cell_formats(&bytes, &name)?,
                None => Vec::new(),
            },
            None => Vec::new(),
        };
        Ok(Self {
            sheets,
            relationships,
            strings,
            formats,
            date1904,
        })
    }

    /// Hidden sheets are left out as Excel leaves them out, unless all are.
    fn shown(&self) -> Vec<&(String, String, bool)> {
        if self.sheets.iter().any(|(_, _, hidden)| !hidden) {
            self.sheets
                .iter()
                .filter(|(_, _, hidden)| !hidden)
                .collect()
        } else {
            self.sheets.iter().collect()
        }
    }

    fn sheet<R: Read + Seek>(
        &self,
        package: &mut Package<R>,
        (name, id, _): &(String, String, bool),
    ) -> Result<(PreviewSheet, bool), WorkspaceError> {
        let target = self
            .relationships
            .get(id)
            .map(|relationship| relationship.target.clone())
            .ok_or_else(|| WorkspaceError::new("the worksheet's part is missing"))?;
        let bytes = package.required(&target)?;
        worksheet(
            package,
            &bytes,
            &target,
            name.clone(),
            &self.strings,
            &self.formats,
            self.date1904,
        )
    }
}

fn excel<R: Read + Seek>(
    package: &mut Package<R>,
    wanted: Option<&str>,
) -> Result<(FilePreview, bool), WorkspaceError> {
    let workbook = Workbook::open(package)?;
    let shown = workbook.shown();
    let chosen = match wanted {
        Some(name) => workbook
            .sheets
            .iter()
            .find(|(sheet, _, _)| sheet == name)
            .ok_or_else(|| {
                WorkspaceError::new(format!("the workbook has no worksheet named {name}"))
            })?,
        None => *shown
            .first()
            .ok_or_else(|| WorkspaceError::new("the workbook has no worksheet"))?,
    };
    let (sheet, truncated) = workbook.sheet(package, chosen)?;
    let names = shown
        .iter()
        .take(MAX_SHEET_NAMES)
        .map(|(name, _, _)| name.clone())
        .collect();
    Ok((
        FilePreview::Workbook {
            sheets: names,
            sheet,
        },
        truncated || shown.len() > MAX_SHEET_NAMES,
    ))
}

fn shared_strings(bytes: &[u8], part: &str) -> Result<Vec<String>, WorkspaceError> {
    let mut strings = Vec::new();
    let mut current: Option<String> = None;
    let mut text_depth = 0usize;
    // A phonetic reading (Japanese furigana) is not the cell's text.
    let mut phonetic = 0usize;
    let mut reader = xml(bytes);
    loop {
        let event = next(&mut reader, part)?;
        match &event {
            Event::Start(e) => match e.local_name().as_ref() {
                b"si" => current = Some(String::new()),
                b"rPh" => phonetic += 1,
                b"t" => text_depth += 1,
                _ => {}
            },
            Event::Empty(e) if e.local_name().as_ref() == b"si" => strings.push(String::new()),
            Event::End(e) => match e.local_name().as_ref() {
                b"si" => strings.push(clip(current.take().unwrap_or_default(), MAX_CELL_CHARS)),
                b"rPh" => phonetic = phonetic.saturating_sub(1),
                b"t" => text_depth = text_depth.saturating_sub(1),
                _ => {}
            },
            Event::Eof => return Ok(strings),
            other if text_depth > 0 && phonetic == 0 => {
                if let (Some(text), Some(current)) = (characters(other), current.as_mut())
                    && current.len() < MAX_CELL_CHARS * 4
                {
                    current.push_str(&text);
                }
            }
            _ => {}
        }
    }
}

/// How each cell style shows a number: a date, a percentage, or as stored.
fn cell_formats(bytes: &[u8], part: &str) -> Result<Vec<Shown>, WorkspaceError> {
    let mut custom: HashMap<u32, String> = HashMap::new();
    let mut styles = Vec::new();
    let mut in_cell_formats = false;
    let mut reader = xml(bytes);
    loop {
        let event = next(&mut reader, part)?;
        match &event {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                b"numFmt" => {
                    if let (Some(id), Some(code)) = (
                        attribute(e, b"numFmtId", false).and_then(|id| id.parse().ok()),
                        attribute(e, b"formatCode", false),
                    ) {
                        custom.insert(id, code);
                    }
                }
                b"cellXfs" if matches!(event, Event::Start(_)) => in_cell_formats = true,
                b"xf" if in_cell_formats => styles.push(
                    attribute(e, b"numFmtId", false)
                        .and_then(|id| id.parse::<u32>().ok())
                        .unwrap_or(0),
                ),
                _ => {}
            },
            Event::End(e) if e.local_name().as_ref() == b"cellXfs" => in_cell_formats = false,
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(styles
        .into_iter()
        .map(|id| match custom.get(&id) {
            Some(code) => shown_by_code(code),
            None => shown_by_builtin(id),
        })
        .collect())
}

fn shown_by_builtin(id: u32) -> Shown {
    match id {
        9 | 10 => Shown::Percent,
        14..=17 => Shown::Date {
            time: false,
            seconds: false,
            date: true,
        },
        18 | 20 => Shown::Date {
            time: true,
            seconds: false,
            date: false,
        },
        19 | 21 | 45..=47 => Shown::Date {
            time: true,
            seconds: true,
            date: false,
        },
        22 => Shown::Date {
            time: true,
            seconds: false,
            date: true,
        },
        // The East Asian locales' built-in date formats.
        27..=36 | 50..=58 => Shown::Date {
            time: false,
            seconds: false,
            date: true,
        },
        _ => Shown::Plain,
    }
}

fn shown_by_code(code: &str) -> Shown {
    // What the code says outside quoted text, escapes and [colour] or
    // [$-locale] sections; [h] or [mm] are elapsed times.
    let mut bare = String::new();
    let mut characters = code.chars();
    while let Some(character) = characters.next() {
        match character {
            '"' => {
                for inner in characters.by_ref() {
                    if inner == '"' {
                        break;
                    }
                }
            }
            '\\' | '_' | '*' => {
                characters.next();
            }
            '[' => {
                let section: String = characters.by_ref().take_while(|c| *c != ']').collect();
                if section
                    .chars()
                    .all(|c| matches!(c.to_ascii_lowercase(), 'h' | 'm' | 's'))
                {
                    bare.push_str(&section);
                }
            }
            other => bare.push(other.to_ascii_lowercase()),
        }
    }
    // Only the first section, for positive numbers.
    let first = bare.split(';').next().unwrap_or("");
    let date = first.contains('y') || first.contains('d');
    let time = first.contains('h') || first.contains('s');
    if date || time || (first.contains('m') && !first.contains('0') && !first.contains('#')) {
        return Shown::Date {
            time,
            seconds: first.contains('s'),
            date: date || !time,
        };
    }
    if first.contains('%') {
        Shown::Percent
    } else {
        Shown::Plain
    }
}

fn column_of(reference: &str) -> Option<usize> {
    let mut column = 0usize;
    let mut letters = 0;
    for character in reference.chars() {
        if character.is_ascii_alphabetic() {
            column = column * 26 + (character.to_ascii_uppercase() as usize - 'A' as usize + 1);
            letters += 1;
            if letters > 3 {
                return None;
            }
        } else {
            break;
        }
    }
    (letters > 0).then(|| column - 1)
}

fn worksheet<R: Read + Seek>(
    package: &Package<R>,
    bytes: &[u8],
    part: &str,
    name: String,
    strings: &[String],
    formats: &[Shown],
    date1904: bool,
) -> Result<(PreviewSheet, bool), WorkspaceError> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row_count = 0u64;
    let mut column_count = 0u32;
    let mut dimension: Option<(u64, u32)> = None;
    let mut row = 0u64;
    let mut column = 0usize;
    let mut cell_type = String::new();
    let mut cell_style = 0usize;
    let mut value: Option<String> = None;
    let mut inline: Option<String> = None;
    let mut in_value = false;
    let mut text_depth = 0usize;
    let mut phonetic = 0usize;
    let mut truncated = false;
    let mut events = 0usize;
    let mut reader = xml(bytes);
    loop {
        events += 1;
        if events.is_multiple_of(4096) {
            package.in_time()?;
        }
        let event = next(&mut reader, part)?;
        match &event {
            Event::Start(e) | Event::Empty(e) => {
                let empty = matches!(event, Event::Empty(_));
                match e.local_name().as_ref() {
                    b"dimension" => {
                        // "A1:H5000": the last cell gives the extent.
                        dimension = attribute(e, b"ref", false).and_then(|range| {
                            let last = range.rsplit(':').next()?.to_owned();
                            let column = column_of(&last)? as u32 + 1;
                            let digits: String = last
                                .chars()
                                .skip_while(|c| c.is_ascii_alphabetic())
                                .collect();
                            Some((digits.parse().ok()?, column))
                        });
                    }
                    b"row" => {
                        row = attribute(e, b"r", false)
                            .and_then(|r| r.parse().ok())
                            .unwrap_or(row + 1);
                        row_count = row_count.max(row);
                        column = 0;
                        if row as usize > MAX_ROWS {
                            truncated = true;
                            // The extent is known; the rest need not be read.
                            if dimension.is_some() {
                                break;
                            }
                        }
                    }
                    b"c" => {
                        column = attribute(e, b"r", false)
                            .and_then(|reference| column_of(&reference))
                            .unwrap_or(column);
                        column_count = column_count.max(column as u32 + 1);
                        cell_type = attribute(e, b"t", false).unwrap_or_default();
                        cell_style = attribute(e, b"s", false)
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0);
                        value = None;
                        inline = None;
                        if empty {
                            column += 1;
                        }
                    }
                    b"v" if !empty => {
                        in_value = true;
                        value = Some(String::new());
                    }
                    b"is" if !empty => inline = Some(String::new()),
                    b"rPh" if !empty => phonetic += 1,
                    b"t" if !empty => text_depth += 1,
                    _ => {}
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"v" => in_value = false,
                b"rPh" => phonetic = phonetic.saturating_sub(1),
                b"t" => text_depth = text_depth.saturating_sub(1),
                b"c" => {
                    if row >= 1 && (row as usize) <= MAX_ROWS {
                        if column < MAX_COLUMNS {
                            let shown = shown_value(
                                &cell_type,
                                value.take(),
                                inline.take(),
                                strings,
                                formats.get(cell_style).copied().unwrap_or(Shown::Plain),
                                date1904,
                            );
                            if !shown.is_empty() {
                                let index = row as usize - 1;
                                if rows.len() <= index {
                                    rows.resize_with(index + 1, Vec::new);
                                }
                                let cells = &mut rows[index];
                                if cells.len() <= column {
                                    cells.resize(column + 1, String::new());
                                }
                                cells[column] = clip(shown, MAX_CELL_CHARS);
                            }
                        } else {
                            truncated = true;
                        }
                    }
                    column += 1;
                }
                _ => {}
            },
            Event::Eof => break,
            other => {
                if let Some(text) = characters(other) {
                    if in_value {
                        if let Some(value) = value.as_mut() {
                            value.push_str(&text);
                        }
                    } else if text_depth > 0
                        && phonetic == 0
                        && let Some(inline) = inline.as_mut()
                        && inline.len() < MAX_CELL_CHARS * 4
                    {
                        inline.push_str(&text);
                    }
                }
            }
        }
    }
    if let Some((rows_in_extent, columns_in_extent)) = dimension {
        row_count = row_count.max(rows_in_extent);
        column_count = column_count.max(columns_in_extent);
    }
    if column_count as usize > MAX_COLUMNS {
        truncated = true;
    }
    let width = (column_count as usize).min(MAX_COLUMNS);
    for cells in &mut rows {
        cells.resize(width, String::new());
    }
    Ok((
        PreviewSheet {
            name,
            rows,
            row_count,
            column_count,
        },
        truncated,
    ))
}

fn shown_value(
    cell_type: &str,
    value: Option<String>,
    inline: Option<String>,
    strings: &[String],
    shown: Shown,
    date1904: bool,
) -> String {
    match cell_type {
        "s" => value
            .and_then(|index| index.trim().parse::<usize>().ok())
            .and_then(|index| strings.get(index).cloned())
            .unwrap_or_default(),
        "inlineStr" => inline.unwrap_or_default(),
        "b" => match value.as_deref().map(str::trim) {
            Some("1") => "TRUE".into(),
            Some("0") => "FALSE".into(),
            _ => String::new(),
        },
        // An error ("#DIV/0!"), a formula's text result, an ISO date.
        "e" | "str" | "d" => value.unwrap_or_default(),
        _ => value
            .map(|raw| number(raw.trim(), shown, date1904))
            .unwrap_or_default(),
    }
}

/// A stored number as Excel would show it in General, a date or a percentage:
/// fifteen significant digits, as Excel keeps.
fn number(raw: &str, shown: Shown, date1904: bool) -> String {
    let Ok(value) = raw.parse::<f64>() else {
        return raw.to_owned();
    };
    if !value.is_finite() {
        return raw.to_owned();
    }
    match shown {
        Shown::Date {
            time,
            seconds,
            date,
        } => serial_date(value, date1904, date, time, seconds).unwrap_or_else(|| general(value)),
        Shown::Percent => format!("{}%", general(value * 100.0)),
        Shown::Plain => general(value),
    }
}

fn general(value: f64) -> String {
    let rounded: f64 = format!("{value:.14e}").parse().unwrap_or(value);
    let text = format!("{rounded}");
    if text == "-0" { "0".into() } else { text }
}

fn serial_date(
    value: f64,
    date1904: bool,
    date: bool,
    time: bool,
    seconds: bool,
) -> Option<String> {
    if !(0.0..2_958_466.0).contains(&value) {
        return None;
    }
    let days = value.floor() as u64;
    let mut second_of_day = ((value - value.floor()) * 86_400.0).round() as u64;
    let mut days = days;
    if second_of_day >= 86_400 {
        second_of_day -= 86_400;
        days += 1;
    }
    let shown_time = if seconds {
        format!(
            "{:02}:{:02}:{:02}",
            second_of_day / 3600,
            second_of_day / 60 % 60,
            second_of_day % 60
        )
    } else {
        format!("{:02}:{:02}", second_of_day / 3600, second_of_day / 60 % 60)
    };
    if !date {
        return Some(shown_time);
    }
    let day = if date1904 {
        NaiveDate::from_ymd_opt(1904, 1, 1)?.checked_add_days(Days::new(days))?
    } else if days == 60 {
        // Excel keeps Lotus 1-2-3's 29 February 1900, a day that never was.
        return Some(if time {
            format!("1900-02-29 {shown_time}")
        } else {
            "1900-02-29".into()
        });
    } else if days < 60 {
        NaiveDate::from_ymd_opt(1899, 12, 31)?.checked_add_days(Days::new(days))?
    } else {
        NaiveDate::from_ymd_opt(1899, 12, 30)?.checked_add_days(Days::new(days))?
    };
    let shown_date = day.format("%Y-%m-%d").to_string();
    Some(if time {
        format!("{shown_date} {shown_time}")
    } else {
        shown_date
    })
}

// ---- PowerPoint ----

fn slides<R: Read + Seek>(package: &mut Package<R>) -> Result<(FilePreview, bool), WorkspaceError> {
    let main = package.main_part("ppt/presentation.xml")?;
    let relationships = package.relationships(&main)?;
    let bytes = package.required(&main)?;
    let mut order = Vec::new();
    let mut reader = xml(&bytes);
    loop {
        match next(&mut reader, &main)? {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == b"sldId" => {
                if let Some(target) = attribute(&e, b"id", true)
                    .and_then(|id| relationships.get(&id))
                    .map(|relationship| relationship.target.clone())
                {
                    order.push(target);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let truncated_slides = order.len() > MAX_SLIDES;
    let mut slides = Vec::new();
    let mut written = 0usize;
    for (index, part) in order.into_iter().take(MAX_SLIDES).enumerate() {
        let Some(bytes) = package.part(&part)? else {
            continue;
        };
        let slide = slide(&bytes, &part, index as u32 + 1)?;
        written += slide.title.as_ref().map_or(0, String::len)
            + slide.paragraphs.iter().map(String::len).sum::<usize>();
        slides.push(slide);
        if written >= MAX_TEXT_BYTES {
            return Ok((FilePreview::Slides { slides }, true));
        }
    }
    Ok((FilePreview::Slides { slides }, truncated_slides))
}

struct Shape {
    title: bool,
    paragraphs: Vec<String>,
}

fn slide(bytes: &[u8], part: &str, number: u32) -> Result<PreviewSlide, WorkspaceError> {
    let mut title: Option<String> = None;
    let mut paragraphs = Vec::new();
    let mut shape: Option<Shape> = None;
    let mut paragraph: Option<String> = None;
    let mut text_depth = 0usize;
    let mut fallback = Fallback(0);
    let mut reader = xml(bytes);
    loop {
        let event = next(&mut reader, part)?;
        if matches!(event, Event::Eof) {
            break;
        }
        if fallback.skips(&event) {
            continue;
        }
        match &event {
            Event::Start(e) => match e.local_name().as_ref() {
                b"sp" => {
                    shape = Some(Shape {
                        title: false,
                        paragraphs: Vec::new(),
                    })
                }
                b"p" => paragraph = Some(String::new()),
                b"t" => text_depth += 1,
                b"ph" => mark_title(&mut shape, e),
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"br" => {
                    if let Some(paragraph) = paragraph.as_mut() {
                        paragraph.push('\n');
                    }
                }
                b"ph" => mark_title(&mut shape, e),
                _ => {}
            },
            Event::End(e) => match e.local_name().as_ref() {
                b"t" => text_depth = text_depth.saturating_sub(1),
                b"p" => {
                    let text = paragraph.take().unwrap_or_default().trim().to_owned();
                    if text.is_empty() {
                        continue;
                    }
                    match shape.as_mut() {
                        Some(shape) => shape.paragraphs.push(text),
                        None => paragraphs.push(text),
                    }
                }
                b"sp" => {
                    if let Some(shape) = shape.take() {
                        if shape.title && title.is_none() && !shape.paragraphs.is_empty() {
                            title = Some(shape.paragraphs.join(" "));
                        } else {
                            paragraphs.extend(shape.paragraphs);
                        }
                    }
                }
                _ => {}
            },
            other if text_depth > 0 => {
                if let (Some(text), Some(paragraph)) = (characters(other), paragraph.as_mut())
                    && paragraph.len() < MAX_TEXT_BYTES
                {
                    paragraph.push_str(&text);
                }
            }
            _ => {}
        }
    }
    Ok(PreviewSlide {
        number,
        title,
        paragraphs,
    })
}

fn mark_title(shape: &mut Option<Shape>, element: &BytesStart) {
    if let Some(shape) = shape.as_mut()
        && matches!(
            attribute(element, b"type", false).as_deref(),
            Some("title" | "ctrTitle")
        )
    {
        shape.title = true;
    }
}

#[cfg(test)]
mod tests;
