//! Lossless, comment-preserving TOML operations for Grok Build's `config.toml`,
//! backed by `toml` (full TOML 1.1 parse & semantic verification), `toml_parser`
//! (exact source spans), and `toml_writer` (spec-compliant key/string escaping).

use std::fs;
use std::path::Path;

use toml_parser::decoder::Encoding;
use toml_parser::parser::{EventKind, parse_document};
use toml_parser::{Source, Span};
use toml_writer::{ToTomlKey as _, ToTomlValue as _, TomlStringBuilder};

/// Read a Grok `config.toml` or `trusted_folders.toml` safely, refusing symlinks
/// and other redirecting objects so we never follow or silently replace a link.
pub(crate) fn read_config_file(path: &Path, max_bytes: u64) -> Result<Option<String>, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Could not inspect {}: {error}", path.display())),
    };
    if crate::path_guard::is_redirect(&meta) {
        return Err(format!(
            "{} is a link and was not read or changed.",
            path.display()
        ));
    }
    if !meta.is_file() {
        return Err(format!("{} is not a regular file.", path.display()));
    }
    if meta.len() > max_bytes {
        return Err(format!(
            "{} exceeds the {} byte config limit.",
            path.display(),
            max_bytes
        ));
    }
    fs::read_to_string(path)
        .map(Some)
        .map_err(|error| format!("{} could not be read: {error}", path.display()))
}

/// Validate `candidate` as full TOML, verify it against `verify`, atomically
/// write it if changed (refusing symlinks), and read back from disk to verify.
pub(crate) fn write_verified_config<F>(
    path: &Path,
    original: &str,
    candidate: &str,
    max_bytes: u64,
    verify: F,
) -> Result<toml::Table, String>
where
    F: Fn(&toml::Table) -> Result<(), String>,
{
    if candidate.len() as u64 > max_bytes {
        return Err(format!(
            "{} would exceed the {} byte config limit, so nothing was written.",
            path.display(),
            max_bytes
        ));
    }
    let candidate_table = parse_table(candidate).map_err(|error| {
        format!(
            "{} would not be valid TOML after editing, so nothing was written: {error}",
            path.display()
        )
    })?;
    verify(&candidate_table)?;

    if candidate != original {
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("Could not inspect {}: {error}", path.display()));
            }
            Ok(meta) if crate::path_guard::is_redirect(&meta) => {
                return Err(format!("{} is a link and was not changed.", path.display()));
            }
            Ok(meta) if !meta.is_file() => {
                return Err(format!("{} is not a regular file.", path.display()));
            }
            Ok(_) => {}
        }
        crate::claude_settings::replace_file(path, candidate.as_bytes())
            .map_err(|error| format!("{} could not be written: {error}", path.display()))?;
    }

    let disk_text = read_config_file(path, max_bytes)?.unwrap_or_default();
    let disk_table = parse_table(&disk_text).map_err(|error| {
        format!(
            "{} could not be parsed after writing: {error}",
            path.display()
        )
    })?;
    verify(&disk_table)?;
    Ok(disk_table)
}

pub(crate) fn parse_table(text: &str) -> Result<toml::Table, String> {
    if text.trim().is_empty() {
        return Ok(toml::Table::new());
    }
    toml::from_str::<toml::Table>(text).map_err(|error| error.to_string())
}

pub(crate) fn get_path<'a>(table: &'a toml::Table, path: &[&str]) -> Option<&'a toml::Value> {
    let (first, rest) = path.split_first()?;
    let mut current = table.get(*first)?;
    for segment in rest {
        current = current.as_table()?.get(*segment)?;
    }
    Some(current)
}

pub(crate) fn format_key_segment(segment: &str) -> String {
    segment.to_toml_key()
}

pub(crate) fn format_dotted_key(segments: &[&str]) -> String {
    segments
        .iter()
        .map(|segment| format_key_segment(segment))
        .collect::<Vec<_>>()
        .join(".")
}

pub(crate) fn format_basic_string(value: &str) -> Result<String, String> {
    if value.chars().any(|ch| ch.is_control() && ch != '\t') {
        return Err("TOML string value contains unsupported control characters.".to_owned());
    }
    Ok(TomlStringBuilder::new(value).as_basic().to_toml_value())
}

