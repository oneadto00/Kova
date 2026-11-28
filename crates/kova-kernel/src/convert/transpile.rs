use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::error::{KernelError, KernelResult};
use crate::preview::extract::{escape_html, parse_structured_to_json};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranspileRequest {
    #[serde(default)]
    pub input_path: Option<String>,
    #[serde(default)]
    pub input_text: Option<String>,
    #[serde(default)]
    pub input_format: Option<String>,
    pub target_format: String,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranspileResponse {
    pub ok: bool,
    pub detected_input_format: String,
    pub target_format: String,
    pub output_path: Option<String>,
    pub output_text: Option<String>,
    pub byte_size: u64,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub(crate) struct DocModel {
    pub title: String,
    pub subtitle: Option<String>,
    pub sections: Vec<DocSection>,
}

#[derive(Debug, Clone)]
pub(crate) struct DocSection {
    pub level: u8,
    pub heading: String,
    pub blocks: Vec<DocBlock>,
}

#[derive(Debug, Clone)]
pub(crate) enum DocBlock {
    Paragraph(String),
    KeyValueTable(Vec<(String, String)>),
    DataTable {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    CodeBlock {
        lang: String,
        code: String,
    },
    BulletList(Vec<String>),
}

/// Pure-Rust, zero-external-dependency structured data transpiler & format interop engine.
pub fn transpile_structured(req: &TranspileRequest) -> KernelResult<TranspileResponse> {
    let (raw_text, default_title, ext_hint) = if let Some(ref p_str) = req.input_path {
        let p = Path::new(p_str.trim());
        if !p.is_file() {
            return Err(KernelError::NotFound(format!("源文件不存在：{}", p.display())));
        }
        let content = fs::read_to_string(p).map_err(|e| {
            KernelError::InvalidInput(format!("无法读取文本源文件 ({}): {e}", p.display()))
        })?;
        let stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Document".into());
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase());
        (content, stem, ext)
    } else if let Some(ref txt) = req.input_text {
        (txt.clone(), "Structured Document".to_string(), None)
    } else {
        return Err(KernelError::InvalidInput(
            "请提供 inputPath 或 inputText".into(),
        ));
    };

    let input_fmt = detect_input_format(req.input_format.as_deref(), ext_hint.as_deref(), &raw_text);
    let target_fmt = normalize_target_format(&req.target_format)?;
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(default_title);

    // Structured-to-structured interop: JSON ⇄ YAML ⇄ TOML ⇄ CSV
    if matches!(target_fmt.as_str(), "json" | "yaml" | "toml" | "csv") {
        let val = parse_input_as_json(&input_fmt, &raw_text)?;
        let out_text = serialize_json_to_format(&val, &target_fmt)?;
        let byte_size = out_text.len() as u64;
        let output_path =
            write_optional_output(req.output_path.as_deref(), out_text.as_bytes(), req.overwrite)?;
        return Ok(TranspileResponse {
            ok: true,
            detected_input_format: input_fmt.clone(),
            target_format: target_fmt.clone(),
            output_path: output_path.clone(),
            output_text: Some(out_text),
            byte_size,
            summary: format!(
                "已将 {} 转换为 {}{}",
                input_fmt.to_uppercase(),
                target_fmt.to_uppercase(),
                output_path
                    .as_deref()
                    .map(|p| format!(" -> {p}"))
                    .unwrap_or_default()
            ),
        });
    }

    // Build rich intermediate DocModel
    let model = build_doc_model(&input_fmt, &raw_text, &title)?;

    match target_fmt.as_str() {
        "markdown" => {
            let md = render_markdown(&model);
            let byte_size = md.len() as u64;
            let output_path =
                write_optional_output(req.output_path.as_deref(), md.as_bytes(), req.overwrite)?;
            Ok(TranspileResponse {
                ok: true,
                detected_input_format: input_fmt.clone(),
                target_format: "markdown".into(),
                output_path: output_path.clone(),
                output_text: Some(md),
                byte_size,
                summary: format!(
                    "已将 {} 转译为 Markdown 文档 ({} 字节)",
                    input_fmt.to_uppercase(),
                    byte_size
                ),
            })
        }
        "html" => {
            let html = render_standalone_html(&model);
            let byte_size = html.len() as u64;
            let output_path =
                write_optional_output(req.output_path.as_deref(), html.as_bytes(), req.overwrite)?;
            Ok(TranspileResponse {
                ok: true,
                detected_input_format: input_fmt.clone(),
                target_format: "html".into(),
                output_path: output_path.clone(),
                output_text: Some(html),
                byte_size,
                summary: format!(
                    "已将 {} 转译为独立 HTML 报告 ({} 字节)",
                    input_fmt.to_uppercase(),
                    byte_size
                ),
            })
        }
        "docx" => {
            let Some(out_str) = req.output_path.as_deref().map(str::trim).filter(|s| !s.is_empty())
            else {
                return Err(KernelError::InvalidInput(
                    "输出 Word (.docx) 格式必须指定明确的 outputPath".into(),
                ));
            };
            let docx_bytes = render_ooxml_docx(&model)?;
            atomic_write_bytes(Path::new(out_str), &docx_bytes, req.overwrite)?;
            Ok(TranspileResponse {
                ok: true,
                detected_input_format: input_fmt.clone(),
                target_format: "docx".into(),
                output_path: Some(out_str.to_string()),
                output_text: None,
                byte_size: docx_bytes.len() as u64,
                summary: format!(
                    "已通过纯 Rust 引擎生成 Word 文档 {} ({} 字节)",
                    out_str,
                    docx_bytes.len()
                ),
            })
        }
        other => Err(KernelError::InvalidInput(format!(
            "不支持的目标转译格式：{other}"
        ))),
    }
}

/// Atomically writes bytes to `target` via sibling temp file, respecting `overwrite` guard.
pub fn atomic_write_bytes(target: &Path, bytes: &[u8], overwrite: bool) -> KernelResult<()> {
    if bytes.is_empty() {
        return Err(KernelError::Execution("生成产物为空，已中止写入".into()));
    }
    if target.exists() && !overwrite {
        return Err(KernelError::InvalidInput(format!(
            "目标文件已存在：{}（如需覆盖请勾选「允许覆盖」）",
            target.display()
        )));
    }

    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent)?;
    }

    let tmp_name = format!(".kova.tmp-{}", Uuid::new_v4().simple());
    let tmp_path = parent.join(tmp_name);
    {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }

    let written_len = fs::metadata(&tmp_path)?.len();
    if written_len == 0 {
        let _ = fs::remove_file(&tmp_path);
        return Err(KernelError::Execution("临时产物校验失败（空文件）".into()));
    }

    // On Windows, fs::rename fails if target exists; remove target first when overwrite=true
    #[cfg(windows)]
    if overwrite && target.exists() {
        let _ = fs::remove_file(target);
    }

    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(KernelError::Io(err));
    }
    Ok(())
}

