use serde::{Deserialize, Serialize};
use serde_json::Value;
use similar::{ChangeTag, TextDiff};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::error::{KernelError, KernelResult};
use crate::fs as kfs;
use crate::platform;
use crate::preview::extract::{extract_canonical_for_diff, CanonicalDiffDoc};

const MAX_DIFF_LINES: usize = 6000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineDiffSegment {
    pub kind: String, // "equal" | "add" | "del"
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLineItem {
    pub kind: String, // "equal" | "add" | "del" | "hunk"
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
    #[serde(default)]
    pub inline_segments: Vec<InlineDiffSegment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredDiffItem {
    pub path: String,
    pub kind: String, // "added" | "removed" | "changed"
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffResponse {
    pub left_label: String,
    pub right_label: String,
    pub mode: String, // "text" | "structured" | "document" | "binary"
    pub file_type: String,
    pub unified_diff: String,
    pub lines: Vec<DiffLineItem>,
    #[serde(default)]
    pub structured_changes: Vec<StructuredDiffItem>,
    pub additions: usize,
    pub deletions: usize,
    pub unchanged: usize,
    pub truncated: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Compares any two local files (code, JSON/YAML/TOML/CSV, DOCX/XLSX/PPTX/PDF/MD, etc.).
pub fn diff_files(left_path: &Path, right_path: &Path) -> KernelResult<DiffResponse> {
    if !left_path.is_file() {
        return Err(KernelError::NotFound(format!(
            "左侧对比文件不存在：{}",
            left_path.display()
        )));
    }
    if !right_path.is_file() {
        return Err(KernelError::NotFound(format!(
            "右侧对比文件不存在：{}",
            right_path.display()
        )));
    }

    let left_name = left_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "left".into());
    let right_name = right_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "right".into());

    let left_doc = extract_canonical_for_diff(left_path, &left_name)?;
    let right_doc = extract_canonical_for_diff(right_path, &right_name)?;

    Ok(compute_doc_diff(
        &left_path.to_string_lossy(),
        &right_path.to_string_lossy(),
        left_doc,
        right_doc,
    ))
}

/// Compares two Git revisions (or working tree `"__WORKING__"` / empty `"__EMPTY__"`) of a project file.
///
/// Zero working-tree pollution invariant:
/// Historical objects are ALWAYS extracted via `git show <rev>:<rel_path>` into memory / private tempdir;
/// `git checkout` or `git switch` is NEVER invoked.
pub fn diff_git_file(
    project_root: &Path,
    rel_path: &str,
    base_rev: &str,
    target_rev: &str,
) -> KernelResult<DiffResponse> {
    // Validate rel_path cannot escape project root
    let resolved_working = kfs::resolve_project_path(project_root, rel_path)?;
    let normalized_rel = rel_path.trim().trim_start_matches("./").replace('\\', "/");
    if normalized_rel.is_empty() {
        return Err(KernelError::InvalidInput("文件路径不能为空".into()));
    }

    let file_name = Path::new(&normalized_rel)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());

    let tmp_dir = tempfile::tempdir()?;
    let left_file = materialize_git_revision(
        project_root,
        &resolved_working,
        &normalized_rel,
        base_rev,
        &tmp_dir.path().join(format!("left_{file_name}")),
    )?;
    let right_file = materialize_git_revision(
        project_root,
        &resolved_working,
        &normalized_rel,
        target_rev,
        &tmp_dir.path().join(format!("right_{file_name}")),
    )?;

    let left_doc = if let Some(ref p) = left_file {
        extract_canonical_for_diff(p, &file_name)?
    } else {
        CanonicalDiffDoc {
            mode: "text",
            file_type: "empty".into(),
            text: String::new(),
            parsed_json: None,
            csv_rows: None,
            warnings: Vec::new(),
        }
    };

    let right_doc = if let Some(ref p) = right_file {
        extract_canonical_for_diff(p, &file_name)?
    } else {
        CanonicalDiffDoc {
            mode: "text",
            file_type: "empty".into(),
            text: String::new(),
            parsed_json: None,
            csv_rows: None,
            warnings: Vec::new(),
        }
    };

    let left_label = format!("{normalized_rel} ({})", human_rev_label(base_rev));
    let right_label = format!("{normalized_rel} ({})", human_rev_label(target_rev));

    Ok(compute_doc_diff(&left_label, &right_label, left_doc, right_doc))
}

fn human_rev_label(rev: &str) -> String {
    match rev.trim() {
        "__WORKING__" => "工作区".into(),
        "__EMPTY__" | "" => "空版本".into(),
        ":0" => "暂存区".into(),
        other if other.len() > 12 && other.chars().all(|c| c.is_ascii_hexdigit()) => {
            other[..8].to_string()
        }
        other => other.to_string(),
    }
}

/// Returns `Ok(Some(path))` if revision has bytes for the file, or `Ok(None)` if file does not exist in that rev.
fn materialize_git_revision(
    project_root: &Path,
    working_path: &Path,
    git_rel_path: &str,
    rev: &str,
    dest_path: &Path,
) -> KernelResult<Option<std::path::PathBuf>> {
    let trimmed = rev.trim();
    if trimmed.is_empty() || trimmed == "__EMPTY__" {
        return Ok(None);
    }
    if trimmed == "__WORKING__" {
        if working_path.is_file() {
            return Ok(Some(working_path.to_path_buf()));
        }
        return Ok(None);
    }

    let spec = if trimmed == ":0" {
        format!(":0:{git_rel_path}")
    } else {
        format!("{trimmed}:{git_rel_path}")
    };

    let mut cmd = Command::new("git");
    cmd.args(["show", &spec])
        .current_dir(project_root)
        .env("PATH", platform::resolved_user_path())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    platform::configure_command_for_process_tree(&mut cmd);

    let out = cmd
        .output()
        .map_err(|e| KernelError::Execution(format!("无法执行 git show：{e}")))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).to_lowercase();
        // File did not exist at that commit (newly added or deleted) -> treat as empty side
        if stderr.contains("exists on disk, but not in")
            || stderr.contains("does not exist in")
            || stderr.contains("path '")
            || stderr.contains("invalid object name")
        {
            return Ok(None);
        }
        return Err(KernelError::Execution(format!(
            "git show {spec} 失败：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }

    fs::write(dest_path, &out.stdout)?;
    Ok(Some(dest_path.to_path_buf()))
}

fn compute_doc_diff(
    left_label: &str,
    right_label: &str,
    left: CanonicalDiffDoc,
    right: CanonicalDiffDoc,
) -> DiffResponse {
    let mode = if right.mode != "text" && right.file_type != "empty" {
        right.mode
    } else {
        left.mode
    };
    let file_type = if right.file_type != "empty" {
        right.file_type.clone()
    } else {
        left.file_type.clone()
    };

    let mut warnings = left.warnings;
    for w in right.warnings {
        if !warnings.iter().any(|x| x == &w) {
            warnings.push(w);
        }
    }

    let mut structured_changes = Vec::new();
    if let (Some(lv), Some(rv)) = (&left.parsed_json, &right.parsed_json) {
        diff_json_values("", lv, rv, &mut structured_changes, 1000);
    } else if let (Some(lr), Some(rr)) = (&left.csv_rows, &right.csv_rows) {
        diff_csv_tables(lr, rr, &mut structured_changes, 1000);
    }

    let text_diff = TextDiff::from_lines(&left.text, &right.text);
    let unified_diff = text_diff
        .unified_diff()
        .context_radius(3)
        .header(left_label, right_label)
        .to_string();

    let mut lines: Vec<DiffLineItem> = Vec::new();
    let mut additions = 0usize;
    let mut deletions = 0usize;
    let mut unchanged = 0usize;
    let mut truncated = false;

    for change in text_diff.iter_all_changes() {
        let raw_text = change.value().trim_end_matches(&['\r', '\n'][..]).to_string();
        match change.tag() {
            ChangeTag::Equal => unchanged += 1,
            ChangeTag::Insert => additions += 1,
            ChangeTag::Delete => deletions += 1,
        }
        if lines.len() < MAX_DIFF_LINES {
            let kind = match change.tag() {
                ChangeTag::Equal => "equal",
                ChangeTag::Insert => "add",
                ChangeTag::Delete => "del",
            };
            lines.push(DiffLineItem {
                kind: kind.to_string(),
                old_line: change.old_index().map(|i| i + 1),
                new_line: change.new_index().map(|i| i + 1),
                text: raw_text,
                inline_segments: Vec::new(),
            });
        } else {
            truncated = true;
        }
    }

    // Compute inline character-level highlights on paired delete/add blocks
    annotate_inline_segments(&mut lines);

    DiffResponse {
        left_label: left_label.to_string(),
        right_label: right_label.to_string(),
        mode: mode.to_string(),
        file_type,
        unified_diff,
        lines,
        structured_changes,
        additions,
        deletions,
        unchanged,
        truncated,
        warnings,
    }
}

fn annotate_inline_segments(lines: &mut [DiffLineItem]) {
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind != "del" {
            i += 1;
            continue;
        }
        let del_start = i;
        while i < lines.len() && lines[i].kind == "del" {
            i += 1;
        }
        let del_end = i;
        let add_start = i;
        while i < lines.len() && lines[i].kind == "add" {
            i += 1;
        }
        let add_end = i;

        let pairs = (del_end - del_start).min(add_end - add_start);
        for k in 0..pairs {
            let old_txt = lines[del_start + k].text.clone();
            let new_txt = lines[add_start + k].text.clone();
            if old_txt.len() > 2000 || new_txt.len() > 2000 {
                continue;
            }
            let char_diff = TextDiff::from_chars(&old_txt, &new_txt);
            let mut old_segs = Vec::new();
            let mut new_segs = Vec::new();
            for ch in char_diff.iter_all_changes() {
                let s = ch.value();
                match ch.tag() {
                    ChangeTag::Equal => {
                        push_seg(&mut old_segs, "equal", s);
                        push_seg(&mut new_segs, "equal", s);
                    }
                    ChangeTag::Delete => push_seg(&mut old_segs, "del", s),
                    ChangeTag::Insert => push_seg(&mut new_segs, "add", s),
                }
            }
            lines[del_start + k].inline_segments = old_segs;
            lines[add_start + k].inline_segments = new_segs;
        }
    }
}

fn push_seg(segs: &mut Vec<InlineDiffSegment>, kind: &str, text: &str) {
    if let Some(last) = segs.last_mut() {
        if last.kind == kind {
            last.text.push_str(text);
            return;
        }
    }
    segs.push(InlineDiffSegment {
        kind: kind.to_string(),
        text: text.to_string(),
    });
}

fn diff_json_values(
    prefix: &str,
    left: &Value,
    right: &Value,
    out: &mut Vec<StructuredDiffItem>,
    cap: usize,
) {
    if out.len() >= cap || left == right {
        return;
    }

    match (left, right) {
        (Value::Object(lm), Value::Object(rm)) => {
            let mut keys: BTreeSet<&String> = BTreeSet::new();
            keys.extend(lm.keys());
            keys.extend(rm.keys());
            for k in keys {
                if out.len() >= cap {
                    break;
                }
                let path = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                match (lm.get(k), rm.get(k)) {
                    (Some(lv), Some(rv)) => diff_json_values(&path, lv, rv, out, cap),
                    (Some(lv), None) => out.push(StructuredDiffItem {
                        path,
                        kind: "removed".into(),
                        before: Some(compact_val(lv)),
                        after: None,
                    }),
                    (None, Some(rv)) => out.push(StructuredDiffItem {
                        path,
                        kind: "added".into(),
                        before: None,
                        after: Some(compact_val(rv)),
                    }),
                    (None, None) => {}
                }
            }
        }
        (Value::Array(la), Value::Array(ra)) => {
            let max_len = la.len().max(ra.len());
            for idx in 0..max_len {
                if out.len() >= cap {
                    break;
                }
                let path = format!("{prefix}[{idx}]");
                match (la.get(idx), ra.get(idx)) {
                    (Some(lv), Some(rv)) => diff_json_values(&path, lv, rv, out, cap),
                    (Some(lv), None) => out.push(StructuredDiffItem {
                        path,
                        kind: "removed".into(),
                        before: Some(compact_val(lv)),
                        after: None,
                    }),
                    (None, Some(rv)) => out.push(StructuredDiffItem {
                        path,
                        kind: "added".into(),
                        before: None,
                        after: Some(compact_val(rv)),
                    }),
                    (None, None) => {}
                }
            }
        }
        _ => {
            out.push(StructuredDiffItem {
                path: if prefix.is_empty() {
                    "$".into()
                } else {
                    prefix.to_string()
                },
                kind: "changed".into(),
                before: Some(compact_val(left)),
                after: Some(compact_val(right)),
            });
        }
    }
}

fn diff_csv_tables(
    left: &[Vec<String>],
    right: &[Vec<String>],
    out: &mut Vec<StructuredDiffItem>,
    cap: usize,
) {
    let max_rows = left.len().max(right.len());
    for i in 0..max_rows {
        if out.len() >= cap {
            break;
        }
        match (left.get(i), right.get(i)) {
            (Some(l), Some(r)) if l != r => out.push(StructuredDiffItem {
                path: format!("Row {}", i + 1),
                kind: "changed".into(),
                before: Some(l.join(", ")),
                after: Some(r.join(", ")),
            }),
            (Some(l), None) => out.push(StructuredDiffItem {
                path: format!("Row {}", i + 1),
                kind: "removed".into(),
                before: Some(l.join(", ")),
                after: None,
            }),
            (None, Some(r)) => out.push(StructuredDiffItem {
                path: format!("Row {}", i + 1),
                kind: "added".into(),
                before: None,
                after: Some(r.join(", ")),
            }),
            _ => {}
        }
    }
}

fn compact_val(v: &Value) -> String {
    let s = match v {
        Value::String(s) => format!("\"{s}\""),
        other => other.to_string(),
    };
    if s.len() > 240 {
        format!("{}…", &s[..240])
    } else {
        s
    }
}