pub(crate) fn detect_newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

pub(crate) fn line_start_of(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map_or(0, |idx| idx + 1)
}

pub(crate) fn next_line_end(text: &str, pos: usize) -> usize {
    if pos >= text.len() {
        return text.len();
    }
    text[pos..]
        .find('\n')
        .map_or(text.len(), |rel| pos + rel + 1)
}

pub(crate) fn strip_line_ending(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(line)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SectionKind {
    Root,
    StdTable,
    ArrayTable,
}

#[derive(Clone, Debug)]
pub(crate) struct Section {
    pub(crate) kind: SectionKind,
    pub(crate) path: Vec<String>,
    pub(crate) header_start: usize,
    pub(crate) header_end: usize,
    pub(crate) body_end: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct ArrayElem {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) comma_pos: Option<usize>,
}

#[derive(Clone, Debug)]
pub(crate) struct ArraySpan {
    pub(crate) open_bracket: usize,
    pub(crate) close_bracket: usize,
    pub(crate) elements: Vec<ArrayElem>,
}

#[derive(Clone, Debug)]
pub(crate) enum ValueKind {
    Scalar { multiline: bool },
    InlineTable,
    Array(ArraySpan),
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) section_idx: usize,
    pub(crate) full_path: Vec<String>,
    pub(crate) stmt_start: usize,
    pub(crate) stmt_end: usize,
    pub(crate) value_start: usize,
    pub(crate) value_end: usize,
    pub(crate) kind: ValueKind,
}

#[derive(Clone, Debug)]
pub(crate) struct DocIndex {
    pub(crate) sections: Vec<Section>,
    pub(crate) entries: Vec<Entry>,
}

enum HeaderMode {
    Std(Span),
    Array(Span),
}

#[derive(Clone, Copy)]
enum NestedVal {
    Array(usize),
    InlineTable(usize),
}

impl DocIndex {
    /// Parse a valid TOML document into lossless section and entry spans.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let _ = parse_table(text)?;
        let source = Source::new(text);
        let tokens: Vec<_> = source.lex().collect();
        let mut events = Vec::new();
        let mut parse_errors = Vec::new();
        parse_document(&tokens, &mut events, &mut parse_errors);
        if let Some(first) = parse_errors.first() {
            return Err(first.description().to_owned());
        }

        let mut sections = vec![Section {
            kind: SectionKind::Root,
            path: Vec::new(),
            header_start: 0,
            header_end: 0,
            body_end: text.len(),
        }];
        let mut entries = Vec::new();

        let mut header_mode: Option<HeaderMode> = None;
        let mut header_keys: Vec<String> = Vec::new();
        let mut pending_key: Vec<String> = Vec::new();
        let mut first_key_start: Option<usize> = None;
        let mut expecting_value = false;

        let mut array_depth = 0usize;
        let mut inline_depth = 0usize;
        let mut active_array: Option<ArraySpan> = None;
        let mut active_inline_start: Option<usize> = None;
        let mut nested_elem: Option<NestedVal> = None;