fn write_optional_output(
    output_path: Option<&str>,
    bytes: &[u8],
    overwrite: bool,
) -> KernelResult<Option<String>> {
    if let Some(out_str) = output_path.map(str::trim).filter(|s| !s.is_empty()) {
        atomic_write_bytes(Path::new(out_str), bytes, overwrite)?;
        Ok(Some(out_str.to_string()))
    } else {
        Ok(None)
    }
}

fn normalize_target_format(raw: &str) -> KernelResult<String> {
    let low = raw.trim().to_lowercase();
    let norm = match low.as_str() {
        "md" | "markdown" => "markdown",
        "html" | "htm" => "html",
        "docx" | "word" => "docx",
        "json" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "csv" => "csv",
        other => {
            return Err(KernelError::InvalidInput(format!(
                "不支持的目标转译格式：{other}"
            )));
        }
    };
    Ok(norm.to_string())
}

fn detect_input_format(explicit: Option<&str>, ext: Option<&str>, raw: &str) -> String {
    if let Some(f) = explicit.map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto")) {
        return f.to_lowercase();
    }
    if let Some(e) = ext {
        match e {
            "json" | "jsonc" => {
                if looks_like_openapi(raw) {
                    return "openapi".into();
                }
                return "json".into();
            }
            "yaml" | "yml" => {
                if looks_like_openapi(raw) {
                    return "openapi".into();
                }
                return "yaml".into();
            }
            "toml" => return "toml".into(),
            "csv" => return "csv".into(),
            "tsv" => return "tsv".into(),
            "sql" => return "sql".into(),
            "md" | "markdown" => return "markdown".into(),
            _ => {}
        }
    }

    let trimmed = raw.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if looks_like_openapi(trimmed) {
            return "openapi".into();
        }
        return "json".into();
    }
    let upper = trimmed.to_uppercase();
    if upper.contains("CREATE TABLE") || upper.contains("CREATE TEMPORARY TABLE") {
        return "sql".into();
    }
    if looks_like_openapi(trimmed) {
        return "openapi".into();
    }
    if trimmed.starts_with("# ") || trimmed.contains("\n## ") {
        return "markdown".into();
    }
    if trimmed.contains(" = ") && toml::from_str::<toml::Value>(trimmed).is_ok() {
        return "toml".into();
    }
    if trimmed.contains(':') && serde_yaml::from_str::<Value>(trimmed).is_ok() {
        return "yaml".into();
    }
    "csv".into()
}

fn looks_like_openapi(raw: &str) -> bool {
    (raw.contains("\"openapi\"") || raw.contains("openapi:") || raw.contains("\"swagger\"") || raw.contains("swagger:"))
        && (raw.contains("\"paths\"") || raw.contains("paths:"))
}

fn parse_input_as_json(fmt: &str, raw: &str) -> KernelResult<Value> {
    match fmt {
        "json" | "jsonc" | "yaml" | "yml" | "toml" => {
            parse_structured_to_json(fmt, raw).map_err(|e| KernelError::InvalidInput(format!("解析 {fmt} 失败：{e}")))
        }
        "openapi" => parse_structured_to_json("json", raw)
            .or_else(|_| parse_structured_to_json("yaml", raw))
            .map_err(|e| KernelError::InvalidInput(format!("解析 OpenAPI 失败：{e}"))),
        "csv" | "tsv" => {
            let delim = if fmt == "tsv" { b'\t' } else { b',' };
            let mut rdr = csv::ReaderBuilder::new()
                .has_headers(true)
                .flexible(true)
                .delimiter(delim)
                .from_reader(raw.as_bytes());
            let headers: Vec<String> = rdr
                .headers()
                .map_err(|e| KernelError::InvalidInput(format!("解析 CSV 表头失败：{e}")))?
                .iter()
                .map(ToOwned::to_owned)
                .collect();
            let mut arr = Vec::new();
            for rec in rdr.records().flatten() {
                let mut map = serde_json::Map::new();
                for (i, h) in headers.iter().enumerate() {
                    let cell = rec.get(i).unwrap_or("").to_string();
                    map.insert(h.clone(), Value::String(cell));
                }
                arr.push(Value::Object(map));
            }
            Ok(Value::Array(arr))
        }
        other => Err(KernelError::InvalidInput(format!(
            "格式 {other} 不支持直接结构化互转，请选择目标格式 Markdown / HTML / DOCX"
        ))),
    }
}

fn serialize_json_to_format(val: &Value, target: &str) -> KernelResult<String> {
    match target {
        "json" => serde_json::to_string_pretty(val)
            .map(|s| format!("{s}\n"))
            .map_err(|e| KernelError::Internal(e.to_string())),
        "yaml" => serde_yaml::to_string(val).map_err(|e| KernelError::Internal(e.to_string())),
        "toml" => {
            // TOML root must be a table; wrap arrays/primitives under `items` / `value`
            let wrapped = match val {
                Value::Object(_) => val.clone(),
                Value::Array(_) => serde_json::json!({ "items": val }),
                other => serde_json::json!({ "value": other }),
            };
            let tv: toml::Value = serde_json::from_value(wrapped)
                .map_err(|e| KernelError::InvalidInput(format!("TOML 转换失败：{e}")))?;
            toml::to_string_pretty(&tv)
                .map_err(|e| KernelError::InvalidInput(format!("TOML 序列化失败：{e}")))
        }
        "csv" => {
            let rows_val: Vec<&serde_json::Map<String, Value>> = match val {
                Value::Array(arr) => arr.iter().filter_map(|v| v.as_object()).collect(),
                Value::Object(map) => vec![map],
                _ => {
                    return Err(KernelError::InvalidInput(
                        "转换为 CSV 需要对象或对象数组结构".into(),
                    ))
                }
            };
            if rows_val.is_empty() {
                return Err(KernelError::InvalidInput("数据为空，无法生成 CSV".into()));
            }
            let mut cols: Vec<String> = Vec::new();
            for obj in &rows_val {
                for k in obj.keys() {
                    if !cols.iter().any(|c| c == k) {
                        cols.push(k.clone());
                    }
                }
            }
            let mut wtr = csv::Writer::from_writer(Vec::new());
            wtr.write_record(&cols)
                .map_err(|e| KernelError::Internal(e.to_string()))?;
            for obj in rows_val {
                let rec: Vec<String> = cols
                    .iter()
                    .map(|c| obj.get(c).map(format_scalar).unwrap_or_default())
                    .collect();
                wtr.write_record(&rec)
                    .map_err(|e| KernelError::Internal(e.to_string()))?;
            }
            let data = wtr
                .into_inner()
                .map_err(|e| KernelError::Internal(e.to_string()))?;
            Ok(String::from_utf8_lossy(&data).into_owned())
        }
        _ => unreachable!(),
    }
}

