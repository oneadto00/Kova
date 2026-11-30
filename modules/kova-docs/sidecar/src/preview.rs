use std::path::{Component, Path, PathBuf};
use std::process::Command;

use kova_protocol::render_ir::RenderIr;
use kova_protocol::rpc::RpcError;
use kova_protocol::session::{DataTableColumn, DataTablePage};
use serde_json::{json, Value};

use crate::office::{
    extract_docx_bytes, extract_markdown_toc, extract_odt_bytes, extract_pdf_summary_bytes,
    extract_pptx_bytes, extract_spreadsheet_file,
};
use crate::toolchains::probe_tool;
use crate::transpile::parse_structured_value;

/// Resolves a preview path against optional `workspaceRoot` with path-traversal protection.
pub fn resolve_input_path(
    raw_path: &str,
    workspace_root: Option<&str>,
) -> Result<(PathBuf, Option<String>), RpcError> {
    if raw_path.contains('\0') {
        return Err(RpcError::unauthorized("null byte in path is forbidden"));
    }
    let p = Path::new(raw_path);
    if p.is_absolute() {
        let canonical = std::fs::canonicalize(p)
            .map_err(|e| RpcError::not_found(format!("file `{raw_path}` not found: {e}")))?;
        if let Some(ws) = workspace_root {
            if let Ok(ws_canon) = std::fs::canonicalize(ws) {
                if let Ok(rel) = canonical.strip_prefix(&ws_canon) {
                    let rel_str = rel.to_string_lossy().replace('\\', "/");
                    return Ok((canonical, Some(rel_str)));
                }
            }
        }
        return Ok((canonical, None));
    }

    for comp in p.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(RpcError::unauthorized(
                "path traversal outside workspace boundary is forbidden",
            ));
        }
    }

    let base = workspace_root
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let base_canon = std::fs::canonicalize(&base).map_err(|e| {
        RpcError::not_found(format!(
            "workspace root `{}` unavailable: {e}",
            base.display()
        ))
    })?;
    let target = std::fs::canonicalize(base_canon.join(p))
        .map_err(|e| RpcError::not_found(format!("file `{raw_path}` not found: {e}")))?;
    if !target.starts_with(&base_canon) {
        return Err(RpcError::unauthorized(
            "resolved symlink escapes workspace boundary",
        ));
    }
    let rel = target
        .strip_prefix(&base_canon)
        .ok()
        .map(|r| r.to_string_lossy().replace('\\', "/"));
    Ok((target, rel))
}