        for event in &events {
            match event.kind() {
                EventKind::StdTableOpen => {
                    header_mode = Some(HeaderMode::Std(event.span()));
                    header_keys.clear();
                    pending_key.clear();
                    first_key_start = None;
                    expecting_value = false;
                }
                EventKind::ArrayTableOpen => {
                    header_mode = Some(HeaderMode::Array(event.span()));
                    header_keys.clear();
                    pending_key.clear();
                    first_key_start = None;
                    expecting_value = false;
                }
                EventKind::StdTableClose => {
                    if let Some(HeaderMode::Std(open_span)) = header_mode.take() {
                        sections.push(Section {
                            kind: SectionKind::StdTable,
                            path: std::mem::take(&mut header_keys),
                            header_start: line_start_of(text, open_span.start()),
                            header_end: next_line_end(text, event.span().end()),
                            body_end: text.len(),
                        });
                    }
                }
                EventKind::ArrayTableClose => {
                    if let Some(HeaderMode::Array(open_span)) = header_mode.take() {
                        sections.push(Section {
                            kind: SectionKind::ArrayTable,
                            path: std::mem::take(&mut header_keys),
                            header_start: line_start_of(text, open_span.start()),
                            header_end: next_line_end(text, event.span().end()),
                            body_end: text.len(),
                        });
                    }
                }
                EventKind::SimpleKey => {
                    let mut decoded = String::new();
                    if let Some(raw) = source.get(event) {
                        raw.decode_key(&mut decoded, &mut ());
                    }
                    if header_mode.is_some() {
                        header_keys.push(decoded);
                    } else if array_depth == 0 && inline_depth == 0 {
                        if first_key_start.is_none() {
                            first_key_start = Some(event.span().start());
                        }
                        pending_key.push(decoded);
                    }
                }
                EventKind::KeyValSep => {
                    if header_mode.is_none() && array_depth == 0 && inline_depth == 0 {
                        expecting_value = true;
                    }
                }
                EventKind::Scalar => {
                    if expecting_value && array_depth == 0 && inline_depth == 0 {
                        expecting_value = false;
                        let section_idx = sections.len() - 1;
                        let key_start = first_key_start.take().unwrap_or(event.span().start());
                        let rel = std::mem::take(&mut pending_key);
                        let full_path = join_section_key(&sections[section_idx], rel);
                        let multiline = matches!(
                            event.encoding(),
                            Some(Encoding::MlBasicString | Encoding::MlLiteralString)
                        );
                        let val_start = event.span().start();
                        let val_end = event.span().end();
                        entries.push(Entry {
                            section_idx,
                            full_path,
                            stmt_start: line_start_of(text, key_start),
                            stmt_end: next_line_end(text, val_end),
                            value_start: val_start,
                            value_end: val_end,
                            kind: ValueKind::Scalar { multiline },
                        });
                    } else if array_depth == 1
                        && inline_depth == 0
                        && let Some(arr) = active_array.as_mut()
                    {
                        arr.elements.push(ArrayElem {
                            start: event.span().start(),
                            end: event.span().end(),
                            comma_pos: None,
                        });
                    }
                }
                EventKind::InlineTableOpen => {
                    if expecting_value && array_depth == 0 && inline_depth == 0 {
                        expecting_value = false;
                        inline_depth = 1;
                        active_inline_start = Some(event.span().start());
                    } else {
                        if array_depth == 1 && inline_depth == 0 && nested_elem.is_none() {
                            nested_elem = Some(NestedVal::InlineTable(event.span().start()));
                        }
                        inline_depth += 1;
                    }
                }
                EventKind::InlineTableClose => {
                    inline_depth = inline_depth.saturating_sub(1);
                    if inline_depth == 0 && array_depth == 0 {
                        if let Some(val_start) = active_inline_start.take() {
                            let section_idx = sections.len() - 1;
                            let key_start = first_key_start.take().unwrap_or(val_start);
                            let rel = std::mem::take(&mut pending_key);
                            let full_path = join_section_key(&sections[section_idx], rel);
                            let val_end = event.span().end();
                            entries.push(Entry {
                                section_idx,
                                full_path,
                                stmt_start: line_start_of(text, key_start),
                                stmt_end: next_line_end(text, val_end),
                                value_start: val_start,
                                value_end: val_end,
                                kind: ValueKind::InlineTable,
                            });
                        }
                    } else if array_depth == 1
                        && inline_depth == 0
                        && let Some(NestedVal::InlineTable(start)) = nested_elem.take()
                        && let Some(arr) = active_array.as_mut()
                    {
                        arr.elements.push(ArrayElem {
                            start,
                            end: event.span().end(),
                            comma_pos: None,
                        });
                    }
                }
                EventKind::ArrayOpen => {
                    if expecting_value && array_depth == 0 && inline_depth == 0 {
                        expecting_value = false;
                        array_depth = 1;
                        active_array = Some(ArraySpan {
                            open_bracket: event.span().start(),
                            close_bracket: event.span().end(),
                            elements: Vec::new(),
                        });
                    } else {
                        if array_depth == 1 && inline_depth == 0 && nested_elem.is_none() {
                            nested_elem = Some(NestedVal::Array(event.span().start()));
                        }
                        array_depth += 1;
                    }
                }
                EventKind::ArrayClose => {
                    array_depth = array_depth.saturating_sub(1);
                    if array_depth == 0 && inline_depth == 0 {
                        if let Some(mut arr) = active_array.take() {
                            arr.close_bracket = event.span().start();
                            let section_idx = sections.len() - 1;
                            let key_start = first_key_start.take().unwrap_or(arr.open_bracket);
                            let rel = std::mem::take(&mut pending_key);
                            let full_path = join_section_key(&sections[section_idx], rel);
                            let val_start = arr.open_bracket;
                            let val_end = event.span().end();
                            entries.push(Entry {
                                section_idx,
                                full_path,
                                stmt_start: line_start_of(text, key_start),
                                stmt_end: next_line_end(text, val_end),
                                value_start: val_start,
                                value_end: val_end,
                                kind: ValueKind::Array(arr),
                            });
                        }
                    } else if array_depth == 1
                        && inline_depth == 0
                        && let Some(NestedVal::Array(start)) = nested_elem.take()
                        && let Some(arr) = active_array.as_mut()
                    {
                        arr.elements.push(ArrayElem {
                            start,
                            end: event.span().end(),
                            comma_pos: None,
                        });
                    }
                }
                EventKind::ValueSep => {
                    if array_depth == 1
                        && inline_depth == 0
                        && let Some(arr) = active_array.as_mut()
                        && let Some(last) = arr.elements.last_mut()
                        && last.comma_pos.is_none()
                    {
                        last.comma_pos = Some(event.span().start());
                    }
                }
                _ => {}
            }
        }

