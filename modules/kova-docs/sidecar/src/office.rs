use std::io::{Cursor, Read, Write};
use std::path::Path;

use calamine::{open_workbook_auto, Data, Reader};
use kova_protocol::render_ir::MarkdownHeading;
use kova_protocol::rpc::RpcError;
use kova_protocol::session::{DataTableColumn, DataTablePage};
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use serde_json::{json, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Normalized extracted structure of a word/presentation document (used for both Preview and Diff).
#[derive(Debug, Clone)]
pub struct ExtractedDocument {
    pub markdown: String,
    pub toc: Vec<MarkdownHeading>,
    pub blocks: Vec<DocBlock>,
}

/// Canonical block unit for paragraph/heading/table/slide level document diffing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(String),
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Slide {
        index: usize,
        title: String,
        lines: Vec<String>,
    },
}

/// Multi-sheet extracted spreadsheet representation.
#[derive(Debug, Clone)]
pub struct ExtractedSheet {
    pub name: String,
    pub page: DataTablePage,
}

/// Pure-Rust zero-dependency `.docx` (OOXML `word/document.xml`) extractor.
pub fn extract_docx_bytes(bytes: &[u8]) -> Result<ExtractedDocument, RpcError> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor)
        .map_err(|e| RpcError::invalid_params(format!("invalid DOCX archive: {e}")))?;

    let mut xml = String::new();
    archive
        .by_name("word/document.xml")
        .map_err(|e| RpcError::invalid_params(format!("DOCX missing word/document.xml: {e}")))?
        .read_to_string(&mut xml)
        .map_err(|e| RpcError::internal(format!("failed reading word/document.xml: {e}")))?;

    let mut reader = XmlReader::from_str(&xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();

    let mut blocks = Vec::new();
    let mut in_table = false;
    let mut current_table_rows: Vec<Vec<String>> = Vec::new();
    let mut current_row_cells: Vec<String> = Vec::new();
    let mut in_cell = false;
    let mut cell_text = String::new();

    let mut in_para = false;
    let mut para_text = String::new();
    let mut para_heading_level: Option<u8> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = local_xml_name(e.name().as_ref());
                match name.as_str() {
                    "tbl" => {
                        in_table = true;
                        current_table_rows.clear();
                    }
                    "tr" if in_table => {
                        current_row_cells.clear();
                    }
                    "tc" if in_table => {
                        in_cell = true;
                        cell_text.clear();
                    }
                    "p" => {
                        in_para = true;
                        para_text.clear();
                        para_heading_level = None;
                    }
                    "pStyle" if in_para => {
                        para_heading_level = detect_docx_heading_level(e);
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = local_xml_name(e.name().as_ref());
                match name.as_str() {
                    "pStyle" if in_para => {
                        para_heading_level = detect_docx_heading_level(e);
                    }
                    "br" if in_para => {
                        if in_cell {
                            cell_text.push(' ');
                        } else {
                            para_text.push('\n');
                        }
                    }
                    "tab" if in_para => {
                        if in_cell {
                            cell_text.push(' ');
                        } else {
                            para_text.push('\t');
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(e)) => {
                if in_para {
                    let txt = e.unescape().map(|c| c.into_owned()).unwrap_or_default();
                    if in_cell {
                        cell_text.push_str(&txt);
                    } else {
                        para_text.push_str(&txt);
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let name = local_xml_name(e.name().as_ref());
                match name.as_str() {
                    "p" => {
                        in_para = false;
                        if in_cell {
                            if !cell_text.is_empty() && !cell_text.ends_with(' ') {
                                cell_text.push(' ');
                            }
                        } else {
                            let clean = para_text.trim().to_string();
                            if !clean.is_empty() {
                                if let Some(lvl) = para_heading_level {
                                    blocks.push(DocBlock::Heading {
                                        level: lvl,
                                        text: clean,
                                    });
                                } else {
                                    blocks.push(DocBlock::Paragraph(clean));
                                }
                            }
                        }
                        para_text.clear();
                        para_heading_level = None;
                    }
                    "tc" if in_table => {
                        in_cell = false;
                        current_row_cells.push(cell_text.trim().to_string());
                        cell_text.clear();
                    }
                    "tr" if in_table => {
                        if !current_row_cells.is_empty() {
                            current_table_rows.push(std::mem::take(&mut current_row_cells));
                        }
                    }
                    "tbl" if in_table => {
                        in_table = false;
                        if !current_table_rows.is_empty() {
                            let headers = current_table_rows.remove(0);
                            blocks.push(DocBlock::Table {
                                headers,
                                rows: std::mem::take(&mut current_table_rows),
                            });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(RpcError::internal(format!("DOCX XML parse error: {e}")));
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(render_blocks_to_extracted(blocks))
}

fn detect_docx_heading_level(e: &quick_xml::events::BytesStart<'_>) -> Option<u8> {
    for attr in e.attributes().flatten() {
        let key = local_xml_name(attr.key.as_ref());
        if key == "val" {
            let val = String::from_utf8_lossy(&attr.value).to_ascii_lowercase();
            if val == "title" {
                return Some(1);
            }
            if val == "subtitle" {
                return Some(2);
            }
            if let Some(rest) = val.strip_prefix("heading") {
                if let Ok(n) = rest.trim().parse::<u8>() {
                    return Some(n.clamp(1, 6));
                }
            }
        }
    }
    None
}

/// Pure-Rust `.odt` (ODF `content.xml`) extractor.
pub fn extract_odt_bytes(bytes: &[u8]) -> Result<ExtractedDocument, RpcError> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor)
        .map_err(|e| RpcError::invalid_params(format!("invalid ODT archive: {e}")))?;
    let mut xml = String::new();
    archive
        .by_name("content.xml")
        .map_err(|e| RpcError::invalid_params(format!("ODT missing content.xml: {e}")))?
        .read_to_string(&mut xml)
        .map_err(|e| RpcError::internal(format!("failed reading content.xml: {e}")))?;

    let mut reader = XmlReader::from_str(&xml);
    let mut buf = Vec::new();
    let mut blocks = Vec::new();
    let mut cur_heading: Option<u8> = None;
    let mut cur_text = String::new();
    let mut in_text_node = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = local_xml_name(e.name().as_ref());
                if name == "h" {
                    in_text_node = true;
                    cur_text.clear();
                    cur_heading = Some(1);
                    for attr in e.attributes().flatten() {
                        if local_xml_name(attr.key.as_ref()) == "outline-level" {
                            if let Ok(lvl) = String::from_utf8_lossy(&attr.value).parse::<u8>() {
                                cur_heading = Some(lvl.clamp(1, 6));
                            }
                        }
                    }
                } else if name == "p" {
                    in_text_node = true;
                    cur_text.clear();
                    cur_heading = None;
                }
            }
            Ok(Event::Text(e)) if in_text_node => {
                if let Ok(t) = e.unescape() {
                    cur_text.push_str(&t);
                }
            }
            Ok(Event::End(ref e)) => {
                let name = local_xml_name(e.name().as_ref());
                if (name == "h" || name == "p") && in_text_node {
                    in_text_node = false;
                    let clean = cur_text.trim().to_string();
                    if !clean.is_empty() {
                        if let Some(lvl) = cur_heading {
                            blocks.push(DocBlock::Heading {
                                level: lvl,
                                text: clean,
                            });
                        } else {
                            blocks.push(DocBlock::Paragraph(clean));
                        }
                    }
                    cur_text.clear();
                    cur_heading = None;
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(RpcError::internal(format!("ODT XML parse error: {e}"))),
            _ => {}
        }
        buf.clear();
    }

    Ok(render_blocks_to_extracted(blocks))
}

/// Pure-Rust `.pptx` (`ppt/slides/slide*.xml`) slide outline extractor.
pub fn extract_pptx_bytes(bytes: &[u8]) -> Result<ExtractedDocument, RpcError> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor)
        .map_err(|e| RpcError::invalid_params(format!("invalid PPTX archive: {e}")))?;

    let mut slide_entries: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(f) = archive.by_index(i) {
            let name = f.name().to_string();
            if let Some(num_str) = name
                .strip_prefix("ppt/slides/slide")
                .and_then(|s| s.strip_suffix(".xml"))
            {
                if let Ok(num) = num_str.parse::<usize>() {
                    slide_entries.push((num, name));
                }
            }
        }
    }
    slide_entries.sort_by_key(|(num, _)| *num);

    let mut blocks = Vec::new();
    for (slide_num, entry_name) in slide_entries {
        let mut xml = String::new();
        if let Ok(mut f) = archive.by_name(&entry_name) {
            let _ = f.read_to_string(&mut xml);
        }
        let mut reader = XmlReader::from_str(&xml);
        let mut buf = Vec::new();
        let mut in_para = false;
        let mut cur_line = String::new();
        let mut lines = Vec::new();

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(ref e)) => {
                    if local_xml_name(e.name().as_ref()) == "p" {
                        in_para = true;
                        cur_line.clear();
                    }
                }
                Ok(Event::Text(e)) if in_para => {
                    if let Ok(t) = e.unescape() {
                        cur_line.push_str(&t);
                    }
                }
                Ok(Event::End(ref e)) => {
                    if local_xml_name(e.name().as_ref()) == "p" && in_para {
                        in_para = false;
                        let clean = cur_line.trim().to_string();
                        if !clean.is_empty() {
                            lines.push(clean);
                        }
                        cur_line.clear();
                    }
                }
                Ok(Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
            buf.clear();
        }

        let title = lines
            .first()
            .cloned()
            .unwrap_or_else(|| format!("Slide {slide_num}"));
        let body = if lines.len() > 1 {
            lines[1..].to_vec()
        } else {
            Vec::new()
        };
        blocks.push(DocBlock::Slide {
            index: slide_num,
            title,
            lines: body,
        });
    }

    Ok(render_blocks_to_extracted(blocks))
}

/// Pure-Rust multi-sheet `.xlsx` / `.xls` / `.ods` extractor using `calamine`.
pub fn extract_spreadsheet_file(
    path: &Path,
    max_rows: usize,
) -> Result<Vec<ExtractedSheet>, RpcError> {
    let mut workbook = open_workbook_auto(path)
        .map_err(|e| RpcError::invalid_params(format!("failed opening spreadsheet: {e}")))?;
    let sheet_names = workbook.sheet_names().to_vec();
    let mut sheets = Vec::new();

    for name in sheet_names {
        let Ok(range) = workbook.worksheet_range(&name) else {
            continue;
        };
        let mut rows_iter = range.rows();
        let header_row = rows_iter.next();
        let columns: Vec<DataTableColumn> = match header_row {
            Some(hr) => hr
                .iter()
                .enumerate()
                .map(|(i, cell)| {
                    let cname = cell_to_string(cell);
                    DataTableColumn {
                        name: if cname.is_empty() {
                            format!("col_{}", i + 1)
                        } else {
                            cname
                        },
                        data_type: "any".into(),
                        nullable: true,
                    }
                })
                .collect(),
            None => Vec::new(),
        };

        let mut rows = Vec::new();
        let mut truncated = false;
        let mut total_count = 0u64;
        for row in rows_iter {
            total_count += 1;
            if rows.len() < max_rows {
                rows.push(row.iter().map(cell_to_json).collect());
            } else {
                truncated = true;
            }
        }

        sheets.push(ExtractedSheet {
            name,
            page: DataTablePage {
                columns,
                rows,
                next_cursor: None,
                total_hint: Some(total_count),
                truncated,
            },
        });
    }

    Ok(sheets)
}

/// Pure-Rust `.pdf` text & metadata extraction via `lopdf`.
pub fn extract_pdf_summary_bytes(bytes: &[u8]) -> Result<Value, RpcError> {
    let doc = lopdf::Document::load_mem(bytes)
        .map_err(|e| RpcError::invalid_params(format!("invalid PDF document: {e}")))?;
    let pages = doc.get_pages();
    let mut page_nums: Vec<u32> = pages.keys().copied().collect();
    page_nums.sort();

    let mut page_texts = Vec::new();
    for &pnum in &page_nums {
        let text = doc
            .extract_text(&[pnum])
            .unwrap_or_default()
            .trim()
            .to_string();
        page_texts.push(json!({
            "page": pnum,
            "text": text,
        }));
    }

    let combined = page_texts
        .iter()
        .filter_map(|p| p["text"].as_str())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");

    Ok(json!({
        "pageCount": page_nums.len(),
        "pages": page_texts,
        "summaryText": combined,
    }))
}

/// Generates a genuine, standards-compliant OOXML Word (`.docx`) archive in pure Rust
/// with `[Content_Types].xml`, `_rels/.rels`, `word/_rels/document.xml.rels`, `word/styles.xml`,
/// and `word/document.xml` (headings, paragraphs, and bordered tables).
pub fn write_docx_bytes(title: &str, blocks: &[DocBlock]) -> Result<Vec<u8>, RpcError> {
    let mut cursor = Cursor::new(Vec::new());
    let mut zip = ZipWriter::new(&mut cursor);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    // 1. [Content_Types].xml
    zip.start_file("[Content_Types].xml", opts)
        .map_err(|e| RpcError::internal(e.to_string()))?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"#,
    )
    .map_err(|e| RpcError::internal(e.to_string()))?;

    // 2. _rels/.rels
    zip.start_file("_rels/.rels", opts)
        .map_err(|e| RpcError::internal(e.to_string()))?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
    )
    .map_err(|e| RpcError::internal(e.to_string()))?;

    // 3. word/_rels/document.xml.rels
    zip.start_file("word/_rels/document.xml.rels", opts)
        .map_err(|e| RpcError::internal(e.to_string()))?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#,
    )
    .map_err(|e| RpcError::internal(e.to_string()))?;

    // 4. word/styles.xml
    zip.start_file("word/styles.xml", opts)
        .map_err(|e| RpcError::internal(e.to_string()))?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:rPr><w:b/><w:sz w:val="26"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:rPr><w:b/><w:sz w:val="22"/></w:rPr></w:style>
</w:styles>"#,
    )
    .map_err(|e| RpcError::internal(e.to_string()))?;

    // 5. word/document.xml
    let mut body = String::new();
    body.push_str(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
"#,
    );

    if !title.trim().is_empty()
        && !matches!(blocks.first(), Some(DocBlock::Heading { level: 1, .. }))
    {
        body.push_str(&docx_heading_xml(1, title));
    }

    for blk in blocks {
        match blk {
            DocBlock::Heading { level, text } => {
                body.push_str(&docx_heading_xml(*level, text));
            }
            DocBlock::Paragraph(text) => {
                body.push_str(&docx_para_xml(text));
            }
            DocBlock::Table { headers, rows } => {
                body.push_str(&docx_table_xml(headers, rows));
            }
            DocBlock::Slide {
                index,
                title: stitle,
                lines,
            } => {
                body.push_str(&docx_heading_xml(2, &format!("Slide {index}: {stitle}")));
                for line in lines {
                    body.push_str(&docx_para_xml(&format!("• {line}")));
                }
            }
        }
    }

    body.push_str("    <w:sectPr/>\n  </w:body>\n</w:document>\n");

    zip.start_file("word/document.xml", opts)
        .map_err(|e| RpcError::internal(e.to_string()))?;
    zip.write_all(body.as_bytes())
        .map_err(|e| RpcError::internal(e.to_string()))?;

    zip.finish()
        .map_err(|e| RpcError::internal(format!("DOCX zip finalize failed: {e}")))?;
    Ok(cursor.into_inner())
}

