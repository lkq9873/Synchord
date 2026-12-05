use std::io::Write;

use zip::write::SimpleFileOptions;

use super::*;

fn package(dir: &Path, name: &str, parts: &[(&str, &str)]) {
    let mut writer = zip::ZipWriter::new(File::create(dir.join(name)).unwrap());
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (part, content) in parts {
        writer.start_file(*part, options).unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
}

fn preview(
    dir: &Path,
    name: &str,
    sheet: Option<&str>,
) -> Result<PreviewWorkspaceFileResponse, WorkspaceError> {
    preview_sync(dir, RelPath::new(name).unwrap(), sheet.map(str::to_owned))
}

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="MAIN"/>
</Relationships>"#;

fn root_rels(main: &str) -> String {
    ROOT_RELS.replace("MAIN", main)
}

#[test]
fn a_pdf_goes_whole_and_anything_else_named_pdf_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.pdf"), b"\n%PDF-1.4\n%%EOF\n").unwrap();
    let answer = preview(dir.path(), "a.pdf", None).unwrap();
    let FilePreview::Pdf { data_base64 } = answer.preview else {
        panic!("not a PDF preview");
    };
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(data_base64)
            .unwrap(),
        b"\n%PDF-1.4\n%%EOF\n"
    );
    assert!(!answer.revision.is_empty());

    std::fs::write(dir.path().join("fake.pdf"), b"plain words").unwrap();
    let refused = preview(dir.path(), "fake.pdf", None)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("does not begin as a PDF"), "{refused}");

    let large = File::create(dir.path().join("large.pdf")).unwrap();
    large.set_len(MAX_PDF_BYTES + 1).unwrap();
    let refused = preview(dir.path(), "large.pdf", None)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("10 MiB"), "{refused}");

    let refused = preview(dir.path(), "notes.txt", None)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("PDF, Word, Excel and PowerPoint"),
        "{refused}"
    );
}

#[test]
fn a_word_document_reads_as_headings_paragraphs_lists_and_tables() {
    let dir = tempfile::tempdir().unwrap();
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
    // A Chinese Word names its heading style "1"; the name says what it is.
    let styles = r#"<w:styles xmlns:w="w">
<w:style w:type="paragraph" w:styleId="1"><w:name w:val="heading 1"/></w:style>
<w:style w:type="paragraph" w:styleId="Mine"><w:name w:val="My heading"/><w:basedOn w:val="1"/></w:style>
<w:style w:type="paragraph" w:styleId="Body"><w:name w:val="Normal"/></w:style>
</w:styles>"#;
    let document = r#"<w:document xmlns:w="w" xmlns:mc="mc"><w:body>
<w:p><w:pPr><w:pStyle w:val="1"/><w:pPrChange><w:pPr><w:pStyle w:val="Body"/></w:pPr></w:pPrChange></w:pPr><w:r><w:t>概要 &amp; scope</w:t></w:r></w:p>
<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs></w:pPr><w:r><w:t xml:space="preserve">one </w:t><w:tab/><w:t>two</w:t><w:br/><w:t>&#x4E09;</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Mine"/></w:pPr><w:r><w:t>Based on a heading</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>an item</w:t></w:r></w:p>
<w:p><w:r><mc:AlternateContent><mc:Choice><w:drawing><w:txbxContent><w:p><w:r><w:t>boxed</w:t></w:r></w:p></w:txbxContent></w:drawing></mc:Choice><mc:Fallback><w:pict><w:txbxContent><w:p><w:r><w:t>boxed</w:t></w:r></w:p></w:txbxContent></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>
<w:p><w:moveFrom><w:r><w:t>moved away</w:t></w:r></w:moveFrom><w:r><w:delText>deleted</w:delText><w:instrText>PAGE</w:instrText><w:t>kept</w:t></w:r></w:p>
<w:p/>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p><w:p><w:r><w:t>more</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:tbl><w:tr><w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>y</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;
    package(
        dir.path(),
        "report.docx",
        &[
            ("_rels/.rels", &root_rels("word/document.xml")),
            ("word/_rels/document.xml.rels", rels),
            ("word/styles.xml", styles),
            ("word/document.xml", document),
        ],
    );
    let answer = preview(dir.path(), "report.docx", None).unwrap();
    let FilePreview::Document { blocks } = answer.preview else {
        panic!("not a document preview");
    };
    let paragraph = |text: &str, heading: Option<u8>, list_item: bool| DocumentBlock::Paragraph {
        text: text.into(),
        heading,
        list_item,
    };
    assert_eq!(
        blocks,
        vec![
            paragraph("概要 & scope", Some(1), false),
            paragraph("one \ttwo\n三", None, false),
            paragraph("Based on a heading", Some(1), false),
            paragraph("an item", None, true),
            paragraph("boxed", None, false),
            paragraph("kept", None, false),
            DocumentBlock::Table {
                rows: vec![
                    vec!["A1".into(), "B1\nmore".into()],
                    vec!["x | y".into(), String::new()],
                ]
            },
        ]
    );
    assert!(!answer.truncated);
}

