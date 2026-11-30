use std::path::{Path, PathBuf};

use kova_protocol::rpc::RpcError;
use regex::Regex;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::office::{extract_docx_bytes, render_blocks_to_extracted, write_docx_bytes, DocBlock};

/// Result of a pure-Rust transpile or conversion operation, carrying kernel Artifact registration hints.
#[derive(Debug, Clone)]
pub struct TranspileOutcome {
    pub output_path: PathBuf,
    pub mime: String,
    pub kind: String,
    pub size_bytes: u64,
}

/// Atomically writes `bytes` to `target_path` via a same-directory temporary file.
/// Refuses with `RpcErrorCode::Conflict` if `target_path` already exists and `!overwrite`.
pub fn atomic_write_guarded(
    target_path: &Path,
    bytes: &[u8],
    overwrite: bool,
) -> Result<u64, RpcError> {
    if target_path.exists() && !overwrite {
        return Err(RpcError::conflict(format!(
            "target file `{}` already exists; pass `overwrite: true` to replace it",
            target_path.display()
        )));
    }
    let parent = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| RpcError::internal(format!("failed creating output directory: {e}")))?;

    let tmp_name = format!(".kova-tmp-{}.part", Uuid::new_v4().simple());
    let tmp_path = parent.join(tmp_name);
    if let Err(e) = std::fs::write(&tmp_path, bytes) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(RpcError::internal(format!("temp file write failed: {e}")));
    }

    // Re-check overwrite guard right before atomic rename.
    if target_path.exists() && !overwrite {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(RpcError::conflict(format!(
            "target file `{}` already exists; pass `overwrite: true` to replace it",
            target_path.display()
        )));
    }

    std::fs::rename(&tmp_path, target_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        RpcError::internal(format!(
            "atomic rename to `{}` failed: {e}",
            target_path.display()
        ))
    })?;

    Ok(bytes.len() as u64)
}

/// Zero-dependency pure-Rust transpiler supporting:
/// - `json / yaml / toml / csv / tsv / sql / openapi` -> `markdown / html / docx`
/// - `json <-> yaml <-> toml <-> csv` interchange
pub fn transpile_file(
    input_path: &Path,
    output_path: &Path,
    source_format: Option<&str>,
    target_format: &str,
    title_override: Option<&str>,
    overwrite: bool,
) -> Result<TranspileOutcome, RpcError> {
    let raw = std::fs::read_to_string(input_path).map_err(|e| {
        RpcError::not_found(format!(
            "failed reading input `{}`: {e}",
            input_path.display()
        ))
    })?;

    let detected_src = detect_source_format(input_path, source_format, &raw);
    let target = normalize_target_format(target_format)?;
    let doc_title = title_override.map(str::to_string).unwrap_or_else(|| {
        input_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Document Report")
            .to_string()
    });

    // Structured data interchange (`json <-> yaml <-> toml <-> csv`)
    if matches!(target.as_str(), "json" | "yaml" | "toml" | "csv") {
        let val = parse_structured_value(&detected_src, &raw)?;
        let (out_bytes, mime) = serialize_structured_value(&target, &val)?;
        let size = atomic_write_guarded(output_path, &out_bytes, overwrite)?;
        return Ok(TranspileOutcome {
            output_path: output_path.to_path_buf(),
            mime: mime.to_string(),
            kind: format!("transpiled-{target}"),
            size_bytes: size,
        });
    }

    // Document report generation (`md` / `html` / `docx`)
    let blocks = build_doc_blocks(&detected_src, &raw, &doc_title)?;
    let (out_bytes, mime, kind) = match target.as_str() {
        "md" => {
            let extracted = render_blocks_to_extracted(blocks);
            (
                extracted.markdown.into_bytes(),
                "text/markdown; charset=utf-8",
                "transpiled-markdown",
            )
        }
        "html" => {
            let html = render_blocks_to_html(&doc_title, &blocks);
            (
                html.into_bytes(),
                "text/html; charset=utf-8",
                "transpiled-html",
            )
        }
        "docx" => {
            let bytes = write_docx_bytes(&doc_title, &blocks)?;
            // Self-validate generated OOXML bytes by re-parsing before atomic commit!
            let _ = extract_docx_bytes(&bytes)?;
            (
                bytes,
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                "transpiled-docx",
            )
        }
        other => {
            return Err(RpcError::invalid_params(format!(
                "unsupported pure-Rust target format `{other}`"
            )));
        }
    };

    let size = atomic_write_guarded(output_path, &out_bytes, overwrite)?;
    Ok(TranspileOutcome {
        output_path: output_path.to_path_buf(),
        mime: mime.to_string(),
        kind: kind.to_string(),
        size_bytes: size,
    })
}