        for idx in 0..sections.len().saturating_sub(1) {
            sections[idx].body_end = sections[idx + 1].header_start;
        }
        if let Some(last) = sections.last_mut() {
            last.body_end = text.len();
        }

        Ok(Self { sections, entries })
    }

    /// Entries in `Root` or `StdTable` sections (never `[[array.table]]`).
    fn table_entries(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| self.sections[entry.section_idx].kind != SectionKind::ArrayTable)
    }

    fn find_entry(&self, target: &[&str]) -> Option<&Entry> {
        self.table_entries()
            .rfind(|entry| path_eq(&entry.full_path, target))
    }

    fn check_parent_available(&self, target: &[&str]) -> Result<(), String> {
        for len in 1..target.len() {
            let prefix = &target[..len];
            if let Some(blocking) = self.find_entry(prefix) {
                if matches!(blocking.kind, ValueKind::InlineTable) {
                    return Err(format!(
                        "{} is inside an inline table. Synchord left the file unchanged.",
                        target.join(".")
                    ));
                }
                return Err(format!(
                    "{} is not a table. Synchord left the file unchanged.",
                    prefix.join(".")
                ));
            }
            if self
                .sections
                .iter()
                .any(|sec| sec.kind == SectionKind::ArrayTable && path_eq(&sec.path, prefix))
            {
                return Err(format!(
                    "{} is an array of tables. Synchord left the file unchanged.",
                    prefix.join(".")
                ));
            }
        }
        Ok(())
    }
}

fn join_section_key(section: &Section, rel: Vec<String>) -> Vec<String> {
    if section.kind == SectionKind::ArrayTable {
        rel
    } else {
        let mut full = section.path.clone();
        full.extend(rel);
        full
    }
}

fn path_eq(a: &[String], b: &[&str]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x == y)
}

fn path_starts_with(a: &[String], prefix: &[&str]) -> bool {
    a.len() >= prefix.len() && a[..prefix.len()].iter().zip(prefix).all(|(x, y)| x == y)
}

/// Set or replace a scalar key `target` (`["features", "feedback"]`, etc.) while
/// preserving existing comments, order, dotted-key tables, and line endings.
pub(crate) fn set_scalar(
    text: &str,
    target: &[&str],
    formatted_val: &str,
) -> Result<String, String> {
    if target.is_empty() {
        return Err("Empty TOML key.".to_owned());
    }
    let doc = DocIndex::parse(text)?;
    doc.check_parent_available(target)?;

    if let Some(entry) = doc.find_entry(target) {
        match entry.kind {
            ValueKind::InlineTable | ValueKind::Array(_) => {
                return Err(format!(
                    "{} is inside an inline table. Synchord left the file unchanged.",
                    target.join(".")
                ));
            }
            ValueKind::Scalar { multiline: true } => {
                return Err(format!(
                    "{} is a multiline value. Synchord left the file unchanged.",
                    target.join(".")
                ));
            }
            ValueKind::Scalar { multiline: false } => {
                let mut out = String::with_capacity(text.len() + formatted_val.len());
                out.push_str(&text[..entry.value_start]);
                out.push_str(formatted_val);
                out.push_str(&text[entry.value_end..]);
                return Ok(out);
            }
        }
    }

    insert_statement(text, &doc, target, formatted_val)
}

