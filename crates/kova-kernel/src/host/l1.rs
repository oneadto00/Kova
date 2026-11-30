use std::collections::BTreeMap;
use std::path::Path;

use kova_protocol::manifest::{CommandTemplate, DetectionMatch, TaskContribution};
use kova_protocol::rpc::RpcError;
use kova_protocol::scope::ExecutionScope;
use kova_protocol::security::Capability;
use kova_protocol::telemetry::LogLevel;
use regex::Regex;
use serde_json::{json, Value};

use crate::host::registry::LoadedModule;
use crate::platform::process::spawn_managed_process;
use crate::security::SecurityEngine;
use crate::telemetry::TelemetryEngine;

/// Evaluates L1 declarative `detectors` against a workspace directory.
pub fn run_detectors(modules: &[LoadedModule], workspace_root: &Path) -> Vec<DetectionMatch> {
    let mut matches = Vec::new();

    for module in modules {
        if !module.enabled {
            continue;
        }
        for det in &module.manifest.contributions.detectors {
            let mut evidence = Vec::new();
            for pattern in &det.file_patterns {
                let matched_files = find_matching_files(workspace_root, pattern);
                for file in matched_files {
                    if let Some(ref content_pat) = det.content_regex {
                        if let Ok(re) = Regex::new(content_pat) {
                            if let Ok(text) = std::fs::read_to_string(&file) {
                                if re.is_match(&text) {
                                    evidence.push(file.to_string_lossy().into_owned());
                                }
                            }
                        }
                    } else {
                        evidence.push(file.to_string_lossy().into_owned());
                    }
                }
            }

            if !evidence.is_empty() {
                matches.push(DetectionMatch {
                    module_id: module.manifest.id.clone(),
                    detector_id: det.id.clone(),
                    confidence: det.confidence,
                    evidence,
                });
            }
        }
    }

    matches
}

/// Executes an L1 declarative task (single command or multi-step command pipeline) using strict
/// vectorized argument substitution (never invoking a shell string).
pub async fn execute_l1_task(
    module: &LoadedModule,
    task: &TaskContribution,
    scope: &ExecutionScope,
    cwd: Option<&Path>,
    input: &Value,
    security: &SecurityEngine,
    telemetry: &TelemetryEngine,
) -> Result<Value, RpcError> {
    module.require_capability(Capability::ExecRegistered)?;

    let mut steps: Vec<&CommandTemplate> = Vec::new();
    if let Some(ref cmd) = task.command {
        steps.push(cmd);
    }
    for s in &task.pipeline_steps {
        steps.push(s);
    }
    if steps.is_empty() {
        return Err(RpcError::invalid_params(format!(
            "L1 task `{}:{}` has no command or pipeline_steps",
            module.manifest.id, task.id
        )));
    }

    let mut step_outputs = Vec::new();
    let source = format!("module:{}:{}", module.manifest.id, task.id);

    for (idx, tmpl) in steps.iter().enumerate() {
        let exe = substitute_arg(&tmpl.exe, input);
        let args: Vec<String> = tmpl.args.iter().map(|a| substitute_arg(a, input)).collect();
        let step_cwd = tmpl
            .cwd
            .as_deref()
            .map(Path::new)
            .or(cwd)
            .unwrap_or(module.root_dir.as_path());

        let env = BTreeMap::new();
        let mut managed =
            spawn_managed_process(&exe, &args, Some(step_cwd), &env, false, true, true)?;

        let stdout = managed.child.stdout.take();
        let stderr = managed.child.stderr.take();

        let out_fut = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut s) = stdout {
                let _ = tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf).await;
            }
            String::from_utf8_lossy(&buf).into_owned()
        });
        let err_fut = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut s) = stderr {
                let _ = tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf).await;
            }
            String::from_utf8_lossy(&buf).into_owned()
        });

        let status = managed
            .child
            .wait()
            .await
            .map_err(|e| RpcError::internal(format!("L1 step wait failed: {e}")))?;

        let raw_out = out_fut.await.unwrap_or_default();
        let raw_err = err_fut.await.unwrap_or_default();
        let clean_out = security.redactor.redact(&raw_out);
        let clean_err = security.redactor.redact(&raw_err);

        for line in clean_out.lines() {
            telemetry
                .log_ring
                .append(scope.clone(), &source, LogLevel::Info, line);
        }
        for line in clean_err.lines() {
            telemetry
                .log_ring
                .append(scope.clone(), &source, LogLevel::Warn, line);
        }

        let combined = format!("{clean_out}\n{clean_err}");
        let diagnostics = telemetry.diagnostics.ingest_text(scope, &source, &combined);

        step_outputs.push(json!({
            "stepIndex": idx,
            "exitCode": status.code(),
            "stdout": clean_out,
            "stderr": clean_err,
            "diagnosticsMatched": diagnostics.len(),
        }));

        if !status.success() {
            return Err(RpcError::internal(format!(
                "L1 task `{}:{}` failed at step {idx} with exit code {:?}",
                module.manifest.id,
                task.id,
                status.code()
            ))
            .with_data(json!({ "steps": step_outputs })));
        }
    }

    Ok(json!({
        "moduleId": module.manifest.id,
        "taskId": task.id,
        "steps": step_outputs,
    }))
}

/// Substitutes `{{input.<key>}}` placeholders strictly within a single argument token.
fn substitute_arg(template: &str, input: &Value) -> String {
    let mut out = template.to_string();
    if let Some(obj) = input.as_object() {
        for (k, v) in obj {
            let placeholder = format!("{{{{input.{k}}}}}");
            let val_str = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            if out.contains(&placeholder) {
                out = out.replace(&placeholder, &val_str);
            }
        }
    }
    out
}

fn find_matching_files(root: &Path, pattern: &str) -> Vec<std::path::PathBuf> {
    if let Some(sub_pattern) = pattern.strip_prefix("**/") {
        let mut matches = Vec::new();
        walk_matching_files(root, sub_pattern, 0, 3, &mut matches);
        return matches;
    }

    let direct = root.join(pattern);
    if !pattern.contains('*') {
        return if direct.exists() {
            vec![direct]
        } else {
            Vec::new()
        };
    }

    let mut matches = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return matches;
    };
    let regex_str = format!("^{}$", regex::escape(pattern).replace(r"\*", ".*"));
    let Ok(re) = Regex::new(&regex_str) else {
        return matches;
    };

    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            if re.is_match(name) {
                matches.push(entry.path());
            }
        }
    }
    matches
}

fn walk_matching_files(
    dir: &Path,
    pattern: &str,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<std::path::PathBuf>,
) {
    if depth > max_depth || out.len() >= 64 {
        return;
    }
    let regex_str = format!("^{}$", regex::escape(pattern).replace(r"\*", ".*"));
    let Ok(re) = Regex::new(&regex_str) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if re.is_match(&name) {
            out.push(path.clone());
            if out.len() >= 64 {
                return;
            }
        }
        if path.is_dir()
            && !matches!(
                name.as_str(),
                ".git" | "node_modules" | "target" | ".venv" | "venv" | "dist" | "build" | ".next"
            )
        {
            walk_matching_files(&path, pattern, depth + 1, max_depth, out);
        }
    }
}
