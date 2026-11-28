use calamine::{open_workbook_auto, Reader};
use chrono::{DateTime, Utc};
use flate2::read::GzDecoder;
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use zip::ZipArchive;

use crate::error::{KernelError, KernelResult};
use crate::platform;
use crate::preview::detect::{detect_file, FileCategory};
use crate::preview::http_bridge::{hex_encode, PreviewHttpBridge, PREVIEW_TEMP_SCOPE_ID};

const MAX_CODE_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_LINE_COUNT: usize = 1000;
const DEFAULT_HEX_LENGTH: usize = 4096;
const DEFAULT_MAX_SHEET_ROWS: usize = 500;
const DEFAULT_SQLITE_LIMIT: usize = 100;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewOptions {
    #[serde(default)]
    pub start_line: Option<usize>,
    #[serde(default)]
    pub line_count: Option<usize>,
    #[serde(default)]
    pub hex_offset: Option<u64>,
    #[serde(default)]
    pub hex_length: Option<usize>,
    #[serde(default)]
    pub sqlite_table: Option<String>,
    #[serde(default)]
    pub sqlite_offset: Option<usize>,
    #[serde(default)]
    pub sheet_name: Option<String>,
    #[serde(default)]
    pub compile_typst: Option<bool>,
    #[serde(default)]
    pub max_rows: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadingItem {
    pub level: u8,
    pub text: String,
    pub anchor: String,
    pub line: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpreadsheetSheet {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub total_rows: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationSlide {
    pub index: usize,
    pub title: String,
    pub texts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexLine {
    pub address: String,
    pub hex_bytes: String,
    pub ascii: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElfSection {
    pub name: String,
    pub address: String,
    pub size: u64,
    pub flags: String,
    pub region: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElfSymbol {
    pub name: String,
    pub address: String,
    pub size: u64,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IocPin {
    pub pin: String,
    pub signal: String,
    pub mode: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqliteTableInfo {
    pub name: String,
    pub kind: String,
    pub row_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntry {
    pub path: String,
    pub is_dir: bool,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PreviewPayload {
    Code {
        language: String,
        text: String,
        #[serde(rename = "startLine")]
        start_line: usize,
        #[serde(rename = "lineCount")]
        line_count: usize,
        #[serde(rename = "totalLines")]
        total_lines: usize,
        truncated: bool,
        #[serde(rename = "byteSize")]
        byte_size: u64,
        encoding: String,
    },
    StructuredData {
        format: String,
        #[serde(rename = "rawText")]
        raw_text: String,
        #[serde(rename = "parsedJson")]
        parsed_json: Option<Value>,
        #[serde(rename = "tablePreview")]
        table_preview: Option<SpreadsheetSheet>,
        #[serde(rename = "parseError")]
        parse_error: Option<String>,
        truncated: bool,
    },
    HtmlSandbox {
        #[serde(rename = "previewUrl")]
        preview_url: String,
        #[serde(rename = "interactiveUrl")]
        interactive_url: String,
        #[serde(rename = "rawHtml")]
        raw_html: String,
        #[serde(rename = "baseDir")]
        base_dir: String,
        truncated: bool,
    },
    Markdown {
        format: String,
        #[serde(rename = "rawText")]
        raw_text: String,
        headings: Vec<HeadingItem>,
        #[serde(rename = "compiledPdfUrl")]
        compiled_pdf_url: Option<String>,
        #[serde(rename = "canCompile")]
        can_compile: bool,
        #[serde(rename = "compileHint")]
        compile_hint: Option<String>,
        truncated: bool,
    },
    Pdf {
        #[serde(rename = "previewUrl")]
        preview_url: String,
        #[serde(rename = "pageCount")]
        page_count: Option<u32>,
        #[serde(rename = "extractedText")]
        extracted_text: Option<String>,
        #[serde(rename = "textExtractAvailable")]
        text_extract_available: bool,
    },
    OfficeDocument {
        format: String,
        #[serde(rename = "htmlPreview")]
        html_preview: String,
        #[serde(rename = "markdownText")]
        markdown_text: String,
        #[serde(rename = "plainText")]
        plain_text: String,
        headings: Vec<HeadingItem>,
        metadata: HashMap<String, String>,
        warnings: Vec<String>,
    },
    Spreadsheet {
        format: String,
        sheets: Vec<SpreadsheetSheet>,
    },
    Presentation {
        format: String,
        slides: Vec<PresentationSlide>,
        #[serde(rename = "pdfPreviewUrl")]
        pdf_preview_url: Option<String>,
        warnings: Vec<String>,
    },
    Image {
        #[serde(rename = "previewUrl")]
        preview_url: String,
        width: Option<u32>,
        height: Option<u32>,
        mime: String,
        #[serde(rename = "byteSize")]
        byte_size: u64,
        #[serde(rename = "rawSvg")]
        raw_svg: Option<String>,
    },
    HexDump {
        format: String,
        offset: u64,
        length: usize,
        #[serde(rename = "totalBytes")]
        total_bytes: u64,
        lines: Vec<HexLine>,
        summary: Option<String>,
    },
    ElfSummary {
        arch: String,
        endian: String,
        bits: u8,
        #[serde(rename = "elfType")]
        elf_type: String,
        #[serde(rename = "entryPoint")]
        entry_point: String,
        sections: Vec<ElfSection>,
        #[serde(rename = "flashBytes")]
        flash_bytes: u64,
        #[serde(rename = "ramBytes")]
        ram_bytes: u64,
        #[serde(rename = "topSymbols")]
        top_symbols: Vec<ElfSymbol>,
    },
    Stm32Ioc {
        #[serde(rename = "mcuName")]
        mcu_name: String,
        #[serde(rename = "mcuFamily")]
        mcu_family: String,
        #[serde(rename = "projectName")]
        project_name: String,
        pins: Vec<IocPin>,
        peripherals: Vec<String>,
        #[serde(rename = "rawText")]
        raw_text: String,
    },
    HardwareCad {
        format: String,
        summary: String,
        layers: Vec<String>,
        metadata: HashMap<String, String>,
        #[serde(rename = "rawText")]
        raw_text: String,
        truncated: bool,
        #[serde(rename = "svgPreviewUrl")]
        svg_preview_url: Option<String>,
    },
    SqliteSummary {
        tables: Vec<SqliteTableInfo>,
        #[serde(rename = "activeTable")]
        active_table: Option<String>,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
        #[serde(rename = "totalRows")]
        total_rows: usize,
        offset: usize,
        truncated: bool,
    },
    ArchiveTree {
        format: String,
        #[serde(rename = "totalEntries")]
        total_entries: usize,
        #[serde(rename = "totalUncompressed")]
        total_uncompressed: u64,
        #[serde(rename = "totalCompressed")]
        total_compressed: u64,
        entries: Vec<ArchiveEntry>,
        truncated: bool,
    },
    UnsupportedSpecial {
        reason: String,
        #[serde(rename = "mimeGuess")]
        mime_guess: String,
        #[serde(rename = "byteSize")]
        byte_size: u64,
        #[serde(rename = "sha256Prefix")]
        sha256_prefix: String,
        #[serde(rename = "hexHead")]
        hex_head: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewResponse {
    pub path: String,
    pub file_name: String,
    pub byte_size: u64,
    pub modified_at: Option<String>,
    pub mime: String,
    pub payload: PreviewPayload,
}

#[derive(Debug, Clone)]
pub struct CanonicalDiffDoc {
    pub mode: &'static str, // "text" | "structured" | "document" | "binary"
    pub file_type: String,
    pub text: String,
    pub parsed_json: Option<Value>,
    pub csv_rows: Option<Vec<Vec<String>>>,
    pub warnings: Vec<String>,
}

/// Main read-only preview entry point for any file path.
pub fn preview_path(
    file_path: &Path,
    project_bridge_scope: Option<(&str, &Path)>,
    bridge: &PreviewHttpBridge,
    options: &PreviewOptions,
) -> KernelResult<PreviewResponse> {
    let detected = detect_file(file_path)?;
    let meta = fs::metadata(file_path)?;
    let modified_at = meta
        .modified()
        .ok()
        .map(|t| DateTime::<Utc>::from(t).to_rfc3339());
    let file_name = file_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let payload = match detected.category {
        FileCategory::Code => extract_code(file_path, &detected.language, &detected.encoding, options)?,
        FileCategory::StructuredData => extract_structured(file_path, &detected.language, options)?,
        FileCategory::Html => extract_html(file_path, project_bridge_scope, bridge)?,
        FileCategory::Markdown | FileCategory::DocMarkup => {
            extract_markdown_or_markup(file_path, &detected.language, bridge, options)?
        }
        FileCategory::Pdf => extract_pdf(file_path, project_bridge_scope, bridge)?,
        FileCategory::OfficeDocument => extract_office_document(file_path, &detected.language)?,
        FileCategory::Spreadsheet => extract_spreadsheet(file_path, &detected.language, options)?,
        FileCategory::Presentation => extract_presentation(file_path, &detected.language, bridge)?,
        FileCategory::Image => extract_image(file_path, &detected.mime, false, project_bridge_scope, bridge)?,
        FileCategory::Svg => extract_image(file_path, "image/svg+xml", true, project_bridge_scope, bridge)?,
        FileCategory::FirmwareHex => extract_hex_dump(file_path, &detected.language, options)?,
        FileCategory::Elf => extract_elf(file_path)?,
        FileCategory::Stm32Ioc => extract_stm32_ioc(file_path)?,
        FileCategory::HardwareCad => extract_hardware_cad(file_path, &detected.language)?,
        FileCategory::Sqlite => extract_sqlite(file_path, options)?,
        FileCategory::Archive => extract_archive(file_path, &detected.language)?,
        FileCategory::UnsupportedSpecial => extract_unsupported(
            file_path,
            detected
                .special_reason
                .as_deref()
                .unwrap_or("不支持直接渲染的文件类型"),
            &detected.mime,
            detected.byte_size,
        )?,
    };

    Ok(PreviewResponse {
        path: file_path.to_string_lossy().into_owned(),
        file_name,
        byte_size: detected.byte_size,
        modified_at,
        mime: detected.mime,
        payload,
    })
}

/// Extracts canonical comparable text / structured value for `diff.rs` without mutating any files.
pub fn extract_canonical_for_diff(path: &Path, virtual_name: &str) -> KernelResult<CanonicalDiffDoc> {
    if !path.is_file() {
        return Ok(CanonicalDiffDoc {
            mode: "text",
            file_type: "empty".into(),
            text: String::new(),
            parsed_json: None,
            csv_rows: None,
            warnings: Vec::new(),
        });
    }

    let meta = fs::metadata(path)?;
    let mut f = File::open(path)?;
    let mut head = vec![0u8; 8192];
    let n = f.read(&mut head)?;
    head.truncate(n);

    let detected = crate::preview::detect::detect_from_name_and_head(virtual_name, &head, meta.len());

    match detected.category {
        FileCategory::StructuredData => {
            let (raw, _) = read_text_capped(path, MAX_CODE_BYTES)?;
            let fmt = detected.language.as_str();
            if fmt == "csv" || fmt == "tsv" {
                let delim = if fmt == "tsv" { b'\t' } else { b',' };
                let rows = parse_csv_rows(&raw, delim);
                let normalized = rows
                    .iter()
                    .map(|r| r.join(" | "))
                    .collect::<Vec<_>>()
                    .join("\n");
                return Ok(CanonicalDiffDoc {
                    mode: "structured",
                    file_type: fmt.to_string(),
                    text: normalized,
                    parsed_json: None,
                    csv_rows: Some(rows),
                    warnings: Vec::new(),
                });
            }
            let parsed = parse_structured_to_json(fmt, &raw).ok();
            let canonical_text = parsed
                .as_ref()
                .map(|v| serde_json::to_string_pretty(&sort_json_keys(v)).unwrap_or_else(|_| raw.clone()))
                .unwrap_or(raw);
            Ok(CanonicalDiffDoc {
                mode: "structured",
                file_type: fmt.to_string(),
                text: canonical_text,
                parsed_json: parsed.map(|v| sort_json_keys(&v)),
                csv_rows: None,
                warnings: Vec::new(),
            })
        }
        FileCategory::OfficeDocument => {
            match extract_office_document(path, &detected.language)? {
                PreviewPayload::OfficeDocument {
                    markdown_text,
                    warnings,
                    ..
                } => Ok(CanonicalDiffDoc {
                    mode: "document",
                    file_type: detected.language,
                    text: markdown_text,
                    parsed_json: None,
                    csv_rows: None,
                    warnings,
                }),
                _ => unreachable!(),
            }
        }
        FileCategory::Spreadsheet => {
            let opts = PreviewOptions {
                max_rows: Some(2000),
                ..Default::default()
            };
            match extract_spreadsheet(path, &detected.language, &opts)? {
                PreviewPayload::Spreadsheet { sheets, .. } => {
                    let mut out = String::new();
                    for sheet in sheets {
                        out.push_str(&format!("## Sheet: {}\n", sheet.name));
                        if !sheet.columns.is_empty() {
                            out.push_str(&format!("| {} |\n", sheet.columns.join(" | ")));
                        }
                        for row in sheet.rows {
                            out.push_str(&format!("| {} |\n", row.join(" | ")));
                        }
                        out.push('\n');
                    }
                    Ok(CanonicalDiffDoc {
                        mode: "document",
                        file_type: detected.language,
                        text: out,
                        parsed_json: None,
                        csv_rows: None,
                        warnings: Vec::new(),
                    })
                }
                _ => unreachable!(),
            }
        }
        FileCategory::Presentation => {
            let slides = extract_pptx_slides(path)?;
            let mut out = String::new();
            for s in slides {
                out.push_str(&format!("## Slide {}: {}\n", s.index, s.title));
                for t in s.texts {
                    out.push_str(&format!("- {t}\n"));
                }
                out.push('\n');
            }
            Ok(CanonicalDiffDoc {
                mode: "document",
                file_type: detected.language,
                text: out,
                parsed_json: None,
                csv_rows: None,
                warnings: Vec::new(),
            })
        }
        FileCategory::Pdf => {
            let (text_opt, warnings) = extract_pdf_text(path);
            Ok(CanonicalDiffDoc {
                mode: "document",
                file_type: "pdf".into(),
                text: text_opt.unwrap_or_default(),
                parsed_json: None,
                csv_rows: None,
                warnings,
            })
        }
        FileCategory::Markdown | FileCategory::DocMarkup => {
            let (raw, _) = read_text_capped(path, MAX_CODE_BYTES)?;
            Ok(CanonicalDiffDoc {
                mode: "document",
                file_type: detected.language,
                text: raw,
                parsed_json: None,
                csv_rows: None,
                warnings: Vec::new(),
            })
        }
        FileCategory::Code | FileCategory::Html | FileCategory::Svg | FileCategory::Stm32Ioc | FileCategory::HardwareCad => {
            let (raw, _) = read_text_capped(path, MAX_CODE_BYTES)?;
            Ok(CanonicalDiffDoc {
                mode: "text",
                file_type: detected.language,
                text: raw,
                parsed_json: None,
                csv_rows: None,
                warnings: Vec::new(),
            })
        }
        _ => {
            let digest = file_sha256_prefix(path, meta.len())?;
            Ok(CanonicalDiffDoc {
                mode: "binary",
                file_type: detected.language,
                text: format!("[Binary file: {} bytes, sha256={}]", meta.len(), digest),
                parsed_json: None,
                csv_rows: None,
                warnings: vec!["该二进制格式不支持文本级 Diff，仅展示体积与 SHA-256 摘要差异。".into()],
            })
        }
    }
}

fn register_preview_url(
    file_path: &Path,
    project_bridge_scope: Option<(&str, &Path)>,
    bridge: &PreviewHttpBridge,
    query: Option<&str>,
) -> KernelResult<String> {
    if let Some((scope_id, project_root)) = project_bridge_scope {
        if let (Ok(canon_file), Ok(canon_root)) =
            (fs::canonicalize(file_path), fs::canonicalize(project_root))
        {
            if let Ok(rel) = canon_file.strip_prefix(&canon_root) {
                bridge.register_root(scope_id, canon_root)?;
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                return Ok(bridge.build_url(scope_id, &rel_str, query));
            }
        }
    }
    let (scope_id, file_name) = bridge.register_file_parent(file_path)?;
    Ok(bridge.build_url(&scope_id, &file_name, query))
}

// ============================================================================
// 1. Code & Large Log Paginated Reader
// ============================================================================

fn extract_code(
    path: &Path,
    language: &str,
    encoding: &str,
    options: &PreviewOptions,
) -> KernelResult<PreviewPayload> {
    let byte_size = fs::metadata(path)?.len();
    let start_line = options.start_line.unwrap_or(1).max(1);
    let line_count = options
        .line_count
        .unwrap_or(DEFAULT_LINE_COUNT)
        .clamp(1, 5000);

    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut line_buf = Vec::<u8>::new();
    let mut out = String::new();
    let mut current_line = 0usize;
    let mut collected = 0usize;
    let mut truncated = false;

    loop {
        line_buf.clear();
        let n = reader.read_until(b'\n', &mut line_buf)?;
        if n == 0 {
            break;
        }
        current_line += 1;
        if current_line >= start_line && collected < line_count {
            let line_str = String::from_utf8_lossy(&line_buf);
            if out.len() + line_str.len() <= MAX_CODE_BYTES {
                out.push_str(&line_str);
                collected += 1;
            } else {
                truncated = true;
            }
        } else if current_line >= start_line + line_count {
            truncated = true;
        }
    }

    if (start_line > 1 || current_line > start_line + collected.saturating_sub(1))
        && current_line > collected
    {
        truncated = true;
    }

    Ok(PreviewPayload::Code {
        language: language.to_string(),
        text: out,
        start_line,
        line_count: collected,
        total_lines: current_line,
        truncated,
        byte_size,
        encoding: encoding.to_string(),
    })
}

// ============================================================================
// 2. Structured Data (JSON / YAML / TOML / XML / CSV / TSV)
// ============================================================================

fn extract_structured(
    path: &Path,
    format: &str,
    options: &PreviewOptions,
) -> KernelResult<PreviewPayload> {
    let (raw_text, truncated) = read_text_capped(path, MAX_CODE_BYTES)?;
    let max_rows = options.max_rows.unwrap_or(DEFAULT_MAX_SHEET_ROWS).clamp(10, 5000);

    if format == "csv" || format == "tsv" {
        let delim = if format == "tsv" { b'\t' } else { b',' };
        let all_rows = parse_csv_rows(&raw_text, delim);
        let (columns, data_rows) = if let Some((first, rest)) = all_rows.split_first() {
            (first.clone(), rest.to_vec())
        } else {
            (Vec::new(), Vec::new())
        };
        let total_rows = data_rows.len();
        let rows_truncated = total_rows > max_rows;
        let rows: Vec<Vec<String>> = data_rows.into_iter().take(max_rows).collect();
        return Ok(PreviewPayload::StructuredData {
            format: format.to_string(),
            raw_text,
            parsed_json: None,
            table_preview: Some(SpreadsheetSheet {
                name: format.to_uppercase(),
                columns,
                rows,
                total_rows,
                truncated: rows_truncated,
            }),
            parse_error: None,
            truncated,
        });
    }

    match parse_structured_to_json(format, &raw_text) {
        Ok(val) => {
            let table_preview = json_array_to_sheet(&val, max_rows);
            Ok(PreviewPayload::StructuredData {
                format: format.to_string(),
                raw_text,
                parsed_json: Some(val),
                table_preview,
                parse_error: None,
                truncated,
            })
        }
        Err(err_msg) => Ok(PreviewPayload::StructuredData {
            format: format.to_string(),
            raw_text,
            parsed_json: None,
            table_preview: None,
            parse_error: Some(err_msg),
            truncated,
        }),
    }
}

pub(crate) fn parse_structured_to_json(format: &str, raw: &str) -> Result<Value, String> {
    match format {
        "json" => serde_json::from_str::<Value>(raw).map_err(|e| e.to_string()),
        "jsonc" => {
            let stripped = strip_jsonc_comments(raw);
            serde_json::from_str::<Value>(&stripped).map_err(|e| e.to_string())
        }
        "yaml" | "yml" => serde_yaml::from_str::<Value>(raw).map_err(|e| e.to_string()),
        "toml" => {
            let tv: toml::Value = toml::from_str(raw).map_err(|e| e.to_string())?;
            serde_json::to_value(tv).map_err(|e| e.to_string())
        }
        "xml" => Ok(xml_summary_json(raw)),
        _ => Err(format!("unsupported structured format: {format}")),
    }
}

fn json_array_to_sheet(val: &Value, max_rows: usize) -> Option<SpreadsheetSheet> {
    let arr = val.as_array()?;
    if arr.is_empty() || !arr.iter().all(|item| item.is_object()) {
        return None;
    }
    let mut cols: Vec<String> = Vec::new();
    for item in arr.iter().take(max_rows) {
        if let Some(obj) = item.as_object() {
            for k in obj.keys() {
                if !cols.iter().any(|c| c == k) {
                    cols.push(k.clone());
                }
            }
        }
    }
    let total_rows = arr.len();
    let rows = arr
        .iter()
        .take(max_rows)
        .map(|item| {
            let obj = item.as_object();
            cols.iter()
                .map(|c| {
                    obj.and_then(|o| o.get(c))
                        .map(compact_json_cell)
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();
    Some(SpreadsheetSheet {
        name: "Table".into(),
        columns: cols,
        rows,
        total_rows,
        truncated: total_rows > max_rows,
    })
}

fn compact_json_cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn parse_csv_rows(raw: &str, delimiter: u8) -> Vec<Vec<String>> {
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(raw.as_bytes());
    let mut out = Vec::new();
    for rec in rdr.records().flatten() {
        out.push(rec.iter().map(ToOwned::to_owned).collect());
    }
    out
}

fn strip_jsonc_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
        } else if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn xml_summary_json(raw: &str) -> Value {
    let mut reader = XmlReader::from_str(raw);
    reader.config_mut().trim_text(true);
    let mut stack: Vec<(String, serde_json::Map<String, Value>)> = Vec::new();
    let mut root_val = Value::Null;
    let mut buf = Vec::new();
    let mut nodes_seen = 0usize;

    loop {
        if nodes_seen > 5000 {
            break;
        }
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                nodes_seen += 1;
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                let mut map = serde_json::Map::new();
                for attr in e.attributes().flatten() {
                    let k = format!("@{}", String::from_utf8_lossy(attr.key.local_name().as_ref()));
                    let v = String::from_utf8_lossy(&attr.value).into_owned();
                    map.insert(k, Value::String(v));
                }
                stack.push((name, map));
            }
            Ok(Event::Empty(e)) => {
                nodes_seen += 1;
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                let mut map = serde_json::Map::new();
                for attr in e.attributes().flatten() {
                    let k = format!("@{}", String::from_utf8_lossy(attr.key.local_name().as_ref()));
                    let v = String::from_utf8_lossy(&attr.value).into_owned();
                    map.insert(k, Value::String(v));
                }
                let node = Value::Object(map);
                attach_xml_child(&mut stack, &mut root_val, name, node);
            }
            Ok(Event::Text(e)) => {
                if let Ok(t) = e.unescape() {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() {
                        if let Some((_, top)) = stack.last_mut() {
                            top.insert("#text".into(), Value::String(trimmed.to_string()));
                        }
                    }
                }
            }
            Ok(Event::End(_)) => {
                if let Some((name, map)) = stack.pop() {
                    let node = Value::Object(map);
                    attach_xml_child(&mut stack, &mut root_val, name, node);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    root_val
}

fn attach_xml_child(
    stack: &mut [(String, serde_json::Map<String, Value>)],
    root_val: &mut Value,
    name: String,
    node: Value,
) {
    if let Some((_, parent)) = stack.last_mut() {
        match parent.get_mut(&name) {
            Some(Value::Array(arr)) => arr.push(node),
            Some(existing) => {
                let prev = existing.take();
                *existing = Value::Array(vec![prev, node]);
            }
            None => {
                parent.insert(name, node);
            }
        }
    } else {
        let mut wrapper = serde_json::Map::new();
        wrapper.insert(name, node);
        *root_val = Value::Object(wrapper);
    }
}

pub(crate) fn sort_json_keys(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut sorted: BTreeMap<&String, Value> = BTreeMap::new();
            for (k, val) in map {
                sorted.insert(k, sort_json_keys(val));
            }
            let mut out = serde_json::Map::new();
            for (k, val) in sorted {
                out.insert(k.clone(), val);
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sort_json_keys).collect()),
        other => other.clone(),
    }
}

// ============================================================================
// 3. HTML Sandbox Preview
// ============================================================================

fn extract_html(
    path: &Path,
    project_bridge_scope: Option<(&str, &Path)>,
    bridge: &PreviewHttpBridge,
) -> KernelResult<PreviewPayload> {
    let preview_url = register_preview_url(path, project_bridge_scope, bridge, Some("mode=static"))?;
    let interactive_url =
        register_preview_url(path, project_bridge_scope, bridge, Some("mode=interactive"))?;
    let (raw_html, truncated) = read_text_capped(path, MAX_CODE_BYTES)?;
    let base_dir = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    Ok(PreviewPayload::HtmlSandbox {
        preview_url,
        interactive_url,
        raw_html,
        base_dir,
        truncated,
    })
}

// ============================================================================
// 4. Markdown / Typst / LaTeX / RST / AsciiDoc
// ============================================================================

fn extract_markdown_or_markup(
    path: &Path,
    format: &str,
    bridge: &PreviewHttpBridge,
    options: &PreviewOptions,
) -> KernelResult<PreviewPayload> {
    let (raw_text, truncated) = read_text_capped(path, MAX_CODE_BYTES)?;
    let headings = extract_markdown_headings(&raw_text, format);

    let mut compiled_pdf_url = None;
    let mut can_compile = false;
    let mut compile_hint = None;

    if format == "typ" {
        if let Some(typst_bin) = platform::find_executable_in_path("typst") {
            can_compile = true;
            if options.compile_typst.unwrap_or(false) {
                let out_name = format!("typst_{}.pdf", short_path_hash(path));
                let out_pdf = bridge.temp_dir().join(&out_name);
                let mut cmd = Command::new(typst_bin);
                cmd.args(["compile"])
                    .arg(path)
                    .arg(&out_pdf)
                    .env("PATH", platform::resolved_user_path())
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                platform::configure_command_for_process_tree(&mut cmd);
                match cmd.output() {
                    Ok(o) if o.status.success() && out_pdf.is_file() => {
                        compiled_pdf_url = Some(bridge.build_url(
                            PREVIEW_TEMP_SCOPE_ID,
                            &out_name,
                            None,
                        ));
                    }
                    Ok(o) => {
                        compile_hint = Some(format!(
                            "Typst 编译失败：{}",
                            String::from_utf8_lossy(&o.stderr).trim()
                        ));
                    }
                    Err(e) => {
                        compile_hint = Some(format!("调用 typst 失败：{e}"));
                    }
                }
            }
        } else {
            compile_hint = Some("本机未检测到 typst CLI，当前展示源码与大纲（安装 typst 后可一键编译 PDF 预览）。".into());
        }
    }

    Ok(PreviewPayload::Markdown {
        format: format.to_string(),
        raw_text,
        headings,
        compiled_pdf_url,
        can_compile,
        compile_hint,
        truncated,
    })
}

pub(crate) fn extract_markdown_headings(text: &str, format: &str) -> Vec<HeadingItem> {
    let mut headings = Vec::new();
    let mut in_fence = false;
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if format == "typ" {
            let eq_count = trimmed.chars().take_while(|&c| c == '=').count();
            if (1..=6).contains(&eq_count) && trimmed[eq_count..].starts_with(' ') {
                let title = trimmed[eq_count..].trim().to_string();
                headings.push(HeadingItem {
                    level: eq_count as u8,
                    anchor: slugify(&title, headings.len()),
                    text: title,
                    line: Some(idx + 1),
                });
            }
        } else if format == "tex" || format == "latex" {
            for (pat, lvl) in [
                ("\\section{", 1u8),
                ("\\subsection{", 2),
                ("\\subsubsection{", 3),
            ] {
                if let Some(rest) = trimmed.strip_prefix(pat) {
                    if let Some(end) = rest.find('}') {
                        let title = rest[..end].trim().to_string();
                        headings.push(HeadingItem {
                            level: lvl,
                            anchor: slugify(&title, headings.len()),
                            text: title,
                            line: Some(idx + 1),
                        });
                    }
                }
            }
        } else {
            let hashes = trimmed.chars().take_while(|&c| c == '#').count();
            if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
                let title = trimmed[hashes..].trim().trim_end_matches('#').trim().to_string();
                if !title.is_empty() {
                    headings.push(HeadingItem {
                        level: hashes as u8,
                        anchor: slugify(&title, headings.len()),
                        text: title,
                        line: Some(idx + 1),
                    });
                }
            }
        }
    }
    headings
}

fn slugify(text: &str, idx: usize) -> String {
    let base: String = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = base.trim_matches('-');
    if trimmed.is_empty() {
        format!("heading-{idx}")
    } else {
        format!("h-{idx}-{trimmed}")
    }
}

// ============================================================================
// 5. PDF Preview & Text Extraction
// ============================================================================

fn extract_pdf(
    path: &Path,
    project_bridge_scope: Option<(&str, &Path)>,
    bridge: &PreviewHttpBridge,
) -> KernelResult<PreviewPayload> {
    let preview_url = register_preview_url(path, project_bridge_scope, bridge, None)?;
    let page_count = estimate_pdf_page_count(path);
    let (extracted_text, _warnings) = extract_pdf_text(path);
    let text_extract_available = extracted_text
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());

    Ok(PreviewPayload::Pdf {
        preview_url,
        page_count,
        extracted_text,
        text_extract_available,
    })
}

fn estimate_pdf_page_count(path: &Path) -> Option<u32> {
    let Ok(bytes) = fs::read(path) else {
        return None;
    };
    if bytes.len() > 25 * 1024 * 1024 {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes);
    // Look for /Type /Page (not /Pages)
    let mut count = 0u32;
    let mut rest = text.as_ref();
    while let Some(pos) = rest.find("/Type") {
        let after = rest[pos + 5..].trim_start();
        if let Some(after_page) = after.strip_prefix("/Page") {
            let next_char = after_page.chars().next();
            if next_char.map(|c| !c.is_ascii_alphabetic()).unwrap_or(true) {
                count += 1;
            }
        }
        rest = &rest[pos + 5..];
    }
    if count > 0 {
        Some(count)
    } else {
        None
    }
}

pub(crate) fn extract_pdf_text(path: &Path) -> (Option<String>, Vec<String>) {
    let mut warnings = Vec::new();
    if let Some(bin) = platform::find_executable_in_path("pdftotext") {
        let mut cmd = Command::new(bin);
        cmd.args(["-layout"])
            .arg(path)
            .arg("-")
            .env("PATH", platform::resolved_user_path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        platform::configure_command_for_process_tree(&mut cmd);
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout).into_owned();
                if !txt.trim().is_empty() {
                    return (Some(txt), warnings);
                }
            }
        }
    } else {
        warnings.push("未检测到 pdftotext（poppler），正在使用内置轻量 PDF 文本扫描器。".into());
    }

    // Pure-Rust lightweight fallback for uncompressed PDF text operators `(text) Tj`
    if let Ok(bytes) = fs::read(path) {
        if bytes.len() <= 10 * 1024 * 1024 {
            let extracted = extract_simple_pdf_strings(&bytes);
            if !extracted.trim().is_empty() {
                return (Some(extracted), warnings);
            }
        }
    }

    (None, warnings)
}

fn extract_simple_pdf_strings(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'(' {
            let start = i + 1;
            let mut j = start;
            let mut depth = 1usize;
            let mut buf = Vec::new();
            while j < bytes.len() && depth > 0 {
                let b = bytes[j];
                if b == b'\\' && j + 1 < bytes.len() {
                    buf.push(bytes[j + 1]);
                    j += 2;
                    continue;
                }
                if b == b'(' {
                    depth += 1;
                } else if b == b')' {
                    depth -= 1;
                    if depth == 0 {
                        j += 1;
                        break;
                    }
                }
                buf.push(b);
                j += 1;
            }
            // Check if followed shortly by Tj or TJ
            let lookahead_end = (j + 8).min(bytes.len());
            let after = &bytes[j..lookahead_end];
            if after.windows(2).any(|w| w == b"Tj" || w == b"TJ") {
                let s = String::from_utf8_lossy(&buf);
                if s.chars().all(|c| !c.is_control() || c == '\n' || c == '\t') && !s.trim().is_empty() {
                    out.push_str(&s);
                    out.push('\n');
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

// ============================================================================
// 6. Office Documents (DOCX / ODT / EPUB / RTF / DOC)
// ============================================================================

fn extract_office_document(path: &Path, format: &str) -> KernelResult<PreviewPayload> {
    match format {
        "docx" => extract_docx(path),
        "odt" => extract_odt(path),
        "epub" => extract_epub(path),
        "rtf" => extract_rtf(path),
        "doc" => extract_legacy_doc(path),
        _ => extract_docx(path),
    }
}

fn extract_docx(path: &Path) -> KernelResult<PreviewPayload> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| KernelError::InvalidInput(format!("无法解析 DOCX 归档：{e}")))?;

    let mut metadata = HashMap::new();
    if let Ok(mut core_entry) = archive.by_name("docProps/core.xml") {
        let mut core_xml = String::new();
        let _ = core_entry.read_to_string(&mut core_xml);
        parse_ooxml_core_props(&core_xml, &mut metadata);
    }

    let mut doc_xml = String::new();
    {
        let mut doc_entry = archive
            .by_name("word/document.xml")
            .map_err(|e| KernelError::InvalidInput(format!("DOCX 缺少 word/document.xml：{e}")))?;
        doc_entry.read_to_string(&mut doc_xml)?;
    }

    let (markdown_text, html_preview, plain_text, headings) = parse_docx_xml(&doc_xml);
    Ok(PreviewPayload::OfficeDocument {
        format: "docx".into(),
        html_preview,
        markdown_text,
        plain_text,
        headings,
        metadata,
        warnings: Vec::new(),
    })
}

fn parse_ooxml_core_props(xml: &str, out: &mut HashMap<String, String>) {
    let mut reader = XmlReader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut current_key: Option<String> = None;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if matches!(tag.as_str(), "title" | "creator" | "subject" | "modified" | "created") {
                    current_key = Some(tag);
                }
            }
            Ok(Event::Text(e)) => {
                if let (Some(k), Ok(val)) = (&current_key, e.unescape()) {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        out.insert(k.clone(), trimmed.to_string());
                    }
                }
            }
            Ok(Event::End(_)) => current_key = None,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
}

fn parse_docx_xml(xml: &str) -> (String, String, String, Vec<HeadingItem>) {
    let mut reader = XmlReader::from_str(xml);
    let mut buf = Vec::new();

    let mut md_lines: Vec<String> = Vec::new();
    let mut html_lines: Vec<String> = Vec::new();
    let mut plain_lines: Vec<String> = Vec::new();
    let mut headings: Vec<HeadingItem> = Vec::new();

    let mut in_tbl = false;
    let mut current_table: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut current_cell_paras: Vec<String> = Vec::new();

    let mut in_p = false;
    let mut p_text = String::new();
    let mut p_heading_level: Option<u8> = None;
    let mut p_is_list = false;
    let mut in_t = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = e.local_name();
                match name.as_ref() {
                    b"tbl" => {
                        in_tbl = true;
                        current_table.clear();
                    }
                    b"tr" if in_tbl => {
                        current_row.clear();
                    }
                    b"tc" if in_tbl => {
                        current_cell_paras.clear();
                    }
                    b"p" => {
                        in_p = true;
                        p_text.clear();
                        p_heading_level = None;
                        p_is_list = false;
                    }
                    b"t" if in_p => {
                        in_t = true;
                    }
                    b"numPr" if in_p => {
                        p_is_list = true;
                    }
                    b"pStyle" if in_p => {
                        if let Some(lvl) = extract_docx_heading_level(&e) {
                            p_heading_level = Some(lvl);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let name = e.local_name();
                match name.as_ref() {
                    b"pStyle" if in_p => {
                        if let Some(lvl) = extract_docx_heading_level(&e) {
                            p_heading_level = Some(lvl);
                        }
                    }
                    b"numPr" if in_p => {
                        p_is_list = true;
                    }
                    b"br" if in_p => {
                        p_text.push('\n');
                    }
                    b"tab" if in_p => {
                        p_text.push('\t');
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(e)) if in_t => {
                if let Ok(t) = e.unescape() {
                    p_text.push_str(&t);
                }
            }
            Ok(Event::End(e)) => {
                let name = e.local_name();
                match name.as_ref() {
                    b"t" => in_t = false,
                    b"p" => {
                        in_p = false;
                        let cleaned = p_text.trim().to_string();
                        if in_tbl {
                            if !cleaned.is_empty() {
                                current_cell_paras.push(cleaned);
                            }
                        } else if !cleaned.is_empty() {
                            if let Some(lvl) = p_heading_level {
                                let hashes = "#".repeat(lvl as usize);
                                let anchor = slugify(&cleaned, headings.len());
                                headings.push(HeadingItem {
                                    level: lvl,
                                    text: cleaned.clone(),
                                    anchor: anchor.clone(),
                                    line: None,
                                });
                                md_lines.push(format!("{hashes} {cleaned}"));
                                md_lines.push(String::new());
                                html_lines.push(format!(
                                    "<h{lvl} id=\"{}\">{}</h{lvl}>",
                                    escape_html(&anchor),
                                    escape_html(&cleaned)
                                ));
                                plain_lines.push(cleaned);
                            } else if p_is_list {
                                md_lines.push(format!("- {cleaned}"));
                                html_lines.push(format!("<p>• {}</p>", escape_html(&cleaned)));
                                plain_lines.push(format!("- {cleaned}"));
                            } else {
                                md_lines.push(cleaned.clone());
                                md_lines.push(String::new());
                                html_lines.push(format!("<p>{}</p>", escape_html(&cleaned)));
                                plain_lines.push(cleaned);
                            }
                        }
                    }
                    b"tc" if in_tbl => {
                        current_row.push(current_cell_paras.join(" / "));
                        current_cell_paras.clear();
                    }
                    b"tr" if in_tbl => {
                        if !current_row.is_empty() {
                            current_table.push(std::mem::take(&mut current_row));
                        }
                    }
                    b"tbl" if in_tbl => {
                        in_tbl = false;
                        render_table_blocks(&current_table, &mut md_lines, &mut html_lines, &mut plain_lines);
                        current_table.clear();
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    (
        md_lines.join("\n").trim().to_string(),
        html_lines.join("\n"),
        plain_lines.join("\n"),
        headings,
    )
}

fn extract_docx_heading_level(e: &quick_xml::events::BytesStart<'_>) -> Option<u8> {
    for attr in e.attributes().flatten() {
        if attr.key.local_name().as_ref() == b"val" {
            let val = String::from_utf8_lossy(&attr.value).to_lowercase();
            if val == "title" {
                return Some(1);
            }
            if val == "subtitle" {
                return Some(2);
            }
            if let Some(rest) = val.strip_prefix("heading") {
                let digits: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
                if let Ok(n) = digits.parse::<u8>() {
                    return Some(n.clamp(1, 6));
                }
            }
            if let Ok(n) = val.parse::<u8>() {
                if (1..=6).contains(&n) {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn render_table_blocks(
    table: &[Vec<String>],
    md_lines: &mut Vec<String>,
    html_lines: &mut Vec<String>,
    plain_lines: &mut Vec<String>,
) {
    if table.is_empty() {
        return;
    }
    let col_count = table.iter().map(|r| r.len()).max().unwrap_or(0);
    if col_count == 0 {
        return;
    }

    let mut html = String::from("<table>");
    for (r_idx, row) in table.iter().enumerate() {
        let padded: Vec<String> = (0..col_count)
            .map(|c| row.get(c).cloned().unwrap_or_default())
            .collect();
        let md_cells: Vec<String> = padded
            .iter()
            .map(|c| c.replace('|', "\\|").replace('\n', " "))
            .collect();
        md_lines.push(format!("| {} |", md_cells.join(" | ")));
        if r_idx == 0 {
            let sep: Vec<&str> = vec!["---"; col_count];
            md_lines.push(format!("| {} |", sep.join(" | ")));
        }
        plain_lines.push(padded.join("\t"));

        html.push_str("<tr>");
        let tag = if r_idx == 0 { "th" } else { "td" };
        for cell in &padded {
            html.push_str(&format!("<{tag}>{}</{tag}>", escape_html(cell)));
        }
        html.push_str("</tr>");
    }
    html.push_str("</table>");
    md_lines.push(String::new());
    html_lines.push(html);
}

fn extract_odt(path: &Path) -> KernelResult<PreviewPayload> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| KernelError::InvalidInput(format!("无法解析 ODT 归档：{e}")))?;
    let mut content_xml = String::new();
    {
        let mut entry = archive
            .by_name("content.xml")
            .map_err(|e| KernelError::InvalidInput(format!("ODT 缺少 content.xml：{e}")))?;
        entry.read_to_string(&mut content_xml)?;
    }

    let mut reader = XmlReader::from_str(&content_xml);
    let mut buf = Vec::new();
    let mut md_lines = Vec::new();
    let mut html_lines = Vec::new();
    let mut plain_lines = Vec::new();
    let mut headings = Vec::new();
    let mut cur_text = String::new();
    let mut cur_heading_level: Option<u8> = None;
    let mut in_text_block = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"h" => {
                    in_text_block = true;
                    cur_text.clear();
                    let mut lvl = 1u8;
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"outline-level" {
                            if let Ok(n) = String::from_utf8_lossy(&attr.value).parse::<u8>() {
                                lvl = n.clamp(1, 6);
                            }
                        }
                    }
                    cur_heading_level = Some(lvl);
                }
                b"p" => {
                    in_text_block = true;
                    cur_text.clear();
                    cur_heading_level = None;
                }
                _ => {}
            },
            Ok(Event::Text(e)) if in_text_block => {
                if let Ok(t) = e.unescape() {
                    cur_text.push_str(&t);
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"h" | b"p" => {
                    in_text_block = false;
                    let trimmed = cur_text.trim().to_string();
                    if !trimmed.is_empty() {
                        if let Some(lvl) = cur_heading_level {
                            let anchor = slugify(&trimmed, headings.len());
                            headings.push(HeadingItem {
                                level: lvl,
                                text: trimmed.clone(),
                                anchor: anchor.clone(),
                                line: None,
                            });
                            md_lines.push(format!("{} {trimmed}\n", "#".repeat(lvl as usize)));
                            html_lines.push(format!("<h{lvl}>{}</h{lvl}>", escape_html(&trimmed)));
                        } else {
                            md_lines.push(format!("{trimmed}\n"));
                            html_lines.push(format!("<p>{}</p>", escape_html(&trimmed)));
                        }
                        plain_lines.push(trimmed);
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    Ok(PreviewPayload::OfficeDocument {
        format: "odt".into(),
        html_preview: html_lines.join("\n"),
        markdown_text: md_lines.join("\n").trim().to_string(),
        plain_text: plain_lines.join("\n"),
        headings,
        metadata: HashMap::new(),
        warnings: Vec::new(),
    })
}

fn extract_epub(path: &Path) -> KernelResult<PreviewPayload> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| KernelError::InvalidInput(format!("无法解析 EPUB 归档：{e}")))?;

    let mut html_names: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            let lower = name.to_lowercase();
            if lower.ends_with(".xhtml") || lower.ends_with(".html") || lower.ends_with(".htm") {
                html_names.push(name);
            }
        }
    }
    html_names.sort();

    let mut plain_parts = Vec::new();
    let mut md_parts = Vec::new();
    for name in html_names.iter().take(60) {
        if let Ok(mut entry) = archive.by_name(name) {
            let mut content = String::new();
            let _ = entry.read_to_string(&mut content);
            let stripped = strip_html_tags(&content);
            if !stripped.trim().is_empty() {
                md_parts.push(stripped.clone());
                plain_parts.push(stripped);
            }
        }
    }
    let combined = md_parts.join("\n\n");
    let html_preview = combined
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| format!("<p>{}</p>", escape_html(l)))
        .collect::<Vec<_>>()
        .join("\n");

    Ok(PreviewPayload::OfficeDocument {
        format: "epub".into(),
        html_preview,
        markdown_text: combined.clone(),
        plain_text: plain_parts.join("\n\n"),
        headings: extract_markdown_headings(&combined, "markdown"),
        metadata: HashMap::new(),
        warnings: Vec::new(),
    })
}

fn extract_rtf(path: &Path) -> KernelResult<PreviewPayload> {
    let mut warnings = Vec::new();

    // Try macOS textutil first when on macOS
    #[cfg(target_os = "macos")]
    if let Some(bin) = platform::find_executable_in_path("textutil") {
        let mut cmd = Command::new(bin);
        cmd.args(["-convert", "txt", "-stdout"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout).into_owned();
                return Ok(plain_text_to_office_payload("rtf", txt, warnings));
            }
        }
    }

    // Cross-platform fallback: pure-Rust RTF control-word stripper
    let raw = fs::read_to_string(path).unwrap_or_else(|_| {
        fs::read(path)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    });
    let stripped = strip_rtf_basic(&raw);
    if stripped.trim().is_empty() {
        warnings.push("RTF 文本内容为空或使用了复杂嵌套编码。".into());
    }
    Ok(plain_text_to_office_payload("rtf", stripped, warnings))
}

fn extract_legacy_doc(path: &Path) -> KernelResult<PreviewPayload> {
    let mut warnings = Vec::new();
    #[cfg(target_os = "macos")]
    if let Some(bin) = platform::find_executable_in_path("textutil") {
        let mut cmd = Command::new(bin);
        cmd.args(["-convert", "txt", "-stdout"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout).into_owned();
                return Ok(plain_text_to_office_payload("doc", txt, warnings));
            }
        }
    }

    if let Some(bin) = platform::find_executable_in_path("antiword") {
        let mut cmd = Command::new(bin);
        cmd.arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout).into_owned();
                return Ok(plain_text_to_office_payload("doc", txt, warnings));
            }
        }
    }

    warnings.push(
        "当前系统缺少旧版 .doc 文本提取引擎（macOS 依赖 textutil，跨平台可安装 LibreOffice 或转换至 .docx）。"
            .into(),
    );
    Ok(plain_text_to_office_payload("doc", String::new(), warnings))
}

fn plain_text_to_office_payload(
    format: &str,
    plain_text: String,
    warnings: Vec<String>,
) -> PreviewPayload {
    let html_preview = plain_text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| format!("<p>{}</p>", escape_html(l)))
        .collect::<Vec<_>>()
        .join("\n");
    PreviewPayload::OfficeDocument {
        format: format.to_string(),
        html_preview,
        markdown_text: plain_text.clone(),
        plain_text,
        headings: Vec::new(),
        metadata: HashMap::new(),
        warnings,
    }
}

fn strip_rtf_basic(rtf: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = rtf.chars().collect();
    let mut i = 0;
    let mut depth = 0usize;
    let mut skip_group = false;
    let mut skip_depth = 0usize;

    while i < chars.len() {
        let c = chars[i];
        match c {
            '{' => {
                depth += 1;
                // Detect header destination groups like {\fonttbl ...}, {\colortbl ...}, {\*\...}
                let lookahead: String = chars[i + 1..(i + 14).min(chars.len())].iter().collect();
                if !skip_group
                    && (lookahead.starts_with("\\*")
                        || lookahead.starts_with("\\fonttbl")
                        || lookahead.starts_with("\\colortbl")
                        || lookahead.starts_with("\\stylesheet")
                        || lookahead.starts_with("\\info"))
                {
                    skip_group = true;
                    skip_depth = depth;
                }
                i += 1;
            }
            '}' => {
                if skip_group && depth == skip_depth {
                    skip_group = false;
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                let next = chars[i];
                if matches!(next, '\\' | '{' | '}') {
                    if !skip_group {
                        out.push(next);
                    }
                    i += 1;
                } else if next == '\'' && i + 2 < chars.len() {
                    // Hex escape \'xx
                    let hex_str: String = chars[i + 1..i + 3].iter().collect();
                    if let Ok(byte) = u8::from_str_radix(&hex_str, 16) {
                        if !skip_group && byte >= 0x20 {
                            out.push(byte as char);
                        }
                    }
                    i += 3;
                } else {
                    let start = i;
                    while i < chars.len() && chars[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word: String = chars[start..i].iter().collect();
                    // Consume optional signed numeric parameter
                    let num_start = i;
                    if i < chars.len() && (chars[i] == '-' || chars[i].is_ascii_digit()) {
                        i += 1;
                        while i < chars.len() && chars[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                    let num_str: String = chars[num_start..i].iter().collect();
                    if i < chars.len() && chars[i] == ' ' {
                        i += 1;
                    }
                    if !skip_group {
                        if word == "par" || word == "line" {
                            out.push('\n');
                        } else if word == "tab" {
                            out.push('\t');
                        } else if word == "u" {
                            if let Ok(cp) = num_str.parse::<i32>() {
                                let uval = if cp < 0 { (cp + 65536) as u32 } else { cp as u32 };
                                if let Some(ch) = char::from_u32(uval) {
                                    out.push(ch);
                                }
                                // Skip replacement '?' char
                                if i < chars.len() && chars[i] == '?' {
                                    i += 1;
                                }
                            }
                        }
                    }
                }
            }
            '\r' | '\n' => {
                i += 1;
            }
            other => {
                if !skip_group {
                    out.push(other);
                }
                i += 1;
            }
        }
    }
    out.trim().to_string()
}

fn strip_html_tags(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag_name = String::new();
    for ch in html.chars() {
        if ch == '<' {
            in_tag = true;
            tag_name.clear();
        } else if ch == '>' {
            in_tag = false;
            let low = tag_name.trim().to_lowercase();
            if low.starts_with("/p")
                || low.starts_with("/div")
                || low.starts_with("/h")
                || low.starts_with("br")
                || low.starts_with("/li")
            {
                out.push('\n');
            }
        } else if in_tag {
            if tag_name.len() < 16 {
                tag_name.push(ch);
            }
        } else {
            out.push(ch);
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
}

// ============================================================================
// 7. Spreadsheets (XLSX / XLS / ODS via calamine)
// ============================================================================

fn extract_spreadsheet(
    path: &Path,
    format: &str,
    options: &PreviewOptions,
) -> KernelResult<PreviewPayload> {
    let max_rows = options.max_rows.unwrap_or(DEFAULT_MAX_SHEET_ROWS).clamp(10, 5000);
    let mut workbook = open_workbook_auto(path)
        .map_err(|e| KernelError::InvalidInput(format!("无法读取电子表格：{e}")))?;

    let mut sheets = Vec::new();
    let sheet_names = workbook.sheet_names().to_vec();

    for name in sheet_names {
        if let Some(filter) = options.sheet_name.as_deref() {
            if !filter.is_empty() && filter != name {
                continue;
            }
        }
        if let Ok(range) = workbook.worksheet_range(&name) {
            let mut all_rows: Vec<Vec<String>> = Vec::new();
            for row in range.rows() {
                let cells: Vec<String> = row.iter().map(|c| c.to_string()).collect();
                if cells.iter().any(|c| !c.trim().is_empty()) {
                    all_rows.push(cells);
                }
            }
            let (columns, data_rows) = if let Some((first, rest)) = all_rows.split_first() {
                (first.clone(), rest.to_vec())
            } else {
                (Vec::new(), Vec::new())
            };
            let total_rows = data_rows.len();
            let truncated = total_rows > max_rows;
            let rows = data_rows.into_iter().take(max_rows).collect();
            sheets.push(SpreadsheetSheet {
                name,
                columns,
                rows,
                total_rows,
                truncated,
            });
        }
    }

    Ok(PreviewPayload::Spreadsheet {
        format: format.to_string(),
        sheets,
    })
}

// ============================================================================
// 8. Presentations (PPTX / PPT)
// ============================================================================

fn extract_presentation(
    path: &Path,
    format: &str,
    _bridge: &PreviewHttpBridge,
) -> KernelResult<PreviewPayload> {
    let mut warnings = Vec::new();
    if format == "ppt" {
        warnings.push("旧版 .ppt 二进制格式仅支持外部转换或用 PowerPoint/LibreOffice 打开。".into());
        return Ok(PreviewPayload::Presentation {
            format: "ppt".into(),
            slides: Vec::new(),
            pdf_preview_url: None,
            warnings,
        });
    }

    let slides = extract_pptx_slides(path)?;
    Ok(PreviewPayload::Presentation {
        format: "pptx".into(),
        slides,
        pdf_preview_url: None,
        warnings,
    })
}

fn extract_pptx_slides(path: &Path) -> KernelResult<Vec<PresentationSlide>> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| KernelError::InvalidInput(format!("无法解析 PPTX 归档：{e}")))?;

    let mut slide_files: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            if let Some(rest) = name.strip_prefix("ppt/slides/slide") {
                if let Some(num_str) = rest.strip_suffix(".xml") {
                    if let Ok(idx) = num_str.parse::<usize>() {
                        slide_files.push((idx, name));
                    }
                }
            }
        }
    }
    slide_files.sort_by_key(|(idx, _)| *idx);

    let mut slides = Vec::new();
    for (idx, name) in slide_files {
        if let Ok(mut entry) = archive.by_name(&name) {
            let mut xml = String::new();
            let _ = entry.read_to_string(&mut xml);
            let (title, texts) = parse_pptx_slide_xml(&xml, idx);
            slides.push(PresentationSlide {
                index: idx,
                title,
                texts,
            });
        }
    }
    Ok(slides)
}

fn parse_pptx_slide_xml(xml: &str, index: usize) -> (String, Vec<String>) {
    let mut reader = XmlReader::from_str(xml);
    let mut buf = Vec::new();
    let mut in_sp = false;
    let mut sp_is_title = false;
    let mut in_p = false;
    let mut in_t = false;
    let mut cur_p = String::new();
    let mut title = String::new();
    let mut texts = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"sp" => {
                    in_sp = true;
                    sp_is_title = false;
                }
                b"ph" if in_sp => {
                    if is_title_placeholder(&e) {
                        sp_is_title = true;
                    }
                }
                b"p" if in_sp => {
                    in_p = true;
                    cur_p.clear();
                }
                b"t" if in_p => in_t = true,
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if in_sp && e.local_name().as_ref() == b"ph" && is_title_placeholder(&e) {
                    sp_is_title = true;
                }
            }
            Ok(Event::Text(e)) if in_t => {
                if let Ok(t) = e.unescape() {
                    cur_p.push_str(&t);
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"t" => in_t = false,
                b"p" if in_p => {
                    in_p = false;
                    let cleaned = cur_p.trim().to_string();
                    if !cleaned.is_empty() {
                        if sp_is_title && title.is_empty() {
                            title = cleaned;
                        } else {
                            texts.push(cleaned);
                        }
                    }
                }
                b"sp" => {
                    in_sp = false;
                    sp_is_title = false;
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    if title.is_empty() {
        title = format!("第 {index} 页");
    }
    (title, texts)
}

fn is_title_placeholder(e: &quick_xml::events::BytesStart<'_>) -> bool {
    for attr in e.attributes().flatten() {
        if attr.key.local_name().as_ref() == b"type" {
            let v = String::from_utf8_lossy(&attr.value).to_lowercase();
            if v == "title" || v == "ctrtitle" {
                return true;
            }
        }
    }
    false
}

// ============================================================================
// 9. Images & SVG
// ============================================================================

fn extract_image(
    path: &Path,
    mime: &str,
    is_svg: bool,
    project_bridge_scope: Option<(&str, &Path)>,
    bridge: &PreviewHttpBridge,
) -> KernelResult<PreviewPayload> {
    let preview_url = register_preview_url(path, project_bridge_scope, bridge, None)?;
    let byte_size = fs::metadata(path)?.len();
    let (width, height) = if is_svg {
        (None, None)
    } else {
        read_image_dimensions(path).unwrap_or((None, None))
    };
    let raw_svg = if is_svg {
        read_text_capped(path, MAX_CODE_BYTES).ok().map(|(s, _)| s)
    } else {
        None
    };

    Ok(PreviewPayload::Image {
        preview_url,
        width,
        height,
        mime: mime.to_string(),
        byte_size,
        raw_svg,
    })
}

fn read_image_dimensions(path: &Path) -> Option<(Option<u32>, Option<u32>)> {
    let mut f = File::open(path).ok()?;
    let mut head = vec![0u8; 65_536];
    let n = f.read(&mut head).ok()?;
    head.truncate(n);

    // PNG
    if head.len() >= 24 && head.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes([head[16], head[17], head[18], head[19]]);
        let h = u32::from_be_bytes([head[20], head[21], head[22], head[23]]);
        return Some((Some(w), Some(h)));
    }
    // GIF
    if head.len() >= 10 && (head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes([head[6], head[7]]) as u32;
        let h = u16::from_le_bytes([head[8], head[9]]) as u32;
        return Some((Some(w), Some(h)));
    }
    // BMP
    if head.len() >= 26 && head.starts_with(b"BM") {
        let w = i32::from_le_bytes([head[18], head[19], head[20], head[21]]).unsigned_abs();
        let h = i32::from_le_bytes([head[22], head[23], head[24], head[25]]).unsigned_abs();
        return Some((Some(w), Some(h)));
    }
    // JPEG SOF0 / SOF2
    if head.len() >= 4 && head[0] == 0xFF && head[1] == 0xD8 {
        let mut i = 2;
        while i + 9 < head.len() {
            if head[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = head[i + 1];
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            let seg_len = u16::from_be_bytes([head[i + 2], head[i + 3]]) as usize;
            if matches!(marker, 0xC0..=0xC2) && i + 9 < head.len() {
                let h = u16::from_be_bytes([head[i + 5], head[i + 6]]) as u32;
                let w = u16::from_be_bytes([head[i + 7], head[i + 8]]) as u32;
                return Some((Some(w), Some(h)));
            }
            if seg_len < 2 {
                break;
            }
            i += 2 + seg_len;
        }
    }
    None
}

// ============================================================================
// 10. Hardware Firmware: Hex Dump (BIN / Intel HEX / SREC)
// ============================================================================

fn extract_hex_dump(
    path: &Path,
    format: &str,
    options: &PreviewOptions,
) -> KernelResult<PreviewPayload> {
    let offset = options.hex_offset.unwrap_or(0);
    let length = options.hex_length.unwrap_or(DEFAULT_HEX_LENGTH).clamp(256, 65_536);

    if format == "hex" || format == "ihex" {
        if let Ok(raw) = fs::read_to_string(path) {
            if let Some((decoded, base_addr, summary)) = parse_intel_hex(&raw) {
                let total = decoded.len() as u64;
                let start = (offset as usize).min(decoded.len());
                let end = (start + length).min(decoded.len());
                let slice = &decoded[start..end];
                let lines = format_hex_lines(slice, base_addr + start as u64);
                return Ok(PreviewPayload::HexDump {
                    format: "intel-hex".into(),
                    offset: start as u64,
                    length: slice.len(),
                    total_bytes: total,
                    lines,
                    summary: Some(summary),
                });
            }
        }
    }

    let total_bytes = fs::metadata(path)?.len();
    let mut file = File::open(path)?;
    let clamped_offset = offset.min(total_bytes);
    file.seek(SeekFrom::Start(clamped_offset))?;
    let mut buf = vec![0u8; length];
    let n = file.read(&mut buf)?;
    buf.truncate(n);

    let lines = format_hex_lines(&buf, clamped_offset);
    Ok(PreviewPayload::HexDump {
        format: format.to_string(),
        offset: clamped_offset,
        length: n,
        total_bytes,
        lines,
        summary: Some(format!("原始二进制映像 · 总体积 {total_bytes} 字节")),
    })
}

fn format_hex_lines(bytes: &[u8], base_addr: u64) -> Vec<HexLine> {
    let mut lines = Vec::with_capacity(bytes.len().div_ceil(16));
    for (idx, chunk) in bytes.chunks(16).enumerate() {
        let addr = base_addr + (idx * 16) as u64;
        let hex_parts: Vec<String> = chunk.iter().map(|b| format!("{b:02X}")).collect();
        let ascii: String = chunk
            .iter()
            .map(|&b| if (0x20..=0x7E).contains(&b) { b as char } else { '.' })
            .collect();
        lines.push(HexLine {
            address: format!("0x{addr:08X}"),
            hex_bytes: hex_parts.join(" "),
            ascii,
        });
    }
    lines
}

fn parse_intel_hex(raw: &str) -> Option<(Vec<u8>, u64, String)> {
    let mut records = 0usize;
    let mut upper_addr: u64 = 0;
    let mut min_addr: Option<u64> = None;
    let mut max_addr: u64 = 0;
    let mut chunks: Vec<(u64, Vec<u8>)> = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(hex) = trimmed.strip_prefix(':') else {
            continue;
        };
        if hex.len() < 10 {
            continue;
        }
        let byte_count = u8::from_str_radix(&hex[0..2], 16).ok()? as usize;
        let addr16 = u16::from_str_radix(&hex[2..6], 16).ok()? as u64;
        let rec_type = u8::from_str_radix(&hex[6..8], 16).ok()?;
        if hex.len() < 8 + byte_count * 2 + 2 {
            continue;
        }
        records += 1;
        match rec_type {
            0x00 => {
                let mut data = Vec::with_capacity(byte_count);
                for i in 0..byte_count {
                    let b = u8::from_str_radix(&hex[8 + i * 2..10 + i * 2], 16).ok()?;
                    data.push(b);
                }
                let full_addr = upper_addr + addr16;
                min_addr = Some(min_addr.map_or(full_addr, |m| m.min(full_addr)));
                max_addr = max_addr.max(full_addr + byte_count as u64);
                chunks.push((full_addr, data));
            }
            0x02 if byte_count == 2 => {
                let seg = u16::from_str_radix(&hex[8..12], 16).ok()? as u64;
                upper_addr = seg << 4;
            }
            0x04 if byte_count == 2 => {
                let hi = u16::from_str_radix(&hex[8..12], 16).ok()? as u64;
                upper_addr = hi << 16;
            }
            0x01 => break,
            _ => {}
        }
    }

    let base = min_addr?;
    let span = (max_addr.saturating_sub(base)).min(2 * 1024 * 1024) as usize;
    let mut image = vec![0xFFu8; span];
    let mut total_data = 0usize;
    for (addr, data) in chunks {
        total_data += data.len();
        let rel = addr.saturating_sub(base) as usize;
        for (i, b) in data.into_iter().enumerate() {
            if rel + i < image.len() {
                image[rel + i] = b;
            }
        }
    }

    let summary = format!(
        "Intel HEX · {records} 条记录 · 有效载荷 {total_data} 字节 · 地址范围 0x{base:08X}–0x{max_addr:08X}"
    );
    Some((image, base, summary))
}

// ============================================================================
// 11. Hardware Firmware: ELF Parser (goblin, zero external deps)
// ============================================================================

pub fn extract_elf(path: &Path) -> KernelResult<PreviewPayload> {
    let bytes = fs::read(path)?;
    let elf = goblin::elf::Elf::parse(&bytes)
        .map_err(|e| KernelError::InvalidInput(format!("无法解析 ELF 文件：{e}")))?;

    let arch = goblin::elf::header::machine_to_str(elf.header.e_machine).to_string();
    let endian = if elf.little_endian {
        "Little-Endian".to_string()
    } else {
        "Big-Endian".to_string()
    };
    let bits = if elf.is_64 { 64 } else { 32 };
    let elf_type = goblin::elf::header::et_to_str(elf.header.e_type).to_string();
    let entry_point = format!("0x{:08X}", elf.entry);

    use goblin::elf::section_header::{SHF_ALLOC, SHF_EXECINSTR, SHF_WRITE, SHT_NOBITS};

    let mut sections = Vec::new();
    let mut flash_bytes = 0u64;
    let mut ram_bytes = 0u64;

    for sh in &elf.section_headers {
        let name = elf.shdr_strtab.get_at(sh.sh_name).unwrap_or("").to_string();
        if name.is_empty() && sh.sh_size == 0 {
            continue;
        }
        let is_alloc = (sh.sh_flags as u32 & SHF_ALLOC) != 0;
        let is_write = (sh.sh_flags as u32 & SHF_WRITE) != 0;
        let is_exec = (sh.sh_flags as u32 & SHF_EXECINSTR) != 0;
        let is_nobits = sh.sh_type == SHT_NOBITS;

        let mut flag_str = String::new();
        if is_alloc {
            flag_str.push('A');
        }
        if is_write {
            flag_str.push('W');
        }
        if is_exec {
            flag_str.push('X');
        }

        let region = if is_alloc && is_write && is_nobits {
            ram_bytes += sh.sh_size;
            "RAM (BSS)"
        } else if is_alloc && is_write {
            // Initialized data occupies both Flash (LMA) and RAM (VMA)
            flash_bytes += sh.sh_size;
            ram_bytes += sh.sh_size;
            "Flash + RAM"
        } else if is_alloc && !is_nobits {
            flash_bytes += sh.sh_size;
            "Flash"
        } else {
            "Debug / Meta"
        };

        sections.push(ElfSection {
            name,
            address: format!("0x{:08X}", sh.sh_addr),
            size: sh.sh_size,
            flags: flag_str,
            region: region.to_string(),
        });
    }

    let mut symbols: Vec<ElfSymbol> = elf
        .syms
        .iter()
        .filter(|sym| sym.st_size > 0)
        .filter_map(|sym| {
            let name = elf.strtab.get_at(sym.st_name)?.to_string();
            if name.is_empty() {
                return None;
            }
            Some(ElfSymbol {
                name,
                address: format!("0x{:08X}", sym.st_value),
                size: sym.st_size,
                kind: goblin::elf::sym::type_to_str(sym.st_type()).to_string(),
            })
        })
        .collect();
    symbols.sort_by_key(|a| std::cmp::Reverse(a.size));
    symbols.truncate(40);

    Ok(PreviewPayload::ElfSummary {
        arch,
        endian,
        bits,
        elf_type,
        entry_point,
        sections,
        flash_bytes,
        ram_bytes,
        top_symbols: symbols,
    })
}

// ============================================================================
// 12. STM32CubeMX `.ioc` Parser
// ============================================================================

fn extract_stm32_ioc(path: &Path) -> KernelResult<PreviewPayload> {
    let (raw_text, _) = read_text_capped(path, MAX_CODE_BYTES)?;
    let mut mcu_name = String::new();
    let mut mcu_family = String::new();
    let mut project_name = String::new();
    let mut peripherals: Vec<String> = Vec::new();
    let mut pin_map: BTreeMap<String, IocPin> = BTreeMap::new();

    for line in raw_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "Mcu.Name" | "Mcu.UserName" if mcu_name.is_empty() => mcu_name = val.to_string(),
            "Mcu.Family" => mcu_family = val.to_string(),
            "ProjectManager.ProjectName" => project_name = val.to_string(),
            _ if key.starts_with("Mcu.IP") && key[6..].chars().all(|c| c.is_ascii_digit()) => {
                if !val.is_empty() && !peripherals.iter().any(|p| p == val) {
                    peripherals.push(val.to_string());
                }
            }
            _ => {
                if let Some((pin_raw, prop)) = key.split_once('.') {
                    if looks_like_mcu_pin(pin_raw) {
                        let pin_key = pin_raw.replace("\\", "");
                        let entry = pin_map.entry(pin_key.clone()).or_insert_with(|| IocPin {
                            pin: pin_key,
                            signal: String::new(),
                            mode: String::new(),
                            label: String::new(),
                        });
                        match prop {
                            "Signal" => entry.signal = val.to_string(),
                            "Mode" => entry.mode = val.to_string(),
                            "GPIO_Label" => entry.label = val.to_string(),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    peripherals.sort();
    let pins: Vec<IocPin> = pin_map
        .into_values()
        .filter(|p| !p.signal.is_empty() || !p.label.is_empty() || !p.mode.is_empty())
        .collect();

    Ok(PreviewPayload::Stm32Ioc {
        mcu_name: if mcu_name.is_empty() { "Unknown MCU".into() } else { mcu_name },
        mcu_family: if mcu_family.is_empty() { "STM32".into() } else { mcu_family },
        project_name,
        pins,
        peripherals,
        raw_text,
    })
}

fn looks_like_mcu_pin(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 3
        && bytes[0] == b'P'
        && bytes[1].is_ascii_uppercase()
        && bytes[2].is_ascii_digit()
}

// ============================================================================
// 13. Hardware CAD (Gerber / KiCad)
// ============================================================================

fn extract_hardware_cad(path: &Path, format: &str) -> KernelResult<PreviewPayload> {
    let (raw_text, truncated) = read_text_capped(path, MAX_CODE_BYTES)?;
    let mut metadata = HashMap::new();
    let mut layers = Vec::new();

    if format.starts_with("kicad_") {
        let mut symbols = 0usize;
        let mut footprints = 0usize;
        for line in raw_text.lines() {
            let t = line.trim();
            if t.starts_with("(version ") {
                metadata.insert("version".into(), t.trim_matches(&['(', ')'][..]).to_string());
            } else if t.starts_with("(generator ") {
                metadata.insert("generator".into(), t.trim_matches(&['(', ')'][..]).to_string());
            } else if t.starts_with("(symbol ") {
                symbols += 1;
            } else if t.starts_with("(footprint ") {
                footprints += 1;
            } else if t.contains("F.Cu") || t.contains("B.Cu") || t.contains("Edge.Cuts") {
                for l in ["F.Cu", "B.Cu", "In1.Cu", "In2.Cu", "F.SilkS", "B.SilkS", "Edge.Cuts"] {
                    if t.contains(l) && !layers.iter().any(|x| x == l) {
                        layers.push(l.to_string());
                    }
                }
            }
        }
        metadata.insert("symbols".into(), symbols.to_string());
        metadata.insert("footprints".into(), footprints.to_string());
        let summary = format!(
            "KiCad 文件 ({format}) · 检测到 {symbols} 个符号 / {footprints} 个封装 · {} 个关键层",
            layers.len()
        );
        return Ok(PreviewPayload::HardwareCad {
            format: format.to_string(),
            summary,
            layers,
            metadata,
            raw_text,
            truncated,
            svg_preview_url: None,
        });
    }

    // Gerber / Excellon drill metadata
    let mut apertures = 0usize;
    for line in raw_text.lines() {
        let t = line.trim();
        if t.starts_with("%TF.FileFunction,") {
            let val = t.trim_start_matches("%TF.FileFunction,").trim_end_matches("*%");
            metadata.insert("FileFunction".into(), val.to_string());
            layers.push(val.to_string());
        } else if t.starts_with("%MO") {
            metadata.insert("Units".into(), if t.contains("MM") { "mm" } else { "inch" }.into());
        } else if t.starts_with("%LN") {
            let ln = t.trim_start_matches("%LN").trim_end_matches("*%");
            layers.push(ln.to_string());
        } else if t.starts_with("%ADD") {
            apertures += 1;
        }
    }
    metadata.insert("Apertures".into(), apertures.to_string());
    let summary = format!(
        "Gerber / 制造文件 ({format}) · {apertures} 个光圈定义 · 单位 {}",
        metadata.get("Units").map(String::as_str).unwrap_or("未知")
    );

    Ok(PreviewPayload::HardwareCad {
        format: format.to_string(),
        summary,
        layers,
        metadata,
        raw_text,
        truncated,
        svg_preview_url: None,
    })
}

// ============================================================================
// 14. SQLite Read-Only Inspector (SQLITE_OPEN_READ_ONLY)
// ============================================================================

fn extract_sqlite(path: &Path, options: &PreviewOptions) -> KernelResult<PreviewPayload> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| KernelError::InvalidInput(format!("无法只读打开 SQLite 数据库：{e}")))?;

    let mut stmt = conn
        .prepare(
            "SELECT name, type FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .map_err(|e| KernelError::Storage(e.to_string()))?;

    let raw_tables: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
        .map_err(|e| KernelError::Storage(e.to_string()))?
        .filter_map(Result::ok)
        .collect();

    let mut tables = Vec::new();
    for (name, kind) in raw_tables {
        let escaped = quote_sql_ident(&name);
        let count: usize = conn
            .query_row(&format!("SELECT COUNT(*) FROM {escaped}"), [], |r| r.get::<_, i64>(0))
            .map(|n| n.max(0) as usize)
            .unwrap_or(0);
        tables.push(SqliteTableInfo {
            name,
            kind,
            row_count: count,
        });
    }

    let active_table = options
        .sqlite_table
        .as_deref()
        .filter(|t| tables.iter().any(|info| info.name == *t))
        .map(ToOwned::to_owned)
        .or_else(|| tables.first().map(|t| t.name.clone()));

    let offset = options.sqlite_offset.unwrap_or(0);
    let mut columns = Vec::new();
    let mut rows = Vec::new();
    let mut total_rows = 0usize;

    if let Some(ref tbl) = active_table {
        total_rows = tables
            .iter()
            .find(|t| &t.name == tbl)
            .map(|t| t.row_count)
            .unwrap_or(0);
        let escaped = quote_sql_ident(tbl);
        let query = format!("SELECT * FROM {escaped} LIMIT {DEFAULT_SQLITE_LIMIT} OFFSET {offset}");
        if let Ok(mut q) = conn.prepare(&query) {
            columns = q.column_names().map(|s| s.to_string()).collect();
            let col_len = columns.len();
            if let Ok(mapped) = q.query_map([], |r| {
                let mut row_vals = Vec::with_capacity(col_len);
                for i in 0..col_len {
                    let s = match r.get_ref(i) {
                        Ok(rusqlite::types::ValueRef::Null) => "NULL".to_string(),
                        Ok(rusqlite::types::ValueRef::Integer(n)) => n.to_string(),
                        Ok(rusqlite::types::ValueRef::Real(f)) => f.to_string(),
                        Ok(rusqlite::types::ValueRef::Text(b)) => {
                            String::from_utf8_lossy(b).into_owned()
                        }
                        Ok(rusqlite::types::ValueRef::Blob(b)) => {
                            format!("<BLOB {} bytes>", b.len())
                        }
                        Err(_) => String::new(),
                    };
                    row_vals.push(s);
                }
                Ok(row_vals)
            }) {
                for r in mapped.flatten() {
                    rows.push(r);
                }
            }
        }
    }

    let truncated = offset + rows.len() < total_rows;
    Ok(PreviewPayload::SqliteSummary {
        tables,
        active_table,
        columns,
        rows,
        total_rows,
        offset,
        truncated,
    })
}

fn quote_sql_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

// ============================================================================
// 15. Archives (ZIP / JAR / WHL / TAR / TAR.GZ / TGZ)
// ============================================================================

fn extract_archive(path: &Path, format: &str) -> KernelResult<PreviewPayload> {
    let lower = path.to_string_lossy().to_lowercase();
    let max_entries = 1000usize;

    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        let file = File::open(path)?;
        let dec = GzDecoder::new(file);
        let mut tar = tar::Archive::new(dec);
        return collect_tar_entries("tar.gz", &mut tar, max_entries);
    }

    if lower.ends_with(".tar") {
        let file = File::open(path)?;
        let mut tar = tar::Archive::new(file);
        return collect_tar_entries("tar", &mut tar, max_entries);
    }

    // Default: ZIP-family (zip / jar / whl)
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| KernelError::InvalidInput(format!("无法读取压缩包：{e}")))?;

    let total_entries = archive.len();
    let mut total_uncompressed = 0u64;
    let mut total_compressed = 0u64;
    let mut entries = Vec::with_capacity(total_entries.min(max_entries));

    for i in 0..total_entries {
        if let Ok(item) = archive.by_index(i) {
            total_uncompressed += item.size();
            total_compressed += item.compressed_size();
            if entries.len() < max_entries {
                entries.push(ArchiveEntry {
                    path: item.name().to_string(),
                    is_dir: item.is_dir(),
                    compressed_size: item.compressed_size(),
                    uncompressed_size: item.size(),
                });
            }
        }
    }

    Ok(PreviewPayload::ArchiveTree {
        format: format.to_string(),
        total_entries,
        total_uncompressed,
        total_compressed,
        entries,
        truncated: total_entries > max_entries,
    })
}

fn collect_tar_entries<R: Read>(
    format: &str,
    tar: &mut tar::Archive<R>,
    max_entries: usize,
) -> KernelResult<PreviewPayload> {
    let mut total_entries = 0usize;
    let mut total_uncompressed = 0u64;
    let mut entries = Vec::new();

    for item in tar
        .entries()
        .map_err(|e| KernelError::InvalidInput(format!("无法读取 TAR 归档：{e}")))?
    {
        let Ok(entry) = item else {
            continue;
        };
        total_entries += 1;
        let size = entry.size();
        total_uncompressed += size;
        if entries.len() < max_entries {
            let p = entry
                .path()
                .map(|x| x.to_string_lossy().into_owned())
                .unwrap_or_default();
            entries.push(ArchiveEntry {
                path: p,
                is_dir: entry.header().entry_type().is_dir(),
                compressed_size: size,
                uncompressed_size: size,
            });
        }
    }

    Ok(PreviewPayload::ArchiveTree {
        format: format.to_string(),
        total_entries,
        total_uncompressed,
        total_compressed: total_uncompressed,
        entries,
        truncated: total_entries > max_entries,
    })
}

// ============================================================================
// 16. Unsupported Special Degradation
// ============================================================================

fn extract_unsupported(
    path: &Path,
    reason: &str,
    mime_guess: &str,
    byte_size: u64,
) -> KernelResult<PreviewPayload> {
    let sha256_prefix = file_sha256_prefix(path, byte_size)?;
    let mut f = File::open(path)?;
    let mut head = vec![0u8; 256];
    let n = f.read(&mut head)?;
    head.truncate(n);
    let hex_lines = format_hex_lines(&head, 0);
    let hex_head = hex_lines
        .into_iter()
        .map(|l| format!("{}  {:47}  {}", l.address, l.hex_bytes, l.ascii))
        .collect::<Vec<_>>()
        .join("\n");

    Ok(PreviewPayload::UnsupportedSpecial {
        reason: reason.to_string(),
        mime_guess: mime_guess.to_string(),
        byte_size,
        sha256_prefix,
        hex_head,
    })
}

fn file_sha256_prefix(path: &Path, byte_size: u64) -> KernelResult<String> {
    let mut f = File::open(path)?;
    let limit = if byte_size <= 4 * 1024 * 1024 {
        byte_size as usize
    } else {
        65_536
    };
    let mut buf = vec![0u8; limit];
    let n = f.read(&mut buf)?;
    let mut hasher = Sha256::new();
    hasher.update(&buf[..n]);
    let hex = hex_encode(&hasher.finalize());
    Ok(hex[..16].to_string())
}

fn read_text_capped(path: &Path, max_bytes: usize) -> KernelResult<(String, bool)> {
    let meta = fs::metadata(path)?;
    let mut file = File::open(path)?;
    let to_read = (meta.len() as usize).min(max_bytes);
    let mut buf = vec![0u8; to_read];
    let n = file.read(&mut buf)?;
    buf.truncate(n);
    let truncated = meta.len() as usize > max_bytes;
    Ok((String::from_utf8_lossy(&buf).into_owned(), truncated))
}

fn short_path_hash(path: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(path.to_string_lossy().as_bytes());
    hex_encode(&hasher.finalize())[..12].to_string()
}

pub(crate) fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