const WORKBOOK_RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="/xl/worksheets/sheet2.xml"/>
<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet3.xml"/>
<Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>
<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
<Relationship Id="rId6" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet" Target="chartsheets/sheet1.xml"/>
<Relationship Id="rId7" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/" TargetMode="External"/>
</Relationships>"#;

fn workbook(dir: &Path, long: &str) {
    let workbook = r#"<workbook xmlns:r="r"><workbookPr/><sheets>
<sheet name="数据" sheetId="1" r:id="rId1"/>
<sheet name="Long" sheetId="2" r:id="rId2"/>
<sheet name="Secret" sheetId="3" state="hidden" r:id="rId3"/>
<sheet name="Chart" sheetId="4" r:id="rId6"/>
</sheets></workbook>"#;
    // Japanese text keeps its reading as rPh; the cell's text is the kanji.
    let strings = r#"<sst><si><t>名前</t></si><si><r><t>東</t></r><r><t>京</t></r><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si></sst>"#;
    let styles = r##"<styleSheet><numFmts><numFmt numFmtId="164" formatCode="yyyy&quot;年&quot;m&quot;月&quot;d&quot;日&quot; h:mm"/><numFmt numFmtId="165" formatCode="#,##0.0 &quot;days&quot;"/></numFmts>
<cellStyleXfs><xf numFmtId="14"/></cellStyleXfs>
<cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="9"/><xf numFmtId="164"/><xf numFmtId="165"/></cellXfs></styleSheet>"##;
    let first = r#"<worksheet><dimension ref="A1:D3"/><sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c><c r="D1" t="inlineStr"><is><t>inline</t></is></c></row>
<row r="2"><c r="A2"><v>0.30000000000000004</v></c><c r="B2" s="1"><v>45000</v></c><c r="C2" s="2"><v>0.5</v></c><c r="D2" s="3"><v>46313.75</v></c></row>
<row r="3"><c r="A3" t="b"><v>1</v></c><c r="B3" t="e"><v>#DIV/0!</v></c><c r="C3" t="str"><f>A1&amp;"!"</f><v>名前!</v></c><c r="D3" s="4"><v>12</v></c></row>
</sheetData></worksheet>"#;
    package(
        dir,
        "book.xlsx",
        &[
            ("_rels/.rels", &root_rels("xl/workbook.xml")),
            ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
            ("xl/workbook.xml", workbook),
            ("xl/sharedStrings.xml", strings),
            ("xl/styles.xml", styles),
            ("xl/worksheets/sheet1.xml", first),
            ("xl/worksheets/sheet2.xml", long),
            (
                "xl/worksheets/sheet3.xml",
                "<worksheet><sheetData><row r=\"1\"><c r=\"A1\"><v>7</v></c></row></sheetData></worksheet>",
            ),
        ],
    );
}

#[test]
fn a_workbook_shows_its_stored_values_as_excel_would() {
    let dir = tempfile::tempdir().unwrap();
    workbook(dir.path(), "<worksheet><sheetData/></worksheet>");
    let answer = preview(dir.path(), "book.xlsx", None).unwrap();
    let FilePreview::Workbook { sheets, sheet } = answer.preview else {
        panic!("not a workbook preview");
    };
    // A hidden sheet and a chart sheet are not listed.
    assert_eq!(sheets, vec!["数据".to_owned(), "Long".to_owned()]);
    assert_eq!(sheet.name, "数据");
    assert_eq!((sheet.row_count, sheet.column_count), (3, 4));
    assert_eq!(
        sheet.rows,
        vec![
            vec!["名前", "", "東京", "inline"],
            vec!["0.3", "2023-03-15", "50%", "2026-10-18 18:00"],
            vec!["TRUE", "#DIV/0!", "名前!", "12"],
        ]
        .into_iter()
        .map(|row| row.into_iter().map(str::to_owned).collect::<Vec<_>>())
        .collect::<Vec<_>>()
    );
    assert!(!answer.truncated);

    // A hidden sheet is still there for one who names it; an unknown name is said.
    let answer = preview(dir.path(), "book.xlsx", Some("Secret")).unwrap();
    let FilePreview::Workbook { sheet, .. } = answer.preview else {
        panic!("not a workbook preview");
    };
    assert_eq!(sheet.rows, vec![vec!["7".to_owned()]]);
    let refused = preview(dir.path(), "book.xlsx", Some("Nope"))
        .unwrap_err()
        .to_string();
    assert!(refused.contains("no worksheet named Nope"), "{refused}");
}