/// Remove a key `target` if present in `Root` or a `StdTable`.
pub(crate) fn remove_key(text: &str, target: &[&str]) -> Result<String, String> {
    let doc = DocIndex::parse(text)?;
    doc.check_parent_available(target)?;
    let Some(entry) = doc.find_entry(target) else {
        return Ok(text.to_owned());
    };
    if matches!(entry.kind, ValueKind::InlineTable | ValueKind::Array(_)) {
        return Err(format!(
            "{} is inside an inline table. Synchord left the file unchanged.",
            target.join(".")
        ));
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..entry.stmt_start]);
    out.push_str(&text[entry.stmt_end..]);
    Ok(out)
}

pub(crate) enum ArrayEditError {
    NotArray,
    Message(String),
}

impl From<String> for ArrayEditError {
    fn from(value: String) -> Self {
        Self::Message(value)
    }
}

/// Append pre-formatted TOML items to `section.key`, creating the array (and
/// `[section]` or dotted key if needed) while keeping comments and adding any
/// missing trailing comma in multi-line arrays.
pub(crate) fn append_array_items(
    text: &str,
    section: &[&str],
    key: &str,
    rendered_items: &[String],
    prefer_multiline_new: bool,
) -> Result<String, ArrayEditError> {
    if rendered_items.is_empty() {
        return Ok(text.to_owned());
    }
    let newline = detect_newline(text);
    let doc = DocIndex::parse(text)?;
    let mut target: Vec<&str> = section.to_vec();
    target.push(key);
    doc.check_parent_available(&target)?;

    if let Some(entry) = doc.find_entry(&target) {
        let ValueKind::Array(arr) = &entry.kind else {
            return Err(ArrayEditError::NotArray);
        };
        let interior = &text[arr.open_bracket + 1..arr.close_bracket];
        if !interior.contains('\n') {
            let mut out = String::with_capacity(text.len() + 64);
            let joined = rendered_items.join(", ");
            if let Some(last) = arr.elements.last() {
                let tail = &text[last.end..arr.close_bracket];
                out.push_str(&text[..arr.close_bracket]);
                if last.comma_pos.is_some() {
                    if !tail.ends_with(' ') && !tail.ends_with('\t') {
                        out.push(' ');
                    }
                    out.push_str(&joined);
                } else {
                    out.push_str(", ");
                    out.push_str(&joined);
                }
                out.push_str(&text[arr.close_bracket..]);
            } else {
                out.push_str(&text[..arr.open_bracket + 1]);
                out.push_str(&joined);
                out.push_str(&text[arr.close_bracket..]);
            }
            return Ok(out);
        }

        // Multi-line array: keep existing items and comments intact, and add a
        // trailing comma to the previous last element if it omitted one.
        let indent = arr
            .elements
            .last()
            .map(|last| {
                let ls = line_start_of(text, last.start);
                let prefix = &text[ls..last.start];
                if !prefix.is_empty() && prefix.chars().all(|c| c == ' ' || c == '\t') {
                    prefix.to_owned()
                } else {
                    "  ".to_owned()
                }
            })
            .unwrap_or_else(|| "  ".to_owned());
        let close_line_start = line_start_of(text, arr.close_bracket);
        let close_prefix = &text[close_line_start..arr.close_bracket];
        let close_on_own_line = close_line_start > arr.open_bracket
            && close_prefix.chars().all(|c| c == ' ' || c == '\t');

        let mut working = text.to_owned();
        let mut insert_at = if close_on_own_line {
            close_line_start
        } else {
            arr.close_bracket
        };
        if let Some(last) = arr.elements.last()
            && last.comma_pos.is_none()
        {
            working.insert(last.end, ',');
            insert_at += 1;
        }
        let mut block = String::new();
        if !close_on_own_line {
            block.push_str(newline);
        }
        for item in rendered_items {
            block.push_str(&indent);
            block.push_str(item);
            block.push(',');
            block.push_str(newline);
        }
        working.insert_str(insert_at, &block);
        return Ok(working);
    }

    let formatted_array = if prefer_multiline_new {
        let mut out = format!("[{newline}");
        for item in rendered_items {
            out.push_str("  ");
            out.push_str(item);
            out.push(',');
            out.push_str(newline);
        }
        out.push(']');
        out
    } else {
        format!("[{}]", rendered_items.join(", "))
    };
    insert_statement(text, &doc, &target, &formatted_array).map_err(ArrayEditError::Message)
}