fn detect_source_format(path: &Path, explicit: Option<&str>, content: &str) -> String {
    if let Some(s) = explicit.map(|x| x.to_ascii_lowercase()) {
        if s != "auto" && !s.is_empty() {
            return s;
        }
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "json" | "yaml" | "yml")
        && (content.contains("\"openapi\"")
            || content.contains("openapi:")
            || content.contains("\"swagger\"")
            || content.contains("swagger:"))
    {
        return "openapi".to_string();
    }
    match ext.as_str() {
        "yml" => "yaml".to_string(),
        "json" | "yaml" | "toml" | "csv" | "tsv" | "sql" | "md" | "markdown" => ext,
        _ => "txt".to_string(),
    }
}

fn normalize_target_format(raw: &str) -> Result<String, RpcError> {
    match raw
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "md" | "markdown" => Ok("md".to_string()),
        "html" | "htm" => Ok("html".to_string()),
        "docx" => Ok("docx".to_string()),
        "json" => Ok("json".to_string()),
        "yaml" | "yml" => Ok("yaml".to_string()),
        "toml" => Ok("toml".to_string()),
        "csv" => Ok("csv".to_string()),
        other => Err(RpcError::invalid_params(format!(
            "unsupported targetFormat `{other}`"
        ))),
    }
}

pub fn parse_structured_value(format: &str, raw: &str) -> Result<Value, RpcError> {
    match format {
        "json" | "openapi" => serde_json::from_str(raw)
            .or_else(|_| serde_yaml::from_str(raw))
            .map_err(|e| RpcError::invalid_params(format!("invalid JSON/OpenAPI input: {e}"))),
        "yaml" | "yml" => serde_yaml::from_str(raw)
            .map_err(|e| RpcError::invalid_params(format!("invalid YAML input: {e}"))),
        "toml" => {
            let tv: toml::Value = toml::from_str(raw)
                .map_err(|e| RpcError::invalid_params(format!("invalid TOML input: {e}")))?;
            serde_json::to_value(tv).map_err(|e| RpcError::internal(e.to_string()))
        }
        "csv" | "tsv" => {
            let delim = if format == "tsv" { b'\t' } else { b',' };
            let mut rdr = csv::ReaderBuilder::new()
                .delimiter(delim)
                .from_reader(raw.as_bytes());
            let headers: Vec<String> = rdr
                .headers()
                .map_err(|e| RpcError::invalid_params(format!("invalid CSV header: {e}")))?
                .iter()
                .map(str::to_string)
                .collect();
            let mut rows = Vec::new();
            for rec in rdr.records() {
                let rec =
                    rec.map_err(|e| RpcError::invalid_params(format!("invalid CSV row: {e}")))?;
                let mut obj = Map::new();
                for (i, h) in headers.iter().enumerate() {
                    obj.insert(h.clone(), json!(rec.get(i).unwrap_or("")));
                }
                rows.push(Value::Object(obj));
            }
            Ok(Value::Array(rows))
        }
        other => Err(RpcError::invalid_params(format!(
            "format `{other}` cannot be parsed as structured JSON/YAML/TOML/CSV interchange data"
        ))),
    }
}

fn serialize_structured_value(
    target: &str,
    val: &Value,
) -> Result<(Vec<u8>, &'static str), RpcError> {
    match target {
        "json" => {
            let s = serde_json::to_string_pretty(val)
                .map_err(|e| RpcError::internal(format!("JSON encode failed: {e}")))?;
            Ok((s.into_bytes(), "application/json; charset=utf-8"))
        }
        "yaml" => {
            let s = serde_yaml::to_string(val)
                .map_err(|e| RpcError::internal(format!("YAML encode failed: {e}")))?;
            Ok((s.into_bytes(), "application/yaml; charset=utf-8"))
        }
        "toml" => {
            let wrapped = if val.is_object() {
                val.clone()
            } else {
                json!({ "items": val })
            };
            let tv: toml::Value = serde_json::from_value(wrapped).map_err(|e| {
                RpcError::invalid_params(format!("value not representable in TOML: {e}"))
            })?;
            let s = toml::to_string_pretty(&tv)
                .map_err(|e| RpcError::invalid_params(format!("TOML encode failed: {e}")))?;
            Ok((s.into_bytes(), "application/toml; charset=utf-8"))
        }
        "csv" => {
            let arr = val.as_array().ok_or_else(|| {
                RpcError::invalid_params("CSV output requires a JSON/YAML array of objects")
            })?;
            let mut headers: Vec<String> = Vec::new();
            for item in arr {
                if let Some(obj) = item.as_object() {
                    for k in obj.keys() {
                        if !headers.contains(k) {
                            headers.push(k.clone());
                        }
                    }
                }
            }
            let mut wtr = csv::Writer::from_writer(Vec::new());
            wtr.write_record(&headers)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            for item in arr {
                let row: Vec<String> = headers
                    .iter()
                    .map(|h| item.get(h).map(json_val_compact).unwrap_or_default())
                    .collect();
                wtr.write_record(&row)
                    .map_err(|e| RpcError::internal(e.to_string()))?;
            }
            let data = wtr
                .into_inner()
                .map_err(|e| RpcError::internal(e.to_string()))?;
            Ok((data, "text/csv; charset=utf-8"))
        }
        other => Err(RpcError::invalid_params(format!(
            "unsupported structured target `{other}`"
        ))),
    }
}