/// Generates a standardized `RenderIr` for any supported developer or office document.
pub fn preview_file(params: &Value) -> Result<RenderIr, RpcError> {
    let raw_path = params
        .get("path")
        .and_then(|v| v.as_str())
        .ok_or_else(|| RpcError::invalid_params("missing required `path`"))?;
    let ws_root = params
        .get("_host")
        .and_then(|h| h.get("workspaceRoot"))
        .and_then(|v| v.as_str());
    let preview_cache_dir = params
        .get("_host")
        .and_then(|h| h.get("previewCacheDir"))
        .and_then(|v| v.as_str());

    let (abs_path, rel_opt) = resolve_input_path(raw_path, ws_root)?;
    let ext = abs_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let file_name = abs_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(raw_path)
        .to_string();

    match ext.as_str() {
        // Sandboxed HTML & PDF -> ALWAYS served via kernel 127.0.0.1 read-only PreviewBridge!
        "html" | "htm" => {
            let bridge_url = match rel_opt {
                Some(rel) => format!("kova-bridge://workspace/{rel}"),
                None => format!("kova-bridge://file/{}", abs_path.to_string_lossy()),
            };
            Ok(RenderIr::SafeHtml {
                title: Some(file_name),
                preview_url: bridge_url,
                mime: "text/html; charset=utf-8".to_string(),
                sandbox_flags: vec!["allow-scripts".to_string()],
            })
        }
        "pdf" => {
            // Validate readable PDF bytes before returning SafeHtml bridge reference.
            let bytes = std::fs::read(&abs_path)
                .map_err(|e| RpcError::internal(format!("failed reading PDF: {e}")))?;
            let summary = extract_pdf_summary_bytes(&bytes).ok();
            let page_info = summary
                .as_ref()
                .and_then(|s| s["pageCount"].as_u64())
                .map(|n| format!("{file_name} ({n} pages)"))
                .unwrap_or(file_name);
            let bridge_url = match rel_opt {
                Some(rel) => format!("kova-bridge://workspace/{rel}"),
                None => format!("kova-bridge://file/{}", abs_path.to_string_lossy()),
            };
            Ok(RenderIr::SafeHtml {
                title: Some(page_info),
                preview_url: bridge_url,
                mime: "application/pdf".to_string(),
                sandbox_flags: Vec::new(),
            })
        }
        // Markdown with heading outline metadata
        "md" | "markdown" => {
            let content = std::fs::read_to_string(&abs_path)
                .map_err(|e| RpcError::internal(format!("failed reading Markdown: {e}")))?;
            let toc = extract_markdown_toc(&content);
            Ok(RenderIr::Markdown {
                content,
                title: Some(file_name),
                toc,
            })
        }
        // Structured JSON / YAML / TOML / OpenAPI -> TreeJson IR
        "json" | "yaml" | "yml" | "toml" => {
            let raw = std::fs::read_to_string(&abs_path)
                .map_err(|e| RpcError::internal(format!("failed reading structured file: {e}")))?;
            let val = parse_structured_value(&ext, &raw)?;
            let is_openapi = val.get("openapi").is_some() || val.get("swagger").is_some();
            let title = if is_openapi {
                let api_name = val
                    .pointer("/info/title")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&file_name);
                format!("OpenAPI: {api_name}")
            } else {
                file_name
            };
            Ok(RenderIr::TreeJson {
                title: Some(title),
                root: val,
            })
        }
        // CSV / TSV -> DataTable IR with column type inference & pagination
        "csv" | "tsv" => {
            let delim = if ext == "tsv" { b'\t' } else { b',' };
            let max_rows = params
                .get("maxRows")
                .and_then(|v| v.as_u64())
                .unwrap_or(200)
                .clamp(1, 2000) as usize;
            let raw = std::fs::read_to_string(&abs_path)
                .map_err(|e| RpcError::internal(format!("failed reading CSV/TSV: {e}")))?;
            let page = parse_csv_page(&raw, delim, max_rows)?;
            Ok(RenderIr::DataTable {
                title: Some(file_name),
                page,
                sortable: true,
                filterable: true,
            })
        }
        // Pure-Rust Office Word / ODT / PPTX -> Markdown IR with TOC
        "docx" => {
            let bytes = std::fs::read(&abs_path)
                .map_err(|e| RpcError::internal(format!("failed reading DOCX: {e}")))?;
            let extracted = extract_docx_bytes(&bytes)?;
            Ok(RenderIr::Markdown {
                content: extracted.markdown,
                title: Some(file_name),
                toc: extracted.toc,
            })
        }
        "odt" => {
            let bytes = std::fs::read(&abs_path)
                .map_err(|e| RpcError::internal(format!("failed reading ODT: {e}")))?;
            let extracted = extract_odt_bytes(&bytes)?;
            Ok(RenderIr::Markdown {
                content: extracted.markdown,
                title: Some(file_name),
                toc: extracted.toc,
            })
        }
        "pptx" => {
            let bytes = std::fs::read(&abs_path)
                .map_err(|e| RpcError::internal(format!("failed reading PPTX: {e}")))?;
            let extracted = extract_pptx_bytes(&bytes)?;
            Ok(RenderIr::Markdown {
                content: extracted.markdown,
                title: Some(file_name),
                toc: extracted.toc,
            })
        }
        // Pure-Rust Spreadsheets (.xlsx / .xls / .ods) -> multi-sheet DataTable IR
        "xlsx" | "xls" | "ods" => {
            let max_rows = params
                .get("maxRows")
                .and_then(|v| v.as_u64())
                .unwrap_or(200)
                .clamp(1, 2000) as usize;
            let sheets = extract_spreadsheet_file(&abs_path, max_rows)?;
            if sheets.is_empty() {
                return Ok(RenderIr::DataTable {
                    title: Some(format!("{file_name} (empty workbook)")),
                    page: DataTablePage {
                        columns: Vec::new(),
                        rows: Vec::new(),
                        next_cursor: None,
                        total_hint: Some(0),
                        truncated: false,
                    },
                    sortable: true,
                    filterable: true,
                });
            }
            let sheet_names: Vec<&str> = sheets.iter().map(|s| s.name.as_str()).collect();
            let requested = params.get("sheet").and_then(|v| v.as_str());
            let selected = requested
                .and_then(|req| sheets.iter().find(|s| s.name == req))
                .unwrap_or(&sheets[0]);
            Ok(RenderIr::DataTable {
                title: Some(format!(
                    "{file_name} [sheet: {} | all: {}]",
                    selected.name,
                    sheet_names.join(", ")
                )),
                page: selected.page.clone(),
                sortable: true,
                filterable: true,
            })
        }
        // Typst: optional local `typst` render to preview cache (`SafeHtml`), otherwise `CodeText`
        "typ" => {
            let want_render = params
                .get("renderTypst")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if want_render {
                let st = probe_tool("typst");
                if st.available {
                    if let Some(cache_dir) = preview_cache_dir {
                        let out_pdf = Path::new(cache_dir)
                            .join(format!("typst-{}.pdf", uuid::Uuid::new_v4().simple()));
                        let exe = st.path.unwrap_or_else(|| "typst".to_string());
                        if let Ok(out) = Command::new(&exe)
                            .args([
                                "compile",
                                &abs_path.to_string_lossy(),
                                &out_pdf.to_string_lossy(),
                            ])
                            .output()
                        {
                            if out.status.success() && out_pdf.is_file() {
                                return Ok(RenderIr::SafeHtml {
                                    title: Some(format!("{file_name} (Typst Rendered)")),
                                    preview_url: format!(
                                        "kova-bridge://file/{}",
                                        out_pdf.to_string_lossy()
                                    ),
                                    mime: "application/pdf".to_string(),
                                    sandbox_flags: Vec::new(),
                                });
                            }
                        }
                    }
                }
            }
            preview_code_text(&abs_path, raw_path, Some("typst"), params)
        }
        // Default: paginated source code / plain text -> CodeText IR
        other => preview_code_text(&abs_path, raw_path, detect_language(other), params),
    }
}