/// Remove element `elem_index` from `section.key`, optionally dropping an
/// empty `[section]` header if no other keys or comments remain inside it.
pub(crate) fn remove_array_element(
    text: &str,
    section: &[&str],
    key: &str,
    elem_index: usize,
    drop_empty_section: bool,
) -> Result<String, String> {
    let doc = DocIndex::parse(text)?;
    let mut target: Vec<&str> = section.to_vec();
    target.push(key);
    let entry = doc
        .find_entry(&target)
        .ok_or_else(|| format!("{} was not found.", target.join(".")))?;
    let ValueKind::Array(arr) = &entry.kind else {
        return Err(format!("{} is not an array.", target.join(".")));
    };
    let item = arr
        .elements
        .get(elem_index)
        .ok_or_else(|| format!("{} element {elem_index} was not found.", target.join(".")))?;

    let interior = &text[arr.open_bracket + 1..arr.close_bracket];
    if arr.elements.len() == 1 && !has_comment_outside_strings(interior) {
        let mut without_stmt = String::with_capacity(text.len());
        without_stmt.push_str(&text[..entry.stmt_start]);
        without_stmt.push_str(&text[entry.stmt_end..]);
        if drop_empty_section {
            return Ok(drop_empty_std_section(&without_stmt, section));
        }
        return Ok(without_stmt);
    }

    let line_start = line_start_of(text, item.start);
    let line_end = next_line_end(text, item.end);
    if line_start > arr.open_bracket && line_end <= arr.close_bracket + 1 {
        let before_on_line = &text[line_start..item.start];
        let after_line_body = strip_line_ending(&text[item.end..line_end]);
        let after_clean = strip_inline_comment(after_line_body).trim();
        if before_on_line.chars().all(|c| c == ' ' || c == '\t')
            && (after_clean.is_empty() || after_clean == ",")
        {
            let mut out = String::with_capacity(text.len());
            out.push_str(&text[..line_start]);
            out.push_str(&text[line_end..]);
            return Ok(out);
        }
    }

    let (cut_start, cut_end) = if elem_index + 1 < arr.elements.len() {
        (item.start, arr.elements[elem_index + 1].start)
    } else if elem_index > 0 {
        (arr.elements[elem_index - 1].end, item.end)
    } else {
        (item.start, item.end)
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..cut_start]);
    out.push_str(&text[cut_end..]);
    Ok(out)
}

/// Append a pre-formatted `[table]` or `[[array.table]]` block at the end of
/// the document with clean newline spacing.
pub(crate) fn append_section_block(text: &str, block: &str) -> String {
    let newline = detect_newline(text);
    let mut out = text.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(newline);
    }
    if !out.is_empty() {
        let last_start = line_start_of(&out, out.len().saturating_sub(1));
        if !out[last_start..].trim().is_empty() {
            out.push_str(newline);
        }
    }
    out.push_str(block);
    out
}