fn build_doc_blocks(src_format: &str, raw: &str, title: &str) -> Result<Vec<DocBlock>, RpcError> {
    match src_format {
        "openapi" => build_openapi_blocks(raw, title),
        "sql" => Ok(build_sql_ddl_blocks(raw, title)),
        "csv" | "tsv" => {
            let delim = if src_format == "tsv" { b'\t' } else { b',' };
            let mut rdr = csv::ReaderBuilder::new()
                .delimiter(delim)
                .from_reader(raw.as_bytes());
            let headers: Vec<String> = rdr
                .headers()
                .map_err(|e| RpcError::invalid_params(format!("CSV parse error: {e}")))?
                .iter()
                .map(str::to_string)
                .collect();
            let mut rows = Vec::new();
            for r in rdr.records().flatten() {
                rows.push(r.iter().map(str::to_string).collect());
            }
            Ok(vec![
                DocBlock::Heading {
                    level: 1,
                    text: title.to_string(),
                },
                DocBlock::Paragraph(format!(
                    "Tabular dataset with {} columns and {} rows.",
                    headers.len(),
                    rows.len()
                )),
                DocBlock::Table { headers, rows },
            ])
        }
        "json" | "yaml" | "yml" | "toml" => {
            let val = parse_structured_value(src_format, raw)?;
            Ok(build_generic_structured_blocks(title, &val))
        }
        "md" | "markdown" => Ok(parse_markdown_to_blocks(raw)),
        _ => {
            let mut blocks = vec![DocBlock::Heading {
                level: 1,
                text: title.to_string(),
            }];
            for para in raw.split("\n\n") {
                let t = para.trim();
                if !t.is_empty() {
                    blocks.push(DocBlock::Paragraph(t.to_string()));
                }
            }
            Ok(blocks)
        }
    }
}

