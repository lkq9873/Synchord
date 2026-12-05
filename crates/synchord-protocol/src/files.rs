use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{RelPath, SessionId};

/// A bounded read-only look at a workspace document: `workspace.previewFile`.
///
/// A PDF comes back whole for the desktop's own viewer to draw. A Word, Excel
/// or PowerPoint file (Office Open XML) is read for what it records --
/// paragraphs and tables, each cell's stored value (a formula's last result),
/// each slide's text. Nothing in a file runs: no macro, formula, external link
/// or embedded object is evaluated or followed, and nothing is written.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewWorkspaceFileParams {
    pub session_id: SessionId,
    pub path: RelPath,
    /// A workbook's worksheet by name; absent reads its first visible one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sheet: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewWorkspaceFileResponse {
    pub path: RelPath,
    #[ts(type = "number")]
    pub byte_len: u64,
    /// The file's revision as `workspace.inspectPaths` reports it, so a
    /// reader can tell the preview has gone stale and ask again.
    pub revision: String,
    pub preview: FilePreview,
    /// The file holds more than this answer shows: rows, columns, blocks,
    /// slides or text past the service's caps.
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(tag = "kind", rename_all = "snake_case")]
pub enum FilePreview {
    /// The PDF's own bytes, at most 10 MiB.
    Pdf { data_base64: String },
    /// A Word document's body, paragraphs and tables in order.
    Document { blocks: Vec<DocumentBlock> },
    /// A workbook's worksheet names, in its order, and one worksheet.
    Workbook {
        sheets: Vec<String>,
        sheet: PreviewSheet,
    },
    /// A presentation's slides in its order, each with its text.
    Slides { slides: Vec<PreviewSlide> },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum DocumentBlock {
    Paragraph {
        text: String,
        /// 1 for a title or a first-level heading, down to 6.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        heading: Option<u8>,
        /// An item of a bulleted or numbered list; its number is not worked out.
        #[serde(default, skip_serializing_if = "is_false")]
        list_item: bool,
    },
    /// A table's rows of cell text; a table inside a cell is that cell's text.
    Table { rows: Vec<Vec<String>> },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSheet {
    pub name: String,
    /// Rows from the first, each holding cells from column A; a cell with
    /// nothing in it is empty text. At most 200 rows of 32 cells.
    pub rows: Vec<Vec<String>>,
    /// The worksheet's extent, counting rows and columns past the caps.
    #[ts(type = "number")]
    pub row_count: u64,
    #[ts(type = "number")]
    pub column_count: u32,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSlide {
    #[ts(type = "number")]
    pub number: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    pub paragraphs: Vec<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}