fn docx_heading_xml(level: u8, text: &str) -> String {
    let lvl = level.clamp(1, 6);
    format!(
        "    <w:p><w:pPr><w:pStyle w:val=\"Heading{lvl}\"/></w:pPr><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>\n",
        xml_escape(text)
    )
}

fn docx_para_xml(text: &str) -> String {
    format!(
        "    <w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>\n",
        xml_escape(text)
    )
}

fn docx_table_xml(headers: &[String], rows: &[Vec<String>]) -> String {
    let mut xml = String::from(
        "    <w:tbl><w:tblPr><w:tblBorders>\
         <w:top w:val=\"single\" w:sz=\"4\" w:color=\"CCCCCC\"/>\
         <w:bottom w:val=\"single\" w:sz=\"4\" w:color=\"CCCCCC\"/>\
         <w:insideH w:val=\"single\" w:sz=\"4\" w:color=\"E5E5E5\"/>\
         </w:tblBorders></w:tblPr>\n",
    );
    if !headers.is_empty() {
        xml.push_str("      <w:tr>");
        for h in headers {
            xml.push_str(&format!(
                "<w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p></w:tc>",
                xml_escape(h)
            ));
        }
        xml.push_str("</w:tr>\n");
    }
    for row in rows {
        xml.push_str("      <w:tr>");
        for cell in row {
            xml.push_str(&format!(
                "<w:tc><w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p></w:tc>",
                xml_escape(cell)
            ));
        }
        xml.push_str("</w:tr>\n");
    }
    xml.push_str("    </w:tbl>\n");
    xml
}

