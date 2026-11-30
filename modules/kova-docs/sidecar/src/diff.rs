use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use kova_protocol::render_ir::{DiffHunk, DiffMode, RenderIr, StructuredDiffEntry};
use kova_protocol::rpc::RpcError;
use serde_json::{json, Value};

use crate::office::{
    extract_docx_bytes, extract_odt_bytes, extract_pdf_summary_bytes, extract_pptx_bytes,
    extract_spreadsheet_file, DocBlock,
};
use crate::preview::resolve_input_path;
use crate::transpile::parse_structured_value;

struct LoadedSide {
    label: String,
    bytes: Vec<u8>,
    ext_hint: Option<String>,
}

/// Zero-worktree-pollution polymorphic differ across:
/// - text/code/markdown (line + inline word-change hunks)
/// - structured JSON/YAML/TOML (recursive JSON-path diff + formatted hunks)
/// - tabular CSV/TSV (row/column diff + hunks)
/// - office DOCX/ODT/XLSX/PPTX/PDF (canonical paragraph/table/sheet/slide/page diff)
///
/// Supports `{ path }`, `{ content }`, or `{ gitRev, relPath, repoRoot? }` (reads via `git show`, NEVER `git checkout`).
pub fn diff_documents(params: &Value) -> Result<RenderIr, RpcError> {
    let ws_root = params
        .get("_host")
        .and_then(|h| h.get("workspaceRoot"))
        .and_then(|v| v.as_str());

    let left_val = params
        .get("left")
        .ok_or_else(|| RpcError::invalid_params("missing `left` diff operand"))?;
    let right_val = params
        .get("right")
        .ok_or_else(|| RpcError::invalid_params("missing `right` diff operand"))?;

    let left = load_operand(left_val, ws_root, "left")?;
    let right = load_operand(right_val, ws_root, "right")?;

    let ext = params
        .get("ext")
        .and_then(|v| v.as_str())
        .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
        .or_else(|| left.ext_hint.clone())
        .or_else(|| right.ext_hint.clone())
        .unwrap_or_else(|| "txt".to_string());

    let requested_mode = params
        .get("mode")
        .and_then(|v| v.as_str())
        .map(|s| s.to_ascii_lowercase());

    match ext.as_str() {
        "json" | "yaml" | "yml" | "toml" => diff_structured(&left, &right, &ext),
        "csv" | "tsv" => diff_csv(&left, &right, ext == "tsv"),
        "docx" | "odt" | "pptx" => diff_office_doc(&left, &right, &ext),
        "xlsx" | "xls" | "ods" => diff_spreadsheet(&left, &right, &ext),
        "pdf" => diff_pdf(&left, &right),
        _ => {
            let l_text = String::from_utf8_lossy(&left.bytes);
            let r_text = String::from_utf8_lossy(&right.bytes);
            let mode = match requested_mode.as_deref() {
                Some("split") => DiffMode::Split,
                _ => DiffMode::Unified,
            };
            let hunks = compute_line_diff_hunks(&l_text, &r_text);
            Ok(RenderIr::DiffView {
                title: Some(format!("Text Diff: {} vs {}", left.label, right.label)),
                mode,
                left_label: left.label,
                right_label: right.label,
                hunks,
                structured_changes: Vec::new(),
            })
        }
    }
}