fn preview_code_text(
    abs_path: &Path,
    display_path: &str,
    language: Option<&str>,
    params: &Value,
) -> Result<RenderIr, RpcError> {
    let raw = std::fs::read_to_string(abs_path)
        .map_err(|e| RpcError::internal(format!("failed reading text file: {e}")))?;
    let all_lines: Vec<&str> = raw.lines().collect();
    let total_lines = all_lines.len() as u32;
    let start_line = params
        .get("startLine")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .max(1) as u32;
    let max_lines = params
        .get("maxLines")
        .and_then(|v| v.as_u64())
        .unwrap_or(200)
        .clamp(1, 2000) as usize;

    let start_idx = ((start_line - 1) as usize).min(all_lines.len());
    let end_idx = (start_idx + max_lines).min(all_lines.len());
    let content = all_lines[start_idx..end_idx].join("\n");
    let truncated = end_idx < all_lines.len();

    Ok(RenderIr::CodeText {
        content,
        language: language.map(str::to_string),
        file_path: Some(display_path.to_string()),
        start_line,
        total_lines,
        truncated,
    })
}

fn parse_csv_page(raw: &str, delimiter: u8, max_rows: usize) -> Result<DataTablePage, RpcError> {
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .from_reader(raw.as_bytes());
    let headers: Vec<String> = rdr
        .headers()
        .map_err(|e| RpcError::invalid_params(format!("invalid CSV header: {e}")))?
        .iter()
        .map(str::to_string)
        .collect();

    let mut rows = Vec::new();
    let mut total = 0u64;
    let mut truncated = false;
    for rec in rdr.records() {
        let rec = rec.map_err(|e| RpcError::invalid_params(format!("invalid CSV record: {e}")))?;
        total += 1;
        if rows.len() < max_rows {
            rows.push(rec.iter().map(parse_csv_cell).collect());
        } else {
            truncated = true;
        }
    }

    let columns: Vec<DataTableColumn> = headers
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let inferred = infer_column_type(&rows, i);
            DataTableColumn {
                name: h.clone(),
                data_type: inferred.to_string(),
                nullable: true,
            }
        })
        .collect();

    Ok(DataTablePage {
        columns,
        rows,
        next_cursor: None,
        total_hint: Some(total),
        truncated,
    })
}

fn parse_csv_cell(raw: &str) -> Value {
    let t = raw.trim();
    if t.is_empty() {
        return Value::Null;
    }
    if let Ok(i) = t.parse::<i64>() {
        return json!(i);
    }
    if let Ok(f) = t.parse::<f64>() {
        if f.is_finite() {
            return json!(f);
        }
    }
    if t.eq_ignore_ascii_case("true") {
        return json!(true);
    }
    if t.eq_ignore_ascii_case("false") {
        return json!(false);
    }
    json!(raw)
}

fn infer_column_type(rows: &[Vec<Value>], col_idx: usize) -> &'static str {
    let mut saw_int = false;
    let mut saw_float = false;
    let mut saw_bool = false;
    let mut saw_str = false;
    for row in rows.iter().take(50) {
        if let Some(v) = row.get(col_idx) {
            match v {
                Value::Null => {}
                Value::Bool(_) => saw_bool = true,
                Value::Number(n) if n.is_i64() => saw_int = true,
                Value::Number(_) => saw_float = true,
                _ => saw_str = true,
            }
        }
    }
    if saw_str {
        "text"
    } else if saw_float {
        "float"
    } else if saw_int {
        "int"
    } else if saw_bool {
        "bool"
    } else {
        "text"
    }
}

fn detect_language(ext: &str) -> Option<&'static str> {
    match ext {
        "rs" => Some("rust"),
        "ts" | "tsx" => Some("typescript"),
        "js" | "jsx" => Some("javascript"),
        "py" => Some("python"),
        "go" => Some("go"),
        "java" => Some("java"),
        "sql" => Some("sql"),
        "sh" => Some("bash"),
        "css" => Some("css"),
        "xml" => Some("xml"),
        "tex" => Some("latex"),
        "typ" => Some("typst"),
        "c" | "h" => Some("c"),
        "cpp" => Some("cpp"),
        _ => Some("plaintext"),
    }
}