fn insert_statement(
    text: &str,
    doc: &DocIndex,
    target: &[&str],
    formatted_val: &str,
) -> Result<String, String> {
    let newline = detect_newline(text);
    if target.len() == 1 {
        let root = &doc.sections[0];
        let stmt = format!(
            "{} = {formatted_val}{newline}",
            format_key_segment(target[0])
        );
        return Ok(insert_into_section_span(
            text,
            root.header_end,
            root.body_end,
            None,
            &stmt,
            newline,
        ));
    }

    let parent = &target[..target.len() - 1];
    let leaf = target[target.len() - 1];

    // 1. Exact `[parent]` standard table exists.
    if let Some(sec) = doc
        .sections
        .iter()
        .find(|sec| sec.kind == SectionKind::StdTable && path_eq(&sec.path, parent))
    {
        let stmt = format!("{} = {formatted_val}{newline}", format_key_segment(leaf));
        return Ok(insert_into_section_span(
            text,
            sec.header_end,
            sec.body_end,
            None,
            &stmt,
            newline,
        ));
    }

    // 2. `parent` was already created implicitly via dotted keys inside `Root`
    //    or another `StdTable` section: stay in that section with dotted syntax
    //    so we never redeclare the table with `[parent]`.
    if let Some(last_dotted) = doc
        .table_entries()
        .filter(|entry| {
            let sec = &doc.sections[entry.section_idx];
            sec.path.len() < parent.len() && path_starts_with(&entry.full_path, parent)
        })
        .max_by_key(|entry| entry.stmt_end)
    {
        let sec = &doc.sections[last_dotted.section_idx];
        let rel = &target[sec.path.len()..];
        let stmt = format!("{} = {formatted_val}{newline}", format_dotted_key(rel));
        return Ok(insert_into_section_span(
            text,
            sec.header_end,
            sec.body_end,
            Some(last_dotted.stmt_end),
            &stmt,
            newline,
        ));
    }

    // 3. No `[parent]` and no `parent.*` dotted keys exist anywhere: append a
    //    new `[parent]` header at EOF.
    let block = format!(
        "[{}]{newline}{} = {formatted_val}{newline}",
        format_dotted_key(parent),
        format_key_segment(leaf),
    );
    Ok(append_section_block(text, &block))
}

fn insert_into_section_span(
    text: &str,
    span_start: usize,
    span_end: usize,
    after_stmt_end: Option<usize>,
    stmt: &str,
    newline: &str,
) -> String {
    let insert_at = if let Some(at) = after_stmt_end {
        at
    } else {
        let mut after = span_start;
        let mut cursor = span_start;
        while cursor < span_end {
            let next = next_line_end(text, cursor);
            if !strip_line_ending(&text[cursor..next]).trim().is_empty() {
                after = next;
            }
            cursor = next;
        }
        after
    };
    let mut out = String::with_capacity(text.len() + stmt.len() + 2);
    out.push_str(&text[..insert_at]);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(newline);
    }
    out.push_str(stmt);
    out.push_str(&text[insert_at..]);
    out
}

fn drop_empty_std_section(text: &str, section_path: &[&str]) -> String {
    let Ok(doc) = DocIndex::parse(text) else {
        return text.to_owned();
    };
    let Some(sec_idx) = doc
        .sections
        .iter()
        .position(|sec| sec.kind == SectionKind::StdTable && path_eq(&sec.path, section_path))
    else {
        return text.to_owned();
    };
    if doc.entries.iter().any(|entry| entry.section_idx == sec_idx) {
        return text.to_owned();
    }
    let sec = &doc.sections[sec_idx];
    let header_line = strip_line_ending(&text[sec.header_start..sec.header_end]);
    let body_between = &text[sec.header_end..sec.body_end];
    if has_comment_outside_strings(header_line)
        || has_comment_outside_strings(body_between)
        || !body_between.trim().is_empty()
    {
        return text.to_owned();
    }
    let mut cut_start = sec.header_start;
    if cut_start > 0 {
        let prev_start = line_start_of(text, cut_start - 1);
        if text[prev_start..cut_start].trim().is_empty() {
            cut_start = prev_start;
        }
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..cut_start]);
    out.push_str(&text[sec.body_end..]);
    out
}

fn has_comment_outside_strings(slice: &str) -> bool {
    strip_inline_comment(slice).len() != slice.len()
}

fn strip_inline_comment(body: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in body.char_indices() {
        if let Some(open) = quote {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' && open == '"' {
                escaped = true;
                continue;
            }
            if ch == open {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '#' => return &body[..index],
            _ => {}
        }
    }
    body
}