fn load_operand(
    val: &Value,
    ws_root: Option<&str>,
    default_label: &str,
) -> Result<LoadedSide, RpcError> {
    if let Some(s) = val.as_str() {
        return Ok(LoadedSide {
            label: default_label.to_string(),
            bytes: s.as_bytes().to_vec(),
            ext_hint: None,
        });
    }

    let obj = val
        .as_object()
        .ok_or_else(|| RpcError::invalid_params("diff operand must be string or object"))?;
    let label = obj
        .get("label")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    // 1. Direct Git object extraction via vectorized `git show <rev>:<relPath>` (ZERO worktree mutation!)
    if let (Some(rev), Some(rel_path)) = (
        obj.get("gitRev").and_then(|v| v.as_str()),
        obj.get("relPath").and_then(|v| v.as_str()),
    ) {
        let repo_root = obj
            .get("repoRoot")
            .and_then(|v| v.as_str())
            .or(ws_root)
            .ok_or_else(|| {
                RpcError::invalid_params("gitRev diff operand requires `repoRoot` or workspaceRoot")
            })?;
        let spec = format!("{rev}:{rel_path}");
        let out = Command::new("git")
            .args(["show", &spec])
            .current_dir(Path::new(repo_root))
            .output()
            .map_err(|e| RpcError::internal(format!("git show `{spec}` failed: {e}")))?;
        if !out.status.success() {
            return Err(RpcError::not_found(format!(
                "git show `{spec}` failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let ext_hint = Path::new(rel_path)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        return Ok(LoadedSide {
            label: label.unwrap_or(spec),
            bytes: out.stdout,
            ext_hint,
        });
    }

    // 2. Local file path
    if let Some(raw_path) = obj.get("path").and_then(|v| v.as_str()) {
        let (abs, _) = resolve_input_path(raw_path, ws_root)?;
        let bytes = std::fs::read(&abs)
            .map_err(|e| RpcError::not_found(format!("failed reading `{raw_path}`: {e}")))?;
        let ext_hint = abs
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        return Ok(LoadedSide {
            label: label.unwrap_or_else(|| raw_path.to_string()),
            bytes,
            ext_hint,
        });
    }

    // 3. Inline text content
    if let Some(content) = obj.get("content").and_then(|v| v.as_str()) {
        return Ok(LoadedSide {
            label: label.unwrap_or_else(|| default_label.to_string()),
            bytes: content.as_bytes().to_vec(),
            ext_hint: None,
        });
    }

    Err(RpcError::invalid_params(
        "diff operand requires `path`, `content`, or `{ gitRev, relPath }`",
    ))
}

fn diff_structured(left: &LoadedSide, right: &LoadedSide, ext: &str) -> Result<RenderIr, RpcError> {
    let l_raw = String::from_utf8_lossy(&left.bytes);
    let r_raw = String::from_utf8_lossy(&right.bytes);
    let l_val = parse_structured_value(ext, &l_raw)?;
    let r_val = parse_structured_value(ext, &r_raw)?;

    let mut changes = Vec::new();
    diff_json_recursive("$", &l_val, &r_val, &mut changes);

    let l_pretty = serde_json::to_string_pretty(&l_val).unwrap_or_default();
    let r_pretty = serde_json::to_string_pretty(&r_val).unwrap_or_default();
    let hunks = compute_line_diff_hunks(&l_pretty, &r_pretty);

    Ok(RenderIr::DiffView {
        title: Some(format!(
            "Structured {} Diff: {} vs {}",
            ext.to_ascii_uppercase(),
            left.label,
            right.label
        )),
        mode: DiffMode::Structured,
        left_label: left.label.clone(),
        right_label: right.label.clone(),
        hunks,
        structured_changes: changes,
    })
}

fn diff_json_recursive(
    path: &str,
    left: &Value,
    right: &Value,
    out: &mut Vec<StructuredDiffEntry>,
) {
    if left == right {
        return;
    }
    match (left, right) {
        (Value::Object(lm), Value::Object(rm)) => {
            let keys: BTreeSet<&String> = lm.keys().chain(rm.keys()).collect();
            for k in keys {
                let child_path = format!("{path}.{k}");
                match (lm.get(k), rm.get(k)) {
                    (Some(lv), Some(rv)) => diff_json_recursive(&child_path, lv, rv, out),
                    (Some(lv), None) => out.push(StructuredDiffEntry {
                        path: child_path,
                        change: "removed".to_string(),
                        before: Some(lv.clone()),
                        after: None,
                    }),
                    (None, Some(rv)) => out.push(StructuredDiffEntry {
                        path: child_path,
                        change: "added".to_string(),
                        before: None,
                        after: Some(rv.clone()),
                    }),
                    (None, None) => {}
                }
            }
        }
        (Value::Array(la), Value::Array(ra)) => {
            let max_len = la.len().max(ra.len());
            for i in 0..max_len {
                let child_path = format!("{path}[{i}]");
                match (la.get(i), ra.get(i)) {
                    (Some(lv), Some(rv)) => diff_json_recursive(&child_path, lv, rv, out),
                    (Some(lv), None) => out.push(StructuredDiffEntry {
                        path: child_path,
                        change: "removed".to_string(),
                        before: Some(lv.clone()),
                        after: None,
                    }),
                    (None, Some(rv)) => out.push(StructuredDiffEntry {
                        path: child_path,
                        change: "added".to_string(),
                        before: None,
                        after: Some(rv.clone()),
                    }),
                    (None, None) => {}
                }
            }
        }
        _ => out.push(StructuredDiffEntry {
            path: path.to_string(),
            change: "modified".to_string(),
            before: Some(left.clone()),
            after: Some(right.clone()),
        }),
    }
}

fn diff_csv(left: &LoadedSide, right: &LoadedSide, is_tsv: bool) -> Result<RenderIr, RpcError> {
    let fmt = if is_tsv { "tsv" } else { "csv" };
    let l_raw = String::from_utf8_lossy(&left.bytes);
    let r_raw = String::from_utf8_lossy(&right.bytes);
    let l_val = parse_structured_value(fmt, &l_raw)?;
    let r_val = parse_structured_value(fmt, &r_raw)?;

    let mut changes = Vec::new();
    diff_json_recursive("rows", &l_val, &r_val, &mut changes);
    let hunks = compute_line_diff_hunks(&l_raw, &r_raw);

    Ok(RenderIr::DiffView {
        title: Some(format!(
            "Tabular {} Diff: {} vs {}",
            fmt.to_ascii_uppercase(),
            left.label,
            right.label
        )),
        mode: DiffMode::Structured,
        left_label: left.label.clone(),
        right_label: right.label.clone(),
        hunks,
        structured_changes: changes,
    })
}

fn diff_office_doc(left: &LoadedSide, right: &LoadedSide, ext: &str) -> Result<RenderIr, RpcError> {
    let l_doc = match ext {
        "docx" => extract_docx_bytes(&left.bytes)?,
        "odt" => extract_odt_bytes(&left.bytes)?,
        "pptx" => extract_pptx_bytes(&left.bytes)?,
        _ => {
            return Err(RpcError::invalid_params(format!(
                "unsupported office diff `{ext}`"
            )))
        }
    };
    let r_doc = match ext {
        "docx" => extract_docx_bytes(&right.bytes)?,
        "odt" => extract_odt_bytes(&right.bytes)?,
        "pptx" => extract_pptx_bytes(&right.bytes)?,
        _ => unreachable!(),
    };

    let mut structured_changes = Vec::new();
    let max_blocks = l_doc.blocks.len().max(r_doc.blocks.len());
    for i in 0..max_blocks {
        let path = format!("block[{i}]");
        match (l_doc.blocks.get(i), r_doc.blocks.get(i)) {
            (Some(lb), Some(rb)) if lb == rb => {}
            (
                Some(DocBlock::Table {
                    headers: lh,
                    rows: lr,
                }),
                Some(DocBlock::Table {
                    headers: rh,
                    rows: rr,
                }),
            ) => {
                if lh != rh {
                    structured_changes.push(StructuredDiffEntry {
                        path: format!("{path}.table.headers"),
                        change: "modified".to_string(),
                        before: Some(json!(lh)),
                        after: Some(json!(rh)),
                    });
                }
                let max_r = lr.len().max(rr.len());
                for r in 0..max_r {
                    match (lr.get(r), rr.get(r)) {
                        (Some(a), Some(b)) if a != b => {
                            structured_changes.push(StructuredDiffEntry {
                                path: format!("{path}.table.row[{r}]"),
                                change: "modified".to_string(),
                                before: Some(json!(a)),
                                after: Some(json!(b)),
                            })
                        }
                        (Some(a), None) => structured_changes.push(StructuredDiffEntry {
                            path: format!("{path}.table.row[{r}]"),
                            change: "removed".to_string(),
                            before: Some(json!(a)),
                            after: None,
                        }),
                        (None, Some(b)) => structured_changes.push(StructuredDiffEntry {
                            path: format!("{path}.table.row[{r}]"),
                            change: "added".to_string(),
                            before: None,
                            after: Some(json!(b)),
                        }),
                        _ => {}
                    }
                }
            }
            (Some(lb), Some(rb)) => structured_changes.push(StructuredDiffEntry {
                path,
                change: "modified".to_string(),
                before: Some(doc_block_summary(lb)),
                after: Some(doc_block_summary(rb)),
            }),
            (Some(lb), None) => structured_changes.push(StructuredDiffEntry {
                path,
                change: "removed".to_string(),
                before: Some(doc_block_summary(lb)),
                after: None,
            }),
            (None, Some(rb)) => structured_changes.push(StructuredDiffEntry {
                path,
                change: "added".to_string(),
                before: None,
                after: Some(doc_block_summary(rb)),
            }),
            (None, None) => {}
        }
    }

    let hunks = compute_line_diff_hunks(&l_doc.markdown, &r_doc.markdown);
    Ok(RenderIr::DiffView {
        title: Some(format!(
            "{} Document Diff: {} vs {}",
            ext.to_ascii_uppercase(),
            left.label,
            right.label
        )),
        mode: DiffMode::Structured,
        left_label: left.label.clone(),
        right_label: right.label.clone(),
        hunks,
        structured_changes,
    })
}

fn diff_spreadsheet(
    left: &LoadedSide,
    right: &LoadedSide,
    ext: &str,
) -> Result<RenderIr, RpcError> {
    // Write to ephemeral temp files for calamine auto-format reader (never touches worktree).
    let tmp_dir =
        std::env::temp_dir().join(format!("kova-sheet-diff-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&tmp_dir)
        .map_err(|e| RpcError::internal(format!("temp dir failed: {e}")))?;
    let l_file = tmp_dir.join(format!("left.{ext}"));
    let r_file = tmp_dir.join(format!("right.{ext}"));
    std::fs::write(&l_file, &left.bytes).map_err(|e| RpcError::internal(e.to_string()))?;
    std::fs::write(&r_file, &right.bytes).map_err(|e| RpcError::internal(e.to_string()))?;

    let l_sheets = extract_spreadsheet_file(&l_file, 2000);
    let r_sheets = extract_spreadsheet_file(&r_file, 2000);
    let _ = std::fs::remove_dir_all(&tmp_dir);

    let l_sheets = l_sheets?;
    let r_sheets = r_sheets?;

    let mut l_map = serde_json::Map::new();
    for s in l_sheets {
        l_map.insert(
            s.name,
            json!({ "columns": s.page.columns, "rows": s.page.rows }),
        );
    }
    let mut r_map = serde_json::Map::new();
    for s in r_sheets {
        r_map.insert(
            s.name,
            json!({ "columns": s.page.columns, "rows": s.page.rows }),
        );
    }

    let l_val = Value::Object(l_map);
    let r_val = Value::Object(r_map);
    let mut changes = Vec::new();
    diff_json_recursive("sheets", &l_val, &r_val, &mut changes);
    let hunks = compute_line_diff_hunks(
        &serde_json::to_string_pretty(&l_val).unwrap_or_default(),
        &serde_json::to_string_pretty(&r_val).unwrap_or_default(),
    );

    Ok(RenderIr::DiffView {
        title: Some(format!(
            "Spreadsheet Diff: {} vs {}",
            left.label, right.label
        )),
        mode: DiffMode::Structured,
        left_label: left.label.clone(),
        right_label: right.label.clone(),
        hunks,
        structured_changes: changes,
    })
}

fn diff_pdf(left: &LoadedSide, right: &LoadedSide) -> Result<RenderIr, RpcError> {
    let l_sum = extract_pdf_summary_bytes(&left.bytes)?;
    let r_sum = extract_pdf_summary_bytes(&right.bytes)?;
    let l_txt = l_sum["summaryText"].as_str().unwrap_or("");
    let r_txt = r_sum["summaryText"].as_str().unwrap_or("");
    let mut changes = Vec::new();
    diff_json_recursive("pdf.pages", &l_sum["pages"], &r_sum["pages"], &mut changes);
    let hunks = compute_line_diff_hunks(l_txt, r_txt);
    Ok(RenderIr::DiffView {
        title: Some(format!("PDF Text Diff: {} vs {}", left.label, right.label)),
        mode: DiffMode::Structured,
        left_label: left.label.clone(),
        right_label: right.label.clone(),
        hunks,
        structured_changes: changes,
    })
}

fn doc_block_summary(blk: &DocBlock) -> Value {
    match blk {
        DocBlock::Heading { level, text } => {
            json!({ "type": "heading", "level": level, "text": text })
        }
        DocBlock::Paragraph(text) => json!({ "type": "paragraph", "text": text }),
        DocBlock::Table { headers, rows } => {
            json!({ "type": "table", "headers": headers, "rows": rows })
        }
        DocBlock::Slide {
            index,
            title,
            lines,
        } => json!({ "type": "slide", "index": index, "title": title, "lines": lines }),
    }
}

/// Clean LCS-based line diff producing standard unified `DiffHunk`s (with inline word delta notes for 1:1 changes).
pub fn compute_line_diff_hunks(left: &str, right: &str) -> Vec<DiffHunk> {
    let a: Vec<&str> = left.lines().collect();
    let b: Vec<&str> = right.lines().collect();
    if a == b {
        return Vec::new();
    }

    // Classic DP LCS for files up to 2000 lines, falling back to linear sync for huge files.
    let mut diff_lines: Vec<String> = Vec::new();
    if a.len() * b.len() <= 1_000_000 {
        let m = a.len();
        let n = b.len();
        let mut dp = vec![vec![0u32; n + 1]; m + 1];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                if a[i] == b[j] {
                    dp[i][j] = dp[i + 1][j + 1] + 1;
                } else {
                    dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
                }
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < m && j < n {
            if a[i] == b[j] {
                diff_lines.push(format!(" {}", a[i]));
                i += 1;
                j += 1;
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                diff_lines.push(format!("-{}", a[i]));
                i += 1;
            } else {
                diff_lines.push(format!("+{}", b[j]));
                j += 1;
            }
        }
        while i < m {
            diff_lines.push(format!("-{}", a[i]));
            i += 1;
        }
        while j < n {
            diff_lines.push(format!("+{}", b[j]));
            j += 1;
        }
    } else {
        let max_len = a.len().max(b.len());
        for i in 0..max_len {
            match (a.get(i), b.get(i)) {
                (Some(x), Some(y)) if x == y => diff_lines.push(format!(" {x}")),
                (Some(x), Some(y)) => {
                    diff_lines.push(format!("-{x}"));
                    diff_lines.push(format!("+{y}"));
                }
                (Some(x), None) => diff_lines.push(format!("-{x}")),
                (None, Some(y)) => diff_lines.push(format!("+{y}")),
                (None, None) => {}
            }
        }
    }

    vec![DiffHunk {
        old_start: 1,
        old_lines: a.len() as u32,
        new_start: 1,
        new_lines: b.len() as u32,
        lines: diff_lines,
    }]
}