fn build_openapi_blocks(raw: &str, fallback_title: &str) -> Result<Vec<DocBlock>, RpcError> {
    let spec = parse_structured_value("openapi", raw)?;
    let api_title = spec
        .pointer("/info/title")
        .and_then(|v| v.as_str())
        .unwrap_or(fallback_title);
    let version = spec
        .pointer("/info/version")
        .and_then(|v| v.as_str())
        .unwrap_or("1.0.0");
    let desc = spec
        .pointer("/info/description")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let mut blocks = vec![DocBlock::Heading {
        level: 1,
        text: format!("{api_title} (v{version})"),
    }];
    if !desc.is_empty() {
        blocks.push(DocBlock::Paragraph(desc.to_string()));
    }

    if let Some(servers) = spec.get("servers").and_then(|v| v.as_array()) {
        if !servers.is_empty() {
            blocks.push(DocBlock::Heading {
                level: 2,
                text: "Servers".to_string(),
            });
            let rows: Vec<Vec<String>> = servers
                .iter()
                .map(|s| {
                    vec![
                        s.get("url")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        s.get("description")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    ]
                })
                .collect();
            blocks.push(DocBlock::Table {
                headers: vec!["URL".into(), "Description".into()],
                rows,
            });
        }
    }

    if let Some(paths) = spec.get("paths").and_then(|v| v.as_object()) {
        blocks.push(DocBlock::Heading {
            level: 2,
            text: "API Endpoints".to_string(),
        });
        let mut rows = Vec::new();
        for (path, methods_val) in paths {
            if let Some(methods) = methods_val.as_object() {
                for (method, op) in methods {
                    if !matches!(
                        method.to_ascii_lowercase().as_str(),
                        "get" | "post" | "put" | "patch" | "delete" | "head" | "options"
                    ) {
                        continue;
                    }
                    let summary = op
                        .get("summary")
                        .or_else(|| op.get("operationId"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let responses = op
                        .get("responses")
                        .and_then(|v| v.as_object())
                        .map(|m| m.keys().cloned().collect::<Vec<_>>().join(", "))
                        .unwrap_or_default();
                    rows.push(vec![
                        method.to_ascii_uppercase(),
                        path.clone(),
                        summary.to_string(),
                        responses,
                    ]);
                }
            }
        }
        blocks.push(DocBlock::Table {
            headers: vec![
                "Method".into(),
                "Path".into(),
                "Summary".into(),
                "Responses".into(),
            ],
            rows,
        });
    }

    if let Some(schemas) = spec
        .pointer("/components/schemas")
        .or_else(|| spec.get("definitions"))
        .and_then(|v| v.as_object())
    {
        blocks.push(DocBlock::Heading {
            level: 2,
            text: "Data Schemas".to_string(),
        });
        for (schema_name, schema_def) in schemas {
            blocks.push(DocBlock::Heading {
                level: 3,
                text: schema_name.clone(),
            });
            let required: Vec<&str> = schema_def
                .get("required")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                .unwrap_or_default();
            if let Some(props) = schema_def.get("properties").and_then(|v| v.as_object()) {
                let mut rows = Vec::new();
                for (pname, pdef) in props {
                    let ptype = pdef
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("object");
                    let pdesc = pdef
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    rows.push(vec![
                        pname.clone(),
                        ptype.to_string(),
                        if required.contains(&pname.as_str()) {
                            "yes".into()
                        } else {
                            "no".into()
                        },
                        pdesc.to_string(),
                    ]);
                }
                blocks.push(DocBlock::Table {
                    headers: vec![
                        "Property".into(),
                        "Type".into(),
                        "Required".into(),
                        "Description".into(),
                    ],
                    rows,
                });
            }
        }
    }

    Ok(blocks)
}

fn build_sql_ddl_blocks(sql: &str, title: &str) -> Vec<DocBlock> {
    let mut blocks = vec![DocBlock::Heading {
        level: 1,
        text: format!("SQL Schema Report: {title}"),
    }];

    let re = Regex::new(
        r#"(?is)CREATE\s+TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?[`"\[]?([a-zA-Z0-9_.\-]+)[`"\]]?\s*\(([^;]+?)\)\s*;"#,
    )
    .unwrap();

    let mut found = 0usize;
    for caps in re.captures_iter(sql) {
        found += 1;
        let table_name = caps.get(1).map(|m| m.as_str()).unwrap_or("table");
        let body = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        blocks.push(DocBlock::Heading {
            level: 2,
            text: format!("Table `{table_name}`"),
        });

        let mut rows = Vec::new();
        for line in body.lines() {
            let trimmed = line.trim().trim_end_matches(',');
            if trimmed.is_empty() || trimmed.starts_with("--") {
                continue;
            }
            let upper = trimmed.to_ascii_uppercase();
            if upper.starts_with("PRIMARY KEY")
                || upper.starts_with("FOREIGN KEY")
                || upper.starts_with("CONSTRAINT")
                || upper.starts_with("UNIQUE")
                || upper.starts_with("CHECK")
            {
                rows.push(vec!["(constraint)".into(), "".into(), trimmed.to_string()]);
                continue;
            }
            let mut parts = trimmed.split_whitespace();
            let col = parts
                .next()
                .unwrap_or("")
                .trim_matches(|c| matches!(c, '`' | '"'));
            let col_type = parts.next().unwrap_or("ANY");
            let rest: Vec<&str> = parts.collect();
            rows.push(vec![col.to_string(), col_type.to_string(), rest.join(" ")]);
        }
        blocks.push(DocBlock::Table {
            headers: vec!["Column".into(), "Type".into(), "Constraints".into()],
            rows,
        });
    }

    if found == 0 {
        blocks.push(DocBlock::Paragraph(
            "No CREATE TABLE statements detected; raw SQL summary follows.".to_string(),
        ));
        blocks.push(DocBlock::Paragraph(sql.trim().to_string()));
    }
    blocks
}

fn build_generic_structured_blocks(title: &str, val: &Value) -> Vec<DocBlock> {
    let mut blocks = vec![DocBlock::Heading {
        level: 1,
        text: title.to_string(),
    }];

    match val {
        Value::Array(arr) if arr.iter().all(|v| v.is_object()) && !arr.is_empty() => {
            let mut headers: Vec<String> = Vec::new();
            for item in arr {
                if let Some(obj) = item.as_object() {
                    for k in obj.keys() {
                        if !headers.contains(k) {
                            headers.push(k.clone());
                        }
                    }
                }
            }
            let rows: Vec<Vec<String>> = arr
                .iter()
                .map(|item| {
                    headers
                        .iter()
                        .map(|h| item.get(h).map(json_val_compact).unwrap_or_default())
                        .collect()
                })
                .collect();
            blocks.push(DocBlock::Table { headers, rows });
        }
        Value::Object(map) => {
            let mut scalar_rows = Vec::new();
            let mut nested_sections = Vec::new();
            for (k, v) in map {
                if v.is_object() || v.is_array() {
                    nested_sections.push((k.clone(), v));
                } else {
                    scalar_rows.push(vec![k.clone(), json_val_compact(v)]);
                }
            }
            if !scalar_rows.is_empty() {
                blocks.push(DocBlock::Heading {
                    level: 2,
                    text: "Overview".to_string(),
                });
                blocks.push(DocBlock::Table {
                    headers: vec!["Key".into(), "Value".into()],
                    rows: scalar_rows,
                });
            }
            for (k, v) in nested_sections {
                blocks.push(DocBlock::Heading { level: 2, text: k });
                let sub = build_generic_structured_blocks("", v);
                for b in sub {
                    if !matches!(&b, DocBlock::Heading { text, .. } if text.is_empty()) {
                        blocks.push(b);
                    }
                }
            }
        }
        other => {
            blocks.push(DocBlock::Paragraph(json_val_compact(other)));
        }
    }

    blocks
}

fn parse_markdown_to_blocks(md: &str) -> Vec<DocBlock> {
    let mut blocks = Vec::new();
    let mut para_buf = Vec::new();

    for line in md.lines() {
        let trimmed = line.trim();
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            if !para_buf.is_empty() {
                blocks.push(DocBlock::Paragraph(para_buf.join(" ")));
                para_buf.clear();
            }
            blocks.push(DocBlock::Heading {
                level: hashes as u8,
                text: trimmed[hashes + 1..].trim().to_string(),
            });
        } else if trimmed.is_empty() {
            if !para_buf.is_empty() {
                blocks.push(DocBlock::Paragraph(para_buf.join(" ")));
                para_buf.clear();
            }
        } else {
            para_buf.push(trimmed.to_string());
        }
    }
    if !para_buf.is_empty() {
        blocks.push(DocBlock::Paragraph(para_buf.join(" ")));
    }
    blocks
}

fn render_blocks_to_html(title: &str, blocks: &[DocBlock]) -> String {
    let mut html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\"/>\n\
         <title>{}</title>\n\
         <style>body{{font-family:-apple-system,BlinkMacSystemFont,sans-serif;max-width:960px;margin:2rem auto;padding:0 1rem;line-height:1.6;color:#111}}\
         table{{border-collapse:collapse;width:100%;margin:1rem 0}}th,td{{border:1px solid #d4d4d8;padding:0.45rem 0.7rem;text-align:left}}th{{background:#f4f4f5}}</style>\n\
         </head>\n<body>\n",
        html_escape(title)
    );
    for blk in blocks {
        match blk {
            DocBlock::Heading { level, text } => {
                let l = (*level).clamp(1, 6);
                html.push_str(&format!("<h{l}>{}</h{l}>\n", html_escape(text)));
            }
            DocBlock::Paragraph(text) => {
                html.push_str(&format!("<p>{}</p>\n", html_escape(text)));
            }
            DocBlock::Table { headers, rows } => {
                html.push_str("<table><thead><tr>");
                for h in headers {
                    html.push_str(&format!("<th>{}</th>", html_escape(h)));
                }
                html.push_str("</tr></thead><tbody>");
                for r in rows {
                    html.push_str("<tr>");
                    for c in r {
                        html.push_str(&format!("<td>{}</td>", html_escape(c)));
                    }
                    html.push_str("</tr>");
                }
                html.push_str("</tbody></table>\n");
            }
            DocBlock::Slide {
                index,
                title: stitle,
                lines,
            } => {
                html.push_str(&format!(
                    "<section><h2>Slide {index}: {}</h2><ul>",
                    html_escape(stitle)
                ));
                for l in lines {
                    html.push_str(&format!("<li>{}</li>", html_escape(l)));
                }
                html.push_str("</ul></section>\n");
            }
        }
    }
    html.push_str("</body>\n</html>\n");
    html
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn json_val_compact(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