#[test]
fn a_long_or_wide_sheet_is_cut_at_its_caps_and_says_its_extent() {
    let dir = tempfile::tempdir().unwrap();
    let mut long = String::from("<worksheet><sheetData>");
    for row in 1..=250 {
        long.push_str(&format!(
            "<row r=\"{row}\"><c r=\"A{row}\"><v>{row}</v></c>"
        ));
        if row == 3 {
            long.push_str("<c r=\"AZ3\"><v>far</v></c>");
        }
        long.push_str("</row>");
    }
    long.push_str("</sheetData></worksheet>");
    workbook(dir.path(), &long);
    let answer = preview(dir.path(), "book.xlsx", Some("Long")).unwrap();
    let FilePreview::Workbook { sheet, .. } = answer.preview else {
        panic!("not a workbook preview");
    };
    assert!(answer.truncated);
    assert_eq!((sheet.row_count, sheet.column_count), (250, 52));
    assert_eq!(sheet.rows.len(), MAX_ROWS);
    assert!(sheet.rows.iter().all(|row| row.len() == MAX_COLUMNS));
    assert_eq!(sheet.rows[199][0], "200");
}

#[test]
fn a_presentation_reads_its_slides_in_its_own_order() {
    let dir = tempfile::tempdir().unwrap();
    let presentation = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId id="257" r:id="rId3"/><p:sldId id="256" r:id="rId2"/></p:sldIdLst></p:presentation>"#;
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>
</Relationships>"#;
    let titled = r#"<p:sld xmlns:p="p" xmlns:a="a" xmlns:mc="mc"><p:cSld><p:spTree>
<p:sp><p:nvSpPr><p:nvPr><p:ph type="ctrTitle"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>Quarterly</a:t></a:r></a:p><a:p><a:r><a:t>review</a:t></a:r></a:p></p:txBody></p:sp>
<p:sp><p:txBody><a:p><a:r><a:t>First point</a:t></a:r><a:br/><a:r><a:t>same point</a:t></a:r></a:p><a:p/></p:txBody></p:sp>
<mc:AlternateContent><mc:Choice><p:sp><p:txBody><a:p><a:r><a:t>once</a:t></a:r></a:p></p:txBody></p:sp></mc:Choice><mc:Fallback><p:sp><p:txBody><a:p><a:r><a:t>once</a:t></a:r></a:p></p:txBody></p:sp></mc:Fallback></mc:AlternateContent>
<p:graphicFrame><a:tbl><a:tr><a:tc><a:txBody><a:p><a:r><a:t>cell</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></p:graphicFrame>
</p:spTree></p:cSld></p:sld>"#;
    let plain = r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Second file, first slide</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
    package(
        dir.path(),
        "deck.pptx",
        &[
            ("_rels/.rels", &root_rels("ppt/presentation.xml")),
            ("ppt/_rels/presentation.xml.rels", rels),
            ("ppt/presentation.xml", presentation),
            ("ppt/slides/slide1.xml", titled),
            ("ppt/slides/slide2.xml", plain),
        ],
    );
    let answer = preview(dir.path(), "deck.pptx", None).unwrap();
    let FilePreview::Slides { slides } = answer.preview else {
        panic!("not a slides preview");
    };
    assert_eq!(
        slides,
        vec![
            PreviewSlide {
                number: 1,
                title: None,
                paragraphs: vec!["Second file, first slide".into()],
            },
            PreviewSlide {
                number: 2,
                title: Some("Quarterly review".into()),
                paragraphs: vec![
                    "First point\nsame point".into(),
                    "once".into(),
                    "cell".into()
                ],
            },
        ]
    );
}

#[test]
fn a_package_that_is_not_one_or_inflates_too_far_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("plain.docx"), b"just text").unwrap();
    let refused = preview(dir.path(), "plain.docx", None)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("not an Office Open XML package"),
        "{refused}"
    );

    // A small part that inflates past the per-part cap is never read whole.
    let zeros = "0".repeat((MAX_PART_BYTES + 1) as usize);
    package(
        dir.path(),
        "bomb.docx",
        &[
            ("_rels/.rels", &root_rels("word/document.xml")),
            ("word/document.xml", &zeros),
        ],
    );
    assert!(
        std::fs::metadata(dir.path().join("bomb.docx"))
            .unwrap()
            .len()
            < MIB
    );
    let refused = preview(dir.path(), "bomb.docx", None)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("inflates past 32 MiB"), "{refused}");

    // A package without the part its kind needs.
    package(dir.path(), "empty.pptx", &[("other.xml", "<x/>")]);
    let refused = preview(dir.path(), "empty.pptx", None)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("has no ppt/presentation.xml"), "{refused}");
}