// ============================================================================
// Intermediate DocModel Builders (JSON / YAML / TOML / CSV / SQL / OpenAPI / MD)
// ============================================================================

pub(crate) fn build_doc_model(input_fmt: &str, raw: &str, title: &str) -> KernelResult<DocModel> {
    match input_fmt {
        "openapi" => {
            let val = parse_input_as_json("openapi", raw)?;
            Ok(build_openapi_model(&val, title))
        }
        "sql" => Ok(build_sql_ddl_model(raw, title)),
        "csv" | "tsv" => {
            let delim = if input_fmt == "tsv" { b'\t' } else { b',' };
            Ok(build_csv_model(raw, delim, title))
        }
        "markdown" | "md" => Ok(build_markdown_model(raw, title)),
        "json" | "jsonc" | "yaml" | "yml" | "toml" => {
            let val = parse_input_as_json(input_fmt, raw)?;
            if val
                .as_object()
                .is_some_and(|m| (m.contains_key("openapi") || m.contains_key("swagger")) && m.contains_key("paths"))
            {
                return Ok(build_openapi_model(&val, title));
            }
            Ok(build_json_model(&val, title, input_fmt))
        }
        other => Err(KernelError::InvalidInput(format!(
            "暂不支持将 {other} 转译为文档模型"
        ))),
    }
}

fn build_json_model(val: &Value, title: &str, src_fmt: &str) -> DocModel {
    let mut sections = Vec::new();
    match val {
        Value::Object(map) => {
            append_object_sections(map, title, 2, &mut sections);
        }
        Value::Array(arr) => {
            if let Some(block) = array_to_doc_block(arr) {
                sections.push(DocSection {
                    level: 2,
                    heading: format!("数据列表（共 {} 条）", arr.len()),
                    blocks: vec![block],
                });
            }
        }
        other => {
            sections.push(DocSection {
                level: 2,
                heading: "值".into(),
                blocks: vec![DocBlock::Paragraph(format_scalar(other))],
            });
        }
    }

    DocModel {
        title: title.to_string(),
        subtitle: Some(format!("由 {} 结构化数据自动转译生成", src_fmt.to_uppercase())),
        sections,
    }
}

fn append_object_sections(
    map: &serde_json::Map<String, Value>,
    heading: &str,
    level: u8,
    sections: &mut Vec<DocSection>,
) {
    let mut scalars: Vec<(String, String)> = Vec::new();
    let mut nested_objects: Vec<(String, &serde_json::Map<String, Value>)> = Vec::new();
    let mut nested_arrays: Vec<(String, &Vec<Value>)> = Vec::new();

    for (k, v) in map {
        match v {
            Value::Object(child) => nested_objects.push((k.clone(), child)),
            Value::Array(arr) => nested_arrays.push((k.clone(), arr)),
            scalar => scalars.push((k.clone(), format_scalar(scalar))),
        }
    }

    if !scalars.is_empty() {
        sections.push(DocSection {
            level,
            heading: if level == 2 {
                "基础属性".to_string()
            } else {
                heading.to_string()
            },
            blocks: vec![DocBlock::KeyValueTable(scalars)],
        });
    } else if level > 2 && nested_objects.is_empty() && nested_arrays.is_empty() {
        sections.push(DocSection {
            level,
            heading: heading.to_string(),
            blocks: vec![DocBlock::Paragraph("（空对象）".into())],
        });
    }

    let child_level = (level + 1).min(4);
    for (k, arr) in nested_arrays {
        if let Some(block) = array_to_doc_block(arr) {
            sections.push(DocSection {
                level: if level == 2 { 2 } else { child_level },
                heading: format!("{k}（{} 项）", arr.len()),
                blocks: vec![block],
            });
        }
    }

    for (k, child) in nested_objects {
        if level >= 3 {
            let pretty = serde_json::to_string_pretty(&Value::Object(child.clone())).unwrap_or_default();
            sections.push(DocSection {
                level: child_level,
                heading: k,
                blocks: vec![DocBlock::CodeBlock {
                    lang: "json".into(),
                    code: pretty,
                }],
            });
        } else {
            append_object_sections(child, &k, child_level, sections);
        }
    }
}

fn array_to_doc_block(arr: &[Value]) -> Option<DocBlock> {
    if arr.is_empty() {
        return Some(DocBlock::Paragraph("（空列表）".into()));
    }
    if arr.iter().all(|v| v.is_object()) {
        let mut headers: Vec<String> = Vec::new();
        for item in arr {
            if let Some(obj) = item.as_object() {
                for k in obj.keys() {
                    if !headers.iter().any(|h| h == k) {
                        headers.push(k.clone());
                    }
                }
            }
        }
        let rows: Vec<Vec<String>> = arr
            .iter()
            .map(|item| {
                let obj = item.as_object();
                headers
                    .iter()
                    .map(|h| obj.and_then(|o| o.get(h)).map(format_scalar).unwrap_or_default())
                    .collect()
            })
            .collect();
        return Some(DocBlock::DataTable { headers, rows });
    }
    if arr.iter().all(|v| !v.is_object() && !v.is_array()) {
        let items = arr.iter().map(format_scalar).collect();
        return Some(DocBlock::BulletList(items));
    }
    let pretty = serde_json::to_string_pretty(arr).unwrap_or_default();
    Some(DocBlock::CodeBlock {
        lang: "json".into(),
        code: pretty,
    })
}