pub fn render_blocks_to_extracted(blocks: Vec<DocBlock>) -> ExtractedDocument {
    let mut md = String::new();
    let mut toc = Vec::new();

    for blk in &blocks {
        match blk {
            DocBlock::Heading { level, text } => {
                let hashes = "#".repeat((*level).clamp(1, 6) as usize);
                md.push_str(&format!("{hashes} {text}\n\n"));
                toc.push(MarkdownHeading {
                    level: *level,
                    title: text.clone(),
                    anchor: slugify_anchor(text),
                });
            }
            DocBlock::Paragraph(text) => {
                md.push_str(text);
                md.push_str("\n\n");
            }
            DocBlock::Table { headers, rows } => {
                if !headers.is_empty() {
                    md.push_str(&format!("| {} |\n", headers.join(" | ")));
                    let sep: Vec<&str> = headers.iter().map(|_| "---").collect();
                    md.push_str(&format!("| {} |\n", sep.join(" | ")));
                    for r in rows {
                        let cells: Vec<String> = r.iter().map(|c| c.replace('|', "\\|")).collect();
                        md.push_str(&format!("| {} |\n", cells.join(" | ")));
                    }
                    md.push('\n');
                }
            }
            DocBlock::Slide {
                index,
                title,
                lines,
            } => {
                let heading = format!("Slide {index}: {title}");
                md.push_str(&format!("## {heading}\n\n"));
                toc.push(MarkdownHeading {
                    level: 2,
                    title: heading.clone(),
                    anchor: slugify_anchor(&heading),
                });
                for line in lines {
                    md.push_str(&format!("- {line}\n"));
                }
                md.push('\n');
            }
        }
    }

    ExtractedDocument {
        markdown: md.trim_end().to_string(),
        toc,
        blocks,
    }
}

pub fn slugify_anchor(title: &str) -> String {
    title
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

pub fn extract_markdown_toc(md: &str) -> Vec<MarkdownHeading> {
    let mut toc = Vec::new();
    let mut in_fence = false;
    for line in md.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            let title = trimmed[hashes + 1..].trim().to_string();
            if !title.is_empty() {
                toc.push(MarkdownHeading {
                    level: hashes as u8,
                    anchor: slugify_anchor(&title),
                    title,
                });
            }
        }
    }
    toc
}

fn local_xml_name(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    match s.rsplit_once(':') {
        Some((_, local)) => local.to_string(),
        None => s.into_owned(),
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn cell_to_string(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => f.to_string(),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(dt) => dt.to_string(),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#{e:?}"),
    }
}

fn cell_to_json(cell: &Data) -> Value {
    match cell {
        Data::Empty => Value::Null,
        Data::String(s) => json!(s),
        Data::Int(i) => json!(i),
        Data::Float(f) => json!(f),
        Data::Bool(b) => json!(b),
        other => json!(cell_to_string(other)),
    }
}