#[test]
fn an_office_file_reads_as_text_for_an_agent_that_does_not_read_it() {
    use crate::file_input::{DOCX, PPTX, XLSX};
    let dir = tempfile::tempdir().unwrap();
    workbook(
        dir.path(),
        "<worksheet><sheetData><row r=\"1\"><c r=\"B1\"><v>5</v></c></row></sheetData></worksheet>",
    );
    let book = std::fs::read(dir.path().join("book.xlsx")).unwrap();
    let text = office_text("book.xlsx", XLSX, &book).unwrap();
    assert!(
        text.starts_with("Synchord read this text from book.xlsx, an Excel workbook"),
        "{text}"
    );
    // Each visible sheet in order, empty cells kept between and dropped after.
    assert!(text.contains("## Sheet 数据: 3 rows, 4 columns\n名前\t\t東京\tinline\n0.3\t2023-03-15\t50%\t2026-10-18 18:00\n"), "{text}");
    assert!(
        text.contains("## Sheet Long: 1 rows, 2 columns\n\t5\n"),
        "{text}"
    );
    assert!(!text.contains("Secret"));
    assert!(!text.contains("only part"));

    package(
        dir.path(),
        "a.docx",
        &[
            ("_rels/.rels", &root_rels("word/document.xml")),
            (
                "word/document.xml",
                r#"<w:document xmlns:w="w"><w:body><w:p><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Plan</w:t></w:r></w:p><w:p><w:pPr><w:numPr/></w:pPr><w:r><w:t>first</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#,
            ),
        ],
    );
    let text = office_text(
        "a.docx",
        DOCX,
        &std::fs::read(dir.path().join("a.docx")).unwrap(),
    )
    .unwrap();
    assert!(
        text.ends_with("\n# Plan\n\n- first\n\n| a | b |\n"),
        "{text}"
    );

    package(
        dir.path(),
        "a.pptx",
        &[
            ("_rels/.rels", &root_rels("ppt/presentation.xml")),
            (
                "ppt/_rels/presentation.xml.rels",
                r#"<Relationships><Relationship Id="r2" Type="x/slide" Target="slides/slide1.xml"/></Relationships>"#,
            ),
            (
                "ppt/presentation.xml",
                r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId id="256" r:id="r2"/></p:sldIdLst></p:presentation>"#,
            ),
            (
                "ppt/slides/slide1.xml",
                r#"<p:sld xmlns:p="p" xmlns:a="a"><p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><a:p><a:r><a:t>Goals</a:t></a:r></a:p></p:sp><p:sp><a:p><a:r><a:t>ship</a:t></a:r></a:p></p:sp></p:sld>"#,
            ),
        ],
    );
    let text = office_text(
        "a.pptx",
        PPTX,
        &std::fs::read(dir.path().join("a.pptx")).unwrap(),
    )
    .unwrap();
    assert!(text.ends_with("\n## Slide 1: Goals\nship\n"), "{text}");

    assert!(office_text("a.pdf", crate::file_input::PDF, b"%PDF-").is_err());
}

#[test]
fn number_formats_read_as_dates_percentages_or_plain() {
    assert!(matches!(
        shown_by_code("yyyy/m/d"),
        Shown::Date {
            date: true,
            time: false,
            ..
        }
    ));
    assert!(matches!(
        shown_by_code("[h]:mm:ss"),
        Shown::Date {
            date: false,
            time: true,
            seconds: true
        }
    ));
    assert!(matches!(
        shown_by_code("mmm"),
        Shown::Date { date: true, .. }
    ));
    assert_eq!(shown_by_code("0.00%"), Shown::Percent);
    assert_eq!(shown_by_code("[Red]#,##0.00;[Blue]-#,##0.00"), Shown::Plain);
    assert_eq!(shown_by_code("[$¥-804]#,##0"), Shown::Plain);
    assert_eq!(shown_by_code("0.0 \"m\""), Shown::Plain);
    assert_eq!(shown_by_code("General"), Shown::Plain);
    assert_eq!(
        serial_date(60.0, false, true, false, false).as_deref(),
        Some("1900-02-29")
    );
    assert_eq!(
        serial_date(61.0, false, true, false, false).as_deref(),
        Some("1900-03-01")
    );
    assert_eq!(
        serial_date(43538.0, true, true, false, false).as_deref(),
        Some("2023-03-15")
    );
    assert_eq!(
        serial_date(0.999_999_99, false, false, true, true).as_deref(),
        Some("00:00:00")
    );
    assert_eq!(general(1.0 / 3.0), "0.333333333333333");
    assert_eq!(resolve("xl", "../docProps/app.xml"), "docProps/app.xml");
    assert_eq!(resolve("ppt/slides", "/ppt/media/a.png"), "ppt/media/a.png");
}