fn build_csv_model(raw: &str, delim: u8, title: &str) -> DocModel {
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delim)
        .from_reader(raw.as_bytes());
    let all_rows: Vec<Vec<String>> = rdr
        .records()
        .flatten()
        .map(|r| r.iter().map(ToOwned::to_owned).collect())
        .collect();

    let (headers, rows) = if let Some((first, rest)) = all_rows.split_first() {
        (first.clone(), rest.to_vec())
    } else {
        (Vec::new(), Vec::new())
    };

    let mut sections = Vec::new();
    sections.push(DocSection {
        level: 2,
        heading: format!("数据表（共 {} 行 × {} 列）", rows.len(), headers.len()),
        blocks: vec![DocBlock::DataTable { headers, rows }],
    });

    DocModel {
        title: title.to_string(),
        subtitle: Some("由 CSV/TSV 表格数据自动转译生成".into()),
        sections,
    }
}

fn build_sql_ddl_model(raw: &str, title: &str) -> DocModel {
    let tables = parse_sql_create_tables(raw);
    let mut sections = Vec::new();

    if tables.is_empty() {
        sections.push(DocSection {
            level: 2,
            heading: "SQL 源码".into(),
            blocks: vec![DocBlock::CodeBlock {
                lang: "sql".into(),
                code: raw.trim().to_string(),
            }],
        });
    } else {
        let overview_rows: Vec<Vec<String>> = tables
            .iter()
            .map(|t| vec![t.name.clone(), t.columns.len().to_string(), t.comment.clone()])
            .collect();
        sections.push(DocSection {
            level: 2,
            heading: format!("数据表总览（共 {} 张表）", tables.len()),
            blocks: vec![DocBlock::DataTable {
                headers: vec!["表名".into(), "字段数".into(), "说明".into()],
                rows: overview_rows,
            }],
        });

        for tbl in tables {
            let mut blocks = Vec::new();
            if !tbl.comment.is_empty() {
                blocks.push(DocBlock::Paragraph(tbl.comment.clone()));
            }
            let rows = tbl
                .columns
                .into_iter()
                .map(|c| vec![c.name, c.data_type, c.nullable, c.default_val, c.constraints, c.comment])
                .collect();
            blocks.push(DocBlock::DataTable {
                headers: vec![
                    "字段名".into(),
                    "类型".into(),
                    "允许空".into(),
                    "默认值".into(),
                    "约束".into(),
                    "备注".into(),
                ],
                rows,
            });
            sections.push(DocSection {
                level: 2,
                heading: format!("表：{}", tbl.name),
                blocks,
            });
        }
    }

    DocModel {
        title: title.to_string(),
        subtitle: Some("由 SQL DDL 自动生成的数据字典文档".into()),
        sections,
    }
}

struct SqlTableDef {
    name: String,
    comment: String,
    columns: Vec<SqlColumnDef>,
}

struct SqlColumnDef {
    name: String,
    data_type: String,
    nullable: String,
    default_val: String,
    constraints: String,
    comment: String,
}

fn parse_sql_create_tables(sql: &str) -> Vec<SqlTableDef> {
    // Strip -- line comments cleanly while keeping content inside single quotes
    let mut cleaned = String::with_capacity(sql.len());
    for line in sql.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--") {
            continue;
        }
        cleaned.push_str(line);
        cleaned.push('\n');
    }

    let mut tables = Vec::new();
    let lower = cleaned.to_lowercase();
    let mut search_pos = 0usize;

    while let Some(rel) = lower[search_pos..].find("create ") {
        let start = search_pos + rel;
        let rest_lower = &lower[start..];
        let Some(table_kw_rel) = rest_lower.find("table ") else {
            search_pos = start + 7;
            continue;
        };
        // Ensure nothing weird between create and table (e.g. only whitespace or temporary)
        let between = rest_lower[7..table_kw_rel].trim();
        if !between.is_empty() && between != "temporary" && between != "temp" {
            search_pos = start + 7;
            continue;
        }

        let after_table = start + table_kw_rel + 6;
        let Some(open_paren_rel) = cleaned[after_table..].find('(') else {
            break;
        };
        let header_slice = cleaned[after_table..after_table + open_paren_rel].trim();
        let name_clean = strip_if_not_exists(header_slice)
            .trim()
            .trim_matches(&['`', '"', '[', ']'][..])
            .to_string();

        let body_start = after_table + open_paren_rel + 1;
        let Some(body_end) = find_matching_paren(&cleaned, body_start) else {
            break;
        };
        let body = &cleaned[body_start..body_end];

        // Look for optional table COMMENT='...' before next ';'
        let tail_end = cleaned[body_end + 1..]
            .find(';')
            .map(|x| body_end + 1 + x)
            .unwrap_or(cleaned.len());
        let tail = &cleaned[body_end + 1..tail_end];
        let tbl_comment = extract_sql_comment(tail);

        let items = split_top_level_commas(body);
        let mut columns = Vec::new();
        let mut pk_cols: Vec<String> = Vec::new();

        for item in items {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let up = trimmed.to_uppercase();
            if up.starts_with("PRIMARY KEY") {
                if let (Some(a), Some(b)) = (trimmed.find('('), trimmed.rfind(')')) {
                    for col in trimmed[a + 1..b].split(',') {
                        pk_cols.push(col.trim().trim_matches(&['`', '"'][..]).to_string());
                    }
                }
                continue;
            }
            if up.starts_with("CONSTRAINT ")
                || up.starts_with("FOREIGN KEY")
                || up.starts_with("UNIQUE ")
                || up.starts_with("KEY ")
                || up.starts_with("INDEX ")
                || up.starts_with("CHECK ")
            {
                continue;
            }
            if let Some(col) = parse_sql_column(trimmed) {
                columns.push(col);
            }
        }

        for col in &mut columns {
            if pk_cols.iter().any(|p| p.eq_ignore_ascii_case(&col.name))
                && !col.constraints.contains("PK")
            {
                if !col.constraints.is_empty() {
                    col.constraints.push_str(", ");
                }
                col.constraints.push_str("PK");
                col.nullable = "NO".into();
            }
        }

        if !name_clean.is_empty() {
            tables.push(SqlTableDef {
                name: name_clean,
                comment: tbl_comment,
                columns,
            });
        }
        search_pos = tail_end.min(cleaned.len());
    }

    tables
}

fn strip_if_not_exists(s: &str) -> &str {
    let low = s.to_lowercase();
    if let Some(pos) = low.find("if not exists") {
        s[pos + 13..].trim()
    } else {
        s.trim()
    }
}

fn find_matching_paren(s: &str, start_after_open: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 1usize;
    let mut in_sq = false;
    let mut i = start_after_open;
    while i < bytes.len() {
        let b = bytes[i];
        if in_sq {
            if b == b'\'' {
                in_sq = false;
            }
        } else if b == b'\'' {
            in_sq = true;
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn split_top_level_commas(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0usize;
    let mut in_sq = false;
    for ch in body.chars() {
        if in_sq {
            cur.push(ch);
            if ch == '\'' {
                in_sq = false;
            }
            continue;
        }
        match ch {
            '\'' => {
                in_sq = true;
                cur.push(ch);
            }
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn parse_sql_column(def: &str) -> Option<SqlColumnDef> {
    let mut parts = def.splitn(2, char::is_whitespace);
    let raw_name = parts.next()?.trim();
    let rest = parts.next()?.trim();
    if raw_name.is_empty() || rest.is_empty() {
        return None;
    }
    let name = raw_name.trim_matches(&['`', '"', '[', ']'][..]).to_string();

    // Extract type token including optional parenthesized precision e.g. VARCHAR(64) or DECIMAL(10, 2)
    let mut type_end = 0usize;
    let mut depth = 0usize;
    for (idx, ch) in rest.char_indices() {
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth = depth.saturating_sub(1);
        } else if ch.is_whitespace() && depth == 0 {
            type_end = idx;
            break;
        }
        type_end = idx + ch.len_utf8();
    }
    let data_type = rest[..type_end].trim().to_string();
    let mods = rest[type_end..].trim();
    let mods_up = mods.to_uppercase();

    let is_pk = mods_up.contains("PRIMARY KEY");
    let not_null = is_pk || mods_up.contains("NOT NULL");
    let nullable = if not_null { "NO" } else { "YES" }.to_string();

    let mut constraints = Vec::new();
    if is_pk {
        constraints.push("PK");
    }
    if mods_up.contains("UNIQUE") {
        constraints.push("UNIQUE");
    }
    if mods_up.contains("AUTO_INCREMENT") || mods_up.contains("AUTOINCREMENT") {
        constraints.push("AUTO_INC");
    }
    if mods_up.contains("REFERENCES") {
        constraints.push("FK");
    }

    let default_val = extract_sql_default(mods);
    let comment = extract_sql_comment(mods);

    Some(SqlColumnDef {
        name,
        data_type,
        nullable,
        default_val,
        constraints: constraints.join(", "),
        comment,
    })
}

fn extract_sql_default(mods: &str) -> String {
    let up = mods.to_uppercase();
    let Some(pos) = up.find("DEFAULT ") else {
        return String::new();
    };
    let after = mods[pos + 8..].trim_start();
    if let Some(stripped) = after.strip_prefix('\'') {
        if let Some(end) = stripped.find('\'') {
            return format!("'{}'", &stripped[..end]);
        }
    }
    after
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string()
}

fn extract_sql_comment(s: &str) -> String {
    let up = s.to_uppercase();
    let Some(pos) = up.find("COMMENT") else {
        return String::new();
    };
    let after = s[pos + 7..].trim_start().trim_start_matches('=').trim_start();
    if let Some(stripped) = after.strip_prefix('\'') {
        if let Some(end) = stripped.find('\'') {
            return stripped[..end].to_string();
        }
    }
    String::new()
}

fn build_openapi_model(val: &Value, fallback_title: &str) -> DocModel {
    let info = val.get("info").and_then(|v| v.as_object());
    let api_title = info
        .and_then(|i| i.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or(fallback_title)
        .to_string();
    let version = info
        .and_then(|i| i.get("version"))
        .and_then(|v| v.as_str())
        .unwrap_or("1.0.0");
    let desc = info
        .and_then(|i| i.get("description"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let mut sections = Vec::new();
    let mut meta_kv = vec![
        ("接口名称".into(), api_title.clone()),
        ("版本".into(), version.to_string()),
    ];
    if let Some(oa) = val.get("openapi").or_else(|| val.get("swagger")).and_then(|v| v.as_str()) {
        meta_kv.push(("规范版本".into(), oa.to_string()));
    }
    if !desc.is_empty() {
        meta_kv.push(("说明".into(), desc.to_string()));
    }
    sections.push(DocSection {
        level: 2,
        heading: "接口基本信息".into(),
        blocks: vec![DocBlock::KeyValueTable(meta_kv)],
    });

    if let Some(servers) = val.get("servers").and_then(|v| v.as_array()) {
        let urls: Vec<String> = servers
            .iter()
            .filter_map(|s| s.get("url").and_then(|u| u.as_str()).map(ToOwned::to_owned))
            .collect();
        if !urls.is_empty() {
            sections.push(DocSection {
                level: 2,
                heading: "服务地址".into(),
                blocks: vec![DocBlock::BulletList(urls)],
            });
        }
    }

    // Endpoints summary + detailed sections
    if let Some(paths) = val.get("paths").and_then(|v| v.as_object()) {
        let mut summary_rows = Vec::new();
        let mut detail_sections = Vec::new();

        for (path_key, item) in paths {
            let Some(methods_map) = item.as_object() else {
                continue;
            };
            for (method, op_val) in methods_map {
                let m_low = method.to_lowercase();
                if !matches!(
                    m_low.as_str(),
                    "get" | "post" | "put" | "patch" | "delete" | "head" | "options"
                ) {
                    continue;
                }
                let op = op_val.as_object();
                let summary = op
                    .and_then(|o| o.get("summary"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let tags = op
                    .and_then(|o| o.get("tags"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|t| t.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                summary_rows.push(vec![
                    method.to_uppercase(),
                    path_key.clone(),
                    summary.clone(),
                    tags,
                ]);

                let mut blocks = Vec::new();
                if let Some(op_desc) = op.and_then(|o| o.get("description")).and_then(|v| v.as_str())
                {
                    blocks.push(DocBlock::Paragraph(op_desc.to_string()));
                }
                if let Some(params) = op.and_then(|o| o.get("parameters")).and_then(|v| v.as_array()) {
                    if !params.is_empty() {
                        let p_rows = params
                            .iter()
                            .filter_map(|p| p.as_object())
                            .map(|po| {
                                vec![
                                    po.get("name").and_then(|v| v.as_str()).unwrap_or("").into(),
                                    po.get("in").and_then(|v| v.as_str()).unwrap_or("").into(),
                                    if po.get("required").and_then(|v| v.as_bool()).unwrap_or(false) {
                                        "是"
                                    } else {
                                        "否"
                                    }
                                    .into(),
                                    po.get("schema")
                                        .and_then(|s| s.get("type"))
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("-")
                                        .into(),
                                    po.get("description")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .into(),
                                ]
                            })
                            .collect();
                        blocks.push(DocBlock::DataTable {
                            headers: vec!["参数名".into(), "位置".into(), "必填".into(), "类型".into(), "说明".into()],
                            rows: p_rows,
                        });
                    }
                }
                if let Some(resps) = op.and_then(|o| o.get("responses")).and_then(|v| v.as_object()) {
                    let r_rows = resps
                        .iter()
                        .map(|(code, rv)| {
                            let d = rv
                                .get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            vec![code.clone(), d]
                        })
                        .collect();
                    blocks.push(DocBlock::DataTable {
                        headers: vec!["状态码".into(), "响应说明".into()],
                        rows: r_rows,
                    });
                }
                detail_sections.push(DocSection {
                    level: 3,
                    heading: format!("{} {}{}", method.to_uppercase(), path_key, if summary.is_empty() { String::new() } else { format!(" — {summary}") }),
                    blocks,
                });
            }
        }

        sections.push(DocSection {
            level: 2,
            heading: format!("接口清单（共 {} 个）", summary_rows.len()),
            blocks: vec![DocBlock::DataTable {
                headers: vec!["方法".into(), "路径".into(), "摘要".into(), "分组".into()],
                rows: summary_rows,
            }],
        });
        sections.extend(detail_sections);
    }

    // Schemas
    if let Some(schemas) = val
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(|s| s.as_object())
    {
        for (sname, sval) in schemas {
            if let Some(props) = sval.get("properties").and_then(|p| p.as_object()) {
                let req_set: Vec<&str> = sval
                    .get("required")
                    .and_then(|r| r.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect())
                    .unwrap_or_default();
                let rows = props
                    .iter()
                    .map(|(pk, pv)| {
                        vec![
                            pk.clone(),
                            pv.get("type").and_then(|v| v.as_str()).unwrap_or("object").into(),
                            if req_set.contains(&pk.as_str()) { "是" } else { "否" }.into(),
                            pv.get("description").and_then(|v| v.as_str()).unwrap_or("").into(),
                        ]
                    })
                    .collect();
                sections.push(DocSection {
                    level: 3,
                    heading: format!("数据模型：{sname}"),
                    blocks: vec![DocBlock::DataTable {
                        headers: vec!["字段".into(), "类型".into(), "必填".into(), "说明".into()],
                        rows,
                    }],
                });
            }
        }
    }

    DocModel {
        title: api_title,
        subtitle: Some(format!("OpenAPI 接口文档 · v{version}")),
        sections,
    }
}

/// Converts Markdown into `DocModel` so Markdown -> HTML / DOCX works with zero external deps.
pub(crate) fn build_markdown_model(raw: &str, fallback_title: &str) -> DocModel {
    let mut title = fallback_title.to_string();
    let mut title_set = false;
    let mut sections: Vec<DocSection> = Vec::new();
    let mut cur_heading = String::new();
    let mut cur_level = 2u8;
    let mut cur_blocks: Vec<DocBlock> = Vec::new();

    let lines: Vec<&str> = raw.lines().collect();
    let mut i = 0;

    let flush_section = |heading: &mut String, level: u8, blocks: &mut Vec<DocBlock>, sections: &mut Vec<DocSection>| {
        if !heading.is_empty() || !blocks.is_empty() {
            sections.push(DocSection {
                level,
                heading: std::mem::take(heading),
                blocks: std::mem::take(blocks),
            });
        }
    };

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        // Fenced code block
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim().to_string();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            cur_blocks.push(DocBlock::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // Heading
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let h_text = trimmed[hashes..].trim().to_string();
            if hashes == 1 && !title_set && sections.is_empty() && cur_blocks.is_empty() {
                title = h_text;
                title_set = true;
            } else {
                flush_section(&mut cur_heading, cur_level, &mut cur_blocks, &mut sections);
                cur_heading = h_text;
                cur_level = (hashes as u8).max(2);
            }
            i += 1;
            continue;
        }

        // Markdown table
        if trimmed.starts_with('|')
            && i + 1 < lines.len()
            && lines[i + 1].trim().starts_with('|')
            && lines[i + 1].contains("---")
        {
            let headers = split_md_row(trimmed);
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('|') {
                rows.push(split_md_row(lines[i].trim()));
                i += 1;
            }
            cur_blocks.push(DocBlock::DataTable { headers, rows });
            continue;
        }

        // Bullet list
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            let mut items = Vec::new();
            while i < lines.len() {
                let lt = lines[i].trim();
                if let Some(rest) = lt.strip_prefix("- ").or_else(|| lt.strip_prefix("* ")) {
                    items.push(rest.trim().to_string());
                    i += 1;
                } else {
                    break;
                }
            }
            cur_blocks.push(DocBlock::BulletList(items));
            continue;
        }

        if !trimmed.is_empty() {
            cur_blocks.push(DocBlock::Paragraph(trimmed.to_string()));
        }
        i += 1;
    }

    flush_section(&mut cur_heading, cur_level, &mut cur_blocks, &mut sections);

    DocModel {
        title,
        subtitle: None,
        sections,
    }
}

fn split_md_row(row: &str) -> Vec<String> {
    row.trim_matches('|')
        .split('|')
        .map(|s| s.trim().to_string())
        .collect()
}

// ============================================================================
// Renderers: Markdown / Standalone HTML / Pure-Rust OOXML .docx
// ============================================================================

pub(crate) fn render_markdown(model: &DocModel) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", model.title));
    if let Some(ref sub) = model.subtitle {
        out.push_str(&format!("> {sub}\n\n"));
    }
    for sec in &model.sections {
        if !sec.heading.is_empty() {
            let hashes = "#".repeat((sec.level as usize).clamp(2, 6));
            out.push_str(&format!("{hashes} {}\n\n", sec.heading));
        }
        for block in &sec.blocks {
            match block {
                DocBlock::Paragraph(p) => {
                    out.push_str(p);
                    out.push_str("\n\n");
                }
                DocBlock::KeyValueTable(pairs) => {
                    out.push_str("| 字段 | 值 |\n| --- | --- |\n");
                    for (k, v) in pairs {
                        out.push_str(&format!("| {} | {} |\n", md_cell(k), md_cell(v)));
                    }
                    out.push('\n');
                }
                DocBlock::DataTable { headers, rows } => {
                    if !headers.is_empty() {
                        let h_str: Vec<String> = headers.iter().map(|h| md_cell(h)).collect();
                        let sep: Vec<&str> = vec!["---"; headers.len()];
                        out.push_str(&format!("| {} |\n", h_str.join(" | ")));
                        out.push_str(&format!("| {} |\n", sep.join(" | ")));
                        for row in rows {
                            let cells: Vec<String> = (0..headers.len())
                                .map(|i| md_cell(row.get(i).map(String::as_str).unwrap_or("")))
                                .collect();
                            out.push_str(&format!("| {} |\n", cells.join(" | ")));
                        }
                        out.push('\n');
                    }
                }
                DocBlock::CodeBlock { lang, code } => {
                    out.push_str(&format!("```{lang}\n{code}\n```\n\n"));
                }
                DocBlock::BulletList(items) => {
                    for item in items {
                        out.push_str(&format!("- {item}\n"));
                    }
                    out.push('\n');
                }
            }
        }
    }
    out
}

pub(crate) fn render_standalone_html(model: &DocModel) -> String {
    let mut body = String::new();
    body.push_str(&format!("<h1>{}</h1>\n", escape_html(&model.title)));
    if let Some(ref sub) = model.subtitle {
        body.push_str(&format!("<p class=\"subtitle\">{}</p>\n", escape_html(sub)));
    }

    for sec in &model.sections {
        if !sec.heading.is_empty() {
            let lvl = sec.level.clamp(2, 6);
            body.push_str(&format!("<h{lvl}>{}</h{lvl}>\n", escape_html(&sec.heading)));
        }
        for block in &sec.blocks {
            match block {
                DocBlock::Paragraph(p) => {
                    body.push_str(&format!("<p>{}</p>\n", escape_html(p)));
                }
                DocBlock::KeyValueTable(pairs) => {
                    body.push_str("<table><thead><tr><th>字段</th><th>值</th></tr></thead><tbody>\n");
                    for (k, v) in pairs {
                        body.push_str(&format!(
                            "<tr><td class=\"kv-key\">{}</td><td>{}</td></tr>\n",
                            escape_html(k),
                            escape_html(v)
                        ));
                    }
                    body.push_str("</tbody></table>\n");
                }
                DocBlock::DataTable { headers, rows } => {
                    body.push_str("<table><thead><tr>");
                    for h in headers {
                        body.push_str(&format!("<th>{}</th>", escape_html(h)));
                    }
                    body.push_str("</tr></thead><tbody>\n");
                    for row in rows {
                        body.push_str("<tr>");
                        for idx in 0..headers.len() {
                            let val = row.get(idx).map(String::as_str).unwrap_or("");
                            body.push_str(&format!("<td>{}</td>", escape_html(val)));
                        }
                        body.push_str("</tr>\n");
                    }
                    body.push_str("</tbody></table>\n");
                }
                DocBlock::CodeBlock { code, .. } => {
                    body.push_str(&format!("<pre><code>{}</code></pre>\n", escape_html(code)));
                }
                DocBlock::BulletList(items) => {
                    body.push_str("<ul>\n");
                    for item in items {
                        body.push_str(&format!("<li>{}</li>\n", escape_html(item)));
                    }
                    body.push_str("</ul>\n");
                }
            }
        }
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>{}</title>
<style>
  :root {{
    color-scheme: light dark;
    --bg: #ffffff; --fg: #1d1d1f; --muted: #6e6e73; --border: #e5e5ea; --thead: #f5f5f7; --code: #f6f6f8; --accent: #007aff;
  }}
  @media (prefers-color-scheme: dark) {{
    :root {{
      --bg: #16171a; --fg: #f2f2f5; --muted: #8e8e93; --border: #2c2e35; --thead: #212329; --code: #1d1f24; --accent: #0a84ff;
    }}
  }}
  body {{
    font-family: -apple-system, BlinkMacSystemFont, "PingFang SC", "Segoe UI", Roboto, sans-serif;
    background: var(--bg); color: var(--fg); max-width: 960px; margin: 0 auto; padding: 36px 28px; line-height: 1.65;
  }}
  h1 {{ font-size: 28px; margin: 0 0 8px; letter-spacing: -0.02em; }}
  h2 {{ font-size: 19px; margin: 28px 0 12px; padding-bottom: 6px; border-bottom: 1px solid var(--border); }}
  h3 {{ font-size: 15.5px; margin: 20px 0 8px; }}
  .subtitle {{ color: var(--muted); margin: 0 0 24px; font-size: 13.5px; }}
  table {{ width: 100%; border-collapse: collapse; margin: 12px 0 20px; font-size: 13.5px; }}
  th, td {{ border: 1px solid var(--border); padding: 8px 12px; text-align: left; vertical-align: top; }}
  th {{ background: var(--thead); font-weight: 600; }}
  .kv-key {{ font-weight: 600; width: 28%; background: var(--thead); }}
  pre {{ background: var(--code); border: 1px solid var(--border); border-radius: 8px; padding: 14px; overflow-x: auto; font-size: 12.5px; }}
  code {{ font-family: "SF Mono", ui-monospace, Menlo, Consolas, monospace; }}
  ul {{ padding-left: 22px; }}
  li {{ margin: 4px 0; }}
</style>
</head>
<body>
{body}
</body>
</html>
"#,
        escape_html(&model.title)
    )
}

/// Pure-Rust standard OOXML Word (`.docx`) generator — zero Office / LibreOffice / Pandoc dependency!
pub(crate) fn render_ooxml_docx(model: &DocModel) -> KernelResult<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::<u8>::new());
    let mut zip = ZipWriter::new(&mut cursor);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    // 1. [Content_Types].xml
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
  <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
</Types>"#;
    zip.start_file("[Content_Types].xml", opts)
        .map_err(|e| KernelError::Internal(e.to_string()))?;
    zip.write_all(content_types.as_bytes())?;

    // 2. _rels/.rels
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
</Relationships>"#;
    zip.start_file("_rels/.rels", opts)
        .map_err(|e| KernelError::Internal(e.to_string()))?;
    zip.write_all(root_rels.as_bytes())?;

    // 3. word/_rels/document.xml.rels
    let doc_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
    zip.start_file("word/_rels/document.xml.rels", opts)
        .map_err(|e| KernelError::Internal(e.to_string()))?;
    zip.write_all(doc_rels.as_bytes())?;

    // 4. docProps/core.xml
    let now = chrono::Utc::now().to_rfc3339();
    let core_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <dc:title>{}</dc:title>
  <dc:creator>Kova Workbench</dc:creator>
  <dcterms:created xsi:type="dcterms:W3CDTF">{now}</dcterms:created>
  <dcterms:modified xsi:type="dcterms:W3CDTF">{now}</dcterms:modified>
</cp:coreProperties>"#,
        xml_escape(&model.title)
    );
    zip.start_file("docProps/core.xml", opts)
        .map_err(|e| KernelError::Internal(e.to_string()))?;
    zip.write_all(core_xml.as_bytes())?;

    // 5. word/styles.xml
    let styles_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults>
    <w:rPrDefault>
      <w:rPr>
        <w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="PingFang SC"/>
        <w:sz w:val="21"/>
        <w:szCs w:val="21"/>
      </w:rPr>
    </w:rPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/>
    <w:pPr><w:spacing w:after="120" w:line="276" w:lineRule="auto"/></w:pPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading1">
    <w:name w:val="heading 1"/>
    <w:basedOn w:val="Normal"/>
    <w:pPr><w:spacing w:before="240" w:after="120"/></w:pPr>
    <w:rPr><w:b/><w:color w:val="1D1D1F"/><w:sz w:val="36"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading2">
    <w:name w:val="heading 2"/>
    <w:basedOn w:val="Normal"/>
    <w:pPr><w:spacing w:before="220" w:after="100"/></w:pPr>
    <w:rPr><w:b/><w:color w:val="005BB5"/><w:sz w:val="28"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading3">
    <w:name w:val="heading 3"/>
    <w:basedOn w:val="Normal"/>
    <w:pPr><w:spacing w:before="180" w:after="80"/></w:pPr>
    <w:rPr><w:b/><w:color w:val="333338"/><w:sz w:val="24"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="CodeBlock">
    <w:name w:val="Code Block"/>
    <w:basedOn w:val="Normal"/>
    <w:pPr>
      <w:shd w:val="clear" w:color="auto" w:fill="F4F5F7"/>
      <w:spacing w:before="80" w:after="80" w:line="240" w:lineRule="auto"/>
    </w:pPr>
    <w:rPr>
      <w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Consolas"/>
      <w:sz w:val="18"/>
    </w:rPr>
  </w:style>
</w:styles>"#;
    zip.start_file("word/styles.xml", opts)
        .map_err(|e| KernelError::Internal(e.to_string()))?;
    zip.write_all(styles_xml.as_bytes())?;

    // 6. word/document.xml
    let mut body_xml = String::new();
    body_xml.push_str(&docx_paragraph(&model.title, Some("Heading1"), false));
    if let Some(ref sub) = model.subtitle {
        body_xml.push_str(&docx_paragraph(sub, Some("Normal"), false));
    }

    for sec in &model.sections {
        if !sec.heading.is_empty() {
            let style = match sec.level {
                1 => "Heading1",
                2 => "Heading2",
                _ => "Heading3",
            };
            body_xml.push_str(&docx_paragraph(&sec.heading, Some(style), false));
        }
        for block in &sec.blocks {
            match block {
                DocBlock::Paragraph(p) => {
                    body_xml.push_str(&docx_paragraph(p, Some("Normal"), false));
                }
                DocBlock::KeyValueTable(pairs) => {
                    let headers = vec!["字段".to_string(), "值".to_string()];
                    let rows: Vec<Vec<String>> =
                        pairs.iter().map(|(k, v)| vec![k.clone(), v.clone()]).collect();
                    body_xml.push_str(&docx_table(&headers, &rows));
                }
                DocBlock::DataTable { headers, rows } => {
                    if !headers.is_empty() {
                        body_xml.push_str(&docx_table(headers, rows));
                    }
                }
                DocBlock::CodeBlock { code, .. } => {
                    for line in code.lines() {
                        body_xml.push_str(&docx_paragraph(line, Some("CodeBlock"), false));
                    }
                }
                DocBlock::BulletList(items) => {
                    for item in items {
                        body_xml.push_str(&docx_paragraph(&format!("• {item}"), Some("Normal"), false));
                    }
                }
            }
        }
    }

    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    {body_xml}
    <w:sectPr>
      <w:pgSz w:w="11906" w:h="16838"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
    </w:sectPr>
  </w:body>
</w:document>"#
    );
    zip.start_file("word/document.xml", opts)
        .map_err(|e| KernelError::Internal(e.to_string()))?;
    zip.write_all(document_xml.as_bytes())?;

    zip.finish()
        .map_err(|e| KernelError::Internal(e.to_string()))?;
    Ok(cursor.into_inner())
}

fn docx_paragraph(text: &str, style: Option<&str>, bold: bool) -> String {
    let style_xml = style
        .map(|s| format!("<w:pPr><w:pStyle w:val=\"{s}\"/></w:pPr>"))
        .unwrap_or_default();
    let rpr = if bold { "<w:rPr><w:b/></w:rPr>" } else { "" };
    format!(
        "<w:p>{style_xml}<w:r>{rpr}<w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>\n",
        xml_escape(text)
    )
}

fn docx_table(headers: &[String], rows: &[Vec<String>]) -> String {
    let mut xml = String::from(
        "<w:tbl>\
         <w:tblPr>\
           <w:tblW w:w=\"9026\" w:type=\"dxa\"/>\
           <w:tblBorders>\
             <w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
             <w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
             <w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
             <w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
             <w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"E2E8F0\"/>\
             <w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"E2E8F0\"/>\
           </w:tblBorders>\
           <w:tblCellMar>\
             <w:top w:w=\"80\" w:type=\"dxa\"/>\
             <w:left w:w=\"120\" w:type=\"dxa\"/>\
             <w:bottom w:w=\"80\" w:type=\"dxa\"/>\
             <w:right w:w=\"120\" w:type=\"dxa\"/>\
           </w:tblCellMar>\
         </w:tblPr>",
    );

    // Header row
    xml.push_str("<w:tr>");
    for h in headers {
        xml.push_str("<w:tc><w:tcPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"EEF2F7\"/></w:tcPr>");
        xml.push_str(&docx_paragraph(h, None, true));
        xml.push_str("</w:tc>");
    }
    xml.push_str("</w:tr>\n");

    // Body rows
    for row in rows {
        xml.push_str("<w:tr>");
        for idx in 0..headers.len() {
            let cell = row.get(idx).map(String::as_str).unwrap_or("");
            xml.push_str("<w:tc>");
            xml.push_str(&docx_paragraph(cell, None, false));
            xml.push_str("</w:tc>");
        }
        xml.push_str("</w:tr>\n");
    }

    xml.push_str("</w:tbl>\n");
    xml
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Strip illegal XML 1.0 control chars
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn md_cell(raw: &str) -> String {
    raw.replace('|', "\\|").replace(['\r', '\n'], " ")
}

fn format_scalar(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
