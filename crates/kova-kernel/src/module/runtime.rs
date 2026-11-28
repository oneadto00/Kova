use rquickjs::{CatchResultExt, Context, Function, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::{KernelError, KernelResult};
use crate::exec::{ExecRequest, ExecutionEngine};
use crate::fs as kfs;
use crate::hardware::HardwareManager;
use crate::module::manifest::{
    ActionArtifact, ActionKind, ActionTable, LoadedModule, ModuleActionDef,
};
use crate::platform;
use crate::storage::{ProjectRecord, Storage};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    pub ok: bool,
    pub summary: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub data: Option<Value>,
    pub run_id: Option<String>,
    pub duration_ms: u64,
    #[serde(default)]
    pub artifacts: Vec<ActionArtifact>,
    #[serde(default)]
    pub table: Option<ActionTable>,
    #[serde(default)]
    pub preview_markdown: Option<String>,
}

pub struct ModuleRuntime {
    executor: Arc<ExecutionEngine>,
    storage: Arc<Storage>,
    hardware: Option<Arc<HardwareManager>>,
}

impl ModuleRuntime {
    pub fn new(executor: Arc<ExecutionEngine>, storage: Arc<Storage>) -> Self {
        Self {
            executor,
            storage,
            hardware: None,
        }
    }

    pub fn with_hardware(
        executor: Arc<ExecutionEngine>,
        storage: Arc<Storage>,
        hardware: Arc<HardwareManager>,
    ) -> Self {
        Self {
            executor,
            storage,
            hardware: Some(hardware),
        }
    }

    pub fn query(
        &self,
        module: &LoadedModule,
        project: &ProjectRecord,
        query_name: &str,
        params: Value,
    ) -> KernelResult<Value> {
        let entry_path = resolve_entry(module)?;
        let code = fs::read_to_string(&entry_path).map_err(|e| {
            KernelError::Module(format!("failed reading {}: {e}", entry_path.display()))
        })?;

        self.eval_js(
            module,
            project,
            None,
            &code,
            false,
            &format!(
                r#"
                if (typeof exports.query !== "function") {{
                  throw new Error("module does not export query()");
                }}
                const __res = exports.query({}, {});
                return JSON.stringify({{ ok: true, value: __res === undefined ? null : __res }});
                "#,
                serde_json::to_string(query_name).unwrap(),
                serde_json::to_string(&params).unwrap(),
            ),
        )
    }

    pub fn invoke_action(
        &self,
        module: &LoadedModule,
        project: &ProjectRecord,
        action_id: &str,
        inputs: Value,
    ) -> KernelResult<ActionResult> {
        if let Some(def) = module.manifest.actions.iter().find(|a| a.id == action_id) {
            return match def.kind {
                ActionKind::Exec => self.run_declarative_exec(module, project, def, &inputs),
                ActionKind::Pipeline => self.run_declarative_pipeline(module, project, def, &inputs),
                ActionKind::Script => {
                    let handler = def.handler.as_deref().unwrap_or(action_id);
                    self.run_script_action(module, project, action_id, handler, inputs)
                }
            };
        }

        // Allow direct script action invocation (e.g. dedicated Git UI calling exports.actions.*)
        if module.manifest.entry.is_some() {
            return self.run_script_action(module, project, action_id, action_id, inputs);
        }

        Err(KernelError::NotFound(format!(
            "module '{}' has no action '{}'",
            module.manifest.id, action_id
        )))
    }

    fn run_declarative_exec(
        &self,
        module: &LoadedModule,
        project: &ProjectRecord,
        def: &ModuleActionDef,
        inputs: &Value,
    ) -> KernelResult<ActionResult> {
        let cmd_tpl = def.command.as_deref().ok_or_else(|| {
            KernelError::Module(format!("action '{}' is missing command", def.id))
        })?;
        let command = interpolate(cmd_tpl, project, inputs);
        let args: Vec<String> = def
            .args
            .iter()
            .map(|a| interpolate(a, project, inputs))
            .collect();
        let cwd = def
            .cwd
            .as_deref()
            .map(|c| PathBuf::from(interpolate(c, project, inputs)))
            .unwrap_or_else(|| PathBuf::from(&project.root_path));
        let env: HashMap<String, String> = def
            .env
            .iter()
            .map(|(k, v)| (k.clone(), interpolate(v, project, inputs)))
            .collect();

        let out = self.executor.run(ExecRequest {
            command,
            args,
            cwd: Some(cwd),
            env,
            stdin: None,
            timeout_ms: Some(5 * 60 * 1000),
            project_id: Some(project.id.clone()),
            module_id: Some(module.manifest.id.clone()),
            action_id: Some(def.id.clone()),
            title: Some(def.label.clone()),
            stream: def.stream,
            record_activity: def.record_activity,
        })?;

        Ok(ActionResult {
            ok: out.ok,
            summary: Some(if out.ok {
                format!("{} 完成", def.label)
            } else {
                format!("{} 失败 (exit {:?})", def.label, out.exit_code)
            }),
            stdout: out.stdout,
            stderr: out.stderr,
            data: None,
            run_id: Some(out.run_id),
            duration_ms: out.duration_ms,
            artifacts: Vec::new(),
            table: None,
            preview_markdown: None,
        })
    }

    fn run_declarative_pipeline(
        &self,
        module: &LoadedModule,
        project: &ProjectRecord,
        def: &ModuleActionDef,
        inputs: &Value,
    ) -> KernelResult<ActionResult> {
        let mut reqs = Vec::with_capacity(def.steps.len());
        for (idx, step) in def.steps.iter().enumerate() {
            let command = interpolate(&step.command, project, inputs);
            let args: Vec<String> = step
                .args
                .iter()
                .map(|a| interpolate(a, project, inputs))
                .collect();
            let cwd = step
                .cwd
                .as_deref()
                .map(|c| PathBuf::from(interpolate(c, project, inputs)))
                .unwrap_or_else(|| PathBuf::from(&project.root_path));
            let env: HashMap<String, String> = step
                .env
                .iter()
                .map(|(k, v)| (k.clone(), interpolate(v, project, inputs)))
                .collect();

            reqs.push(ExecRequest {
                command,
                args,
                cwd: Some(cwd),
                env,
                stdin: None,
                timeout_ms: Some(5 * 60 * 1000),
                project_id: Some(project.id.clone()),
                module_id: Some(module.manifest.id.clone()),
                action_id: Some(def.id.clone()),
                title: Some(
                    step.title
                        .clone()
                        .unwrap_or_else(|| format!("{} [{}/{}]", def.label, idx + 1, def.steps.len())),
                ),
                stream: def.stream,
                record_activity: def.record_activity,
            });
        }

        let pipe = self.executor.run_pipeline(reqs, true)?;
        let stdout = pipe
            .steps
            .iter()
            .filter(|s| !s.stdout.is_empty())
            .map(|s| s.stdout.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let stderr = pipe
            .steps
            .iter()
            .filter(|s| !s.stderr.is_empty())
            .map(|s| s.stderr.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let last_run_id = pipe.steps.last().map(|s| s.run_id.clone());

        Ok(ActionResult {
            ok: pipe.ok,
            summary: Some(if pipe.ok {
                format!("{} 完成 ({} 步)", def.label, pipe.steps.len())
            } else {
                format!("{} 中止于第 {} 步", def.label, pipe.steps.len())
            }),
            stdout,
            stderr,
            data: Some(serde_json::to_value(&pipe.steps).unwrap_or(Value::Null)),
            run_id: last_run_id,
            duration_ms: pipe.duration_ms,
            artifacts: Vec::new(),
            table: None,
            preview_markdown: None,
        })
    }

    fn run_script_action(
        &self,
        module: &LoadedModule,
        project: &ProjectRecord,
        action_id: &str,
        handler_name: &str,
        inputs: Value,
    ) -> KernelResult<ActionResult> {
        let entry_path = resolve_entry(module)?;
        let code = fs::read_to_string(&entry_path).map_err(|e| {
            KernelError::Module(format!("failed reading {}: {e}", entry_path.display()))
        })?;

        let started = std::time::Instant::now();
        let val = self.eval_js(
            module,
            project,
            Some(action_id),
            &code,
            true,
            &format!(
                r#"
                const __fn = (exports.actions && exports.actions[{h}]) || exports[{h}];
                if (typeof __fn !== "function") {{
                  throw new Error("module action handler not found: " + {h});
                }}
                const __res = __fn({{ input: {inp}, project: kova.project, actionId: {aid} }});
                return JSON.stringify({{ ok: true, value: __res === undefined ? null : __res }});
                "#,
                h = serde_json::to_string(handler_name).unwrap(),
                inp = serde_json::to_string(&inputs).unwrap(),
                aid = serde_json::to_string(action_id).unwrap(),
            ),
        )?;

        let duration_ms = started.elapsed().as_millis() as u64;
        if let Some(obj) = val.as_object() {
            let ok = obj.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
            let summary = obj
                .get("summary")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);
            let stdout = obj
                .get("stdout")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let stderr = obj
                .get("stderr")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let run_id = obj
                .get("runId")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);
            let artifacts: Vec<ActionArtifact> = obj
                .get("artifacts")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let table: Option<ActionTable> = obj
                .get("table")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let preview_markdown = obj
                .get("previewMarkdown")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);
            let data = obj.get("data").cloned().or_else(|| Some(val.clone()));
            return Ok(ActionResult {
                ok,
                summary,
                stdout,
                stderr,
                data,
                run_id,
                duration_ms,
                artifacts,
                table,
                preview_markdown,
            });
        }

        Ok(ActionResult {
            ok: true,
            summary: None,
            stdout: String::new(),
            stderr: String::new(),
            data: Some(val),
            run_id: None,
            duration_ms,
            artifacts: Vec::new(),
            table: None,
            preview_markdown: None,
        })
    }

    fn eval_js(
        &self,
        module: &LoadedModule,
        project: &ProjectRecord,
        action_id: Option<&str>,
        module_code: &str,
        default_record_activity: bool,
        invocation_snippet: &str,
    ) -> KernelResult<Value> {
        let rt = Runtime::new().map_err(|e| KernelError::Module(format!("QuickJS init: {e}")))?;
        rt.set_memory_limit(64 * 1024 * 1024);
        rt.set_max_stack_size(2 * 1024 * 1024);

        let ctx = Context::full(&rt)
            .map_err(|e| KernelError::Module(format!("QuickJS context: {e}")))?;

        let exec_arc = Arc::clone(&self.executor);
        let storage_arc = Arc::clone(&self.storage);
        let hw_arc = self.hardware.clone();
        let project_root = PathBuf::from(&project.root_path);
        let project_id = project.id.clone();
        let module_id = module.manifest.id.clone();
        let action_id_owned = action_id.map(ToOwned::to_owned);

        ctx.with(|ctx| -> KernelResult<Value> {
            let globals = ctx.globals();

            // 1. __kova_exec(jsonReq) -> jsonResp
            {
                let exec = Arc::clone(&exec_arc);
                let root = project_root.clone();
                let pid = project_id.clone();
                let mid = module_id.clone();
                let aid = action_id_owned.clone();
                let f = Function::new(ctx.clone(), move |raw: String| -> String {
                    let parsed: Value = match serde_json::from_str(&raw) {
                        Ok(v) => v,
                        Err(e) => return json!({ "ok": false, "stderr": e.to_string(), "stdout": "" }).to_string(),
                    };
                    let command = parsed.get("command").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let args: Vec<String> = parsed
                        .get("args")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(ToOwned::to_owned)).collect())
                        .unwrap_or_default();
                    let opts = parsed.get("opts").and_then(|v| v.as_object());
                    let cwd = opts
                        .and_then(|o| o.get("cwd"))
                        .and_then(|v| v.as_str())
                        .map(|s| kfs::resolve_project_path(&root, s).unwrap_or_else(|_| root.clone()))
                        .unwrap_or_else(|| root.clone());
                    let env: HashMap<String, String> = opts
                        .and_then(|o| o.get("env"))
                        .and_then(|v| v.as_object())
                        .map(|m| {
                            m.iter()
                                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                                .collect()
                        })
                        .unwrap_or_default();
                    let stdin = opts
                        .and_then(|o| o.get("stdin"))
                        .and_then(|v| v.as_str())
                        .map(ToOwned::to_owned);
                    let timeout_ms = opts.and_then(|o| o.get("timeoutMs")).and_then(|v| v.as_u64());
                    let title = opts
                        .and_then(|o| o.get("title"))
                        .and_then(|v| v.as_str())
                        .map(ToOwned::to_owned);
                    let stream = opts
                        .and_then(|o| o.get("stream"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let record_activity = opts
                        .and_then(|o| o.get("recordActivity"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(default_record_activity);

                    match exec.run(ExecRequest {
                        command,
                        args,
                        cwd: Some(cwd),
                        env,
                        stdin,
                        timeout_ms: timeout_ms.or(Some(120_000)),
                        project_id: Some(pid.clone()),
                        module_id: Some(mid.clone()),
                        action_id: aid.clone(),
                        title,
                        stream,
                        record_activity,
                    }) {
                        Ok(out) => serde_json::to_string(&out).unwrap_or_else(|_| "{}".into()),
                        Err(e) => json!({
                            "ok": false,
                            "exitCode": null,
                            "stdout": "",
                            "stderr": e.to_string(),
                            "durationMs": 0,
                            "commandDisplay": "",
                            "cancelled": false
                        })
                        .to_string(),
                    }
                })
                .map_err(|e| KernelError::Module(e.to_string()))?;
                globals
                    .set("__kova_exec", f)
                    .map_err(|e| KernelError::Module(e.to_string()))?;
            }

            // 2. __kova_fs(jsonReq) -> jsonResp
            {
                let root = project_root.clone();
                let f = Function::new(ctx.clone(), move |raw: String| -> String {
                    let parsed: Value = match serde_json::from_str(&raw) {
                        Ok(v) => v,
                        Err(e) => return json!({ "ok": false, "error": e.to_string() }).to_string(),
                    };
                    let op = parsed.get("op").and_then(|v| v.as_str()).unwrap_or("");
                    let path = parsed.get("path").and_then(|v| v.as_str()).unwrap_or(".");
                    match op {
                        "exists" => json!({ "ok": true, "value": kfs::exists(&root, path) }).to_string(),
                        "readText" => {
                            let max_bytes = parsed
                                .get("maxBytes")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(2 * 1024 * 1024) as usize;
                            match kfs::read_text(&root, path, max_bytes) {
                                Ok(s) => json!({ "ok": true, "value": s }).to_string(),
                                Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                            }
                        }
                        "writeText" => {
                            let content = parsed.get("content").and_then(|v| v.as_str()).unwrap_or("");
                            match kfs::write_text(&root, path, content) {
                                Ok(()) => json!({ "ok": true, "value": true }).to_string(),
                                Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                            }
                        }
                        "remove" => match kfs::remove_file(&root, path) {
                            Ok(()) => json!({ "ok": true, "value": true }).to_string(),
                            Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                        },
                        "listDir" => {
                            let hidden = parsed
                                .get("includeHidden")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            match kfs::list_dir(&root, path, hidden) {
                                Ok(entries) => json!({ "ok": true, "value": entries }).to_string(),
                                Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                            }
                        }
                        _ => json!({ "ok": false, "error": format!("unknown fs op: {op}") }).to_string(),
                    }
                })
                .map_err(|e| KernelError::Module(e.to_string()))?;
                globals
                    .set("__kova_fs", f)
                    .map_err(|e| KernelError::Module(e.to_string()))?;
            }

            // 3. __kova_state(jsonReq) -> jsonResp
            {
                let storage = Arc::clone(&storage_arc);
                let pid = project_id.clone();
                let mid = module_id.clone();
                let f = Function::new(ctx.clone(), move |raw: String| -> String {
                    let parsed: Value = match serde_json::from_str(&raw) {
                        Ok(v) => v,
                        Err(e) => return json!({ "ok": false, "error": e.to_string() }).to_string(),
                    };
                    let op = parsed.get("op").and_then(|v| v.as_str()).unwrap_or("");
                    let key = parsed.get("key").and_then(|v| v.as_str()).unwrap_or("");
                    match op {
                        "get" => match storage.get_module_state(&mid, &pid, key) {
                            Ok(val) => json!({ "ok": true, "value": val }).to_string(),
                            Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                        },
                        "set" => {
                            let val = parsed.get("value").cloned().unwrap_or(Value::Null);
                            match storage.set_module_state(&mid, &pid, key, &val) {
                                Ok(()) => json!({ "ok": true, "value": true }).to_string(),
                                Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                            }
                        }
                        _ => json!({ "ok": false, "error": "unknown state op" }).to_string(),
                    }
                })
                .map_err(|e| KernelError::Module(e.to_string()))?;
                globals
                    .set("__kova_state", f)
                    .map_err(|e| KernelError::Module(e.to_string()))?;
            }

            // 4. __kova_convert(jsonReq) -> jsonResp (M2: pure-Rust transpile + OS toolchain convert)
            {
                let f = Function::new(ctx.clone(), move |raw: String| -> String {
                    let parsed: Value = match serde_json::from_str(&raw) {
                        Ok(v) => v,
                        Err(e) => return json!({ "ok": false, "error": e.to_string() }).to_string(),
                    };
                    let op = parsed.get("op").and_then(|v| v.as_str()).unwrap_or("");
                    match op {
                        "detectToolchains" => {
                            let list = crate::convert::detect_convert_toolchains();
                            json!({ "ok": true, "value": list }).to_string()
                        }
                        "transpile" => {
                            let req_val = parsed.get("req").cloned().unwrap_or(Value::Null);
                            match serde_json::from_value::<crate::convert::TranspileRequest>(req_val)
                            {
                                Ok(req) => match crate::convert::transpile_structured(&req) {
                                    Ok(res) => json!({ "ok": true, "value": res }).to_string(),
                                    Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                                },
                                Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                            }
                        }
                        "document" => {
                            let req_val = parsed.get("req").cloned().unwrap_or(Value::Null);
                            match serde_json::from_value::<crate::convert::ConvertRequest>(req_val) {
                                Ok(req) => match crate::convert::convert_document(&req) {
                                    Ok(res) => json!({ "ok": true, "value": res }).to_string(),
                                    Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                                },
                                Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                            }
                        }
                        "extractText" => {
                            let path_str = parsed
                                .get("path")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let p = Path::new(path_str);
                            let name = p
                                .file_name()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            match crate::preview::extract_canonical_for_diff(p, &name) {
                                Ok(doc) => json!({
                                    "ok": true,
                                    "value": {
                                        "mode": doc.mode,
                                        "fileType": doc.file_type,
                                        "text": doc.text,
                                        "warnings": doc.warnings
                                    }
                                })
                                .to_string(),
                                Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                            }
                        }
                        _ => json!({ "ok": false, "error": format!("unknown convert op: {op}") })
                            .to_string(),
                    }
                })
                .map_err(|e| KernelError::Module(e.to_string()))?;
                globals
                    .set("__kova_convert", f)
                    .map_err(|e| KernelError::Module(e.to_string()))?;
            }

            // 5. __kova_hw(jsonReq) -> jsonResp (M3: OS-aware hardware / serial / flash lease / ELF analysis)
            {
                let hw = hw_arc.clone();
                let root = project_root.clone();
                let pid = project_id.clone();
                let f = Function::new(ctx.clone(), move |raw: String| -> String {
                    let parsed: Value = match serde_json::from_str(&raw) {
                        Ok(v) => v,
                        Err(e) => return json!({ "ok": false, "error": e.to_string() }).to_string(),
                    };
                    let op = parsed.get("op").and_then(|v| v.as_str()).unwrap_or("");
                    match op {
                        "listPorts" => {
                            let ports = hw
                                .as_ref()
                                .map(|h| h.list_serial_ports())
                                .unwrap_or_default();
                            json!({ "ok": true, "value": ports }).to_string()
                        }
                        "detectToolchains" => {
                            let list = crate::hardware::detect_hardware_toolchains();
                            json!({ "ok": true, "value": list }).to_string()
                        }
                        "flashWithLease" => {
                            let Some(ref h) = hw else {
                                return json!({ "ok": false, "error": "硬件引擎未初始化" }).to_string();
                            };
                            let req_val = parsed.get("req").cloned().unwrap_or(Value::Null);
                            match serde_json::from_value::<crate::hardware::FlashLeaseRequest>(req_val) {
                                Ok(mut req) => {
                                    if req.cwd.is_none() {
                                        req.cwd = Some(root.to_string_lossy().into_owned());
                                    }
                                    if req.project_id.is_none() {
                                        req.project_id = Some(pid.clone());
                                    }
                                    match h.flash_with_lease(req) {
                                        Ok(res) => json!({ "ok": true, "value": res }).to_string(),
                                        Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                                    }
                                }
                                Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                            }
                        }
                        "analyzeElf" => {
                            let path_str = parsed.get("path").and_then(|v| v.as_str()).unwrap_or("");
                            let p = Path::new(path_str);
                            let full = if p.is_absolute() {
                                p.to_path_buf()
                            } else {
                                root.join(p)
                            };
                            match crate::preview::extract::extract_elf(&full) {
                                Ok(payload) => json!({ "ok": true, "value": payload }).to_string(),
                                Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
                            }
                        }
                        _ => json!({ "ok": false, "error": format!("unknown hw op: {op}") }).to_string(),
                    }
                })
                .map_err(|e| KernelError::Module(e.to_string()))?;
                globals
                    .set("__kova_hw", f)
                    .map_err(|e| KernelError::Module(e.to_string()))?;
            }

            let project_json = serde_json::to_string(&json!({
                "id": project.id,
                "name": project.name,
                "root": project.root_path,
            }))
            .unwrap();
            let os_json = serde_json::to_string(platform::current_os()).unwrap();
            let arch_json = serde_json::to_string(platform::current_arch()).unwrap();

            let prelude = format!(
                r#"
                var module = {{ exports: {{}} }};
                var exports = module.exports;
                var kova = {{
                  os: {os_json},
                  arch: {arch_json},
                  project: {project_json},
                  exec(command, args = [], opts = {{}}) {{
                    return JSON.parse(__kova_exec(JSON.stringify({{ command, args, opts }})));
                  }},
                  execStream(command, args = [], opts = {{}}) {{
                    return JSON.parse(__kova_exec(JSON.stringify({{
                      command,
                      args,
                      opts: Object.assign({{ stream: true, recordActivity: true }}, opts)
                    }})));
                  }},
                  fs: {{
                    exists(path) {{
                      const r = JSON.parse(__kova_fs(JSON.stringify({{ op: "exists", path }})));
                      return Boolean(r.value);
                    }},
                    readText(path, maxBytes) {{
                      const r = JSON.parse(__kova_fs(JSON.stringify({{ op: "readText", path, maxBytes }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                    writeText(path, content) {{
                      const r = JSON.parse(__kova_fs(JSON.stringify({{ op: "writeText", path, content }})));
                      if (!r.ok) throw new Error(r.error);
                      return true;
                    }},
                    remove(path) {{
                      const r = JSON.parse(__kova_fs(JSON.stringify({{ op: "remove", path }})));
                      if (!r.ok) throw new Error(r.error);
                      return true;
                    }},
                    listDir(path = ".", includeHidden = false) {{
                      const r = JSON.parse(__kova_fs(JSON.stringify({{ op: "listDir", path, includeHidden }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                  }},
                  state: {{
                    get(key) {{
                      const r = JSON.parse(__kova_state(JSON.stringify({{ op: "get", key }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                    set(key, value) {{
                      const r = JSON.parse(__kova_state(JSON.stringify({{ op: "set", key, value }})));
                      if (!r.ok) throw new Error(r.error);
                      return true;
                    }},
                  }},
                  convert: {{
                    detectToolchains() {{
                      const r = JSON.parse(__kova_convert(JSON.stringify({{ op: "detectToolchains" }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                    transpile(req) {{
                      const r = JSON.parse(__kova_convert(JSON.stringify({{ op: "transpile", req }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                    document(req) {{
                      const r = JSON.parse(__kova_convert(JSON.stringify({{ op: "document", req }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                    extractText(path) {{
                      const r = JSON.parse(__kova_convert(JSON.stringify({{ op: "extractText", path }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                  }},
                  transpile(req) {{
                    const r = JSON.parse(__kova_convert(JSON.stringify({{ op: "transpile", req }})));
                    if (!r.ok) throw new Error(r.error);
                    return r.value;
                  }},
                  hardware: {{
                    listPorts() {{
                      const r = JSON.parse(__kova_hw(JSON.stringify({{ op: "listPorts" }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                    detectToolchains() {{
                      const r = JSON.parse(__kova_hw(JSON.stringify({{ op: "detectToolchains" }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                    flashWithLease(req) {{
                      const r = JSON.parse(__kova_hw(JSON.stringify({{ op: "flashWithLease", req }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                    analyzeElf(path) {{
                      const r = JSON.parse(__kova_hw(JSON.stringify({{ op: "analyzeElf", path }})));
                      if (!r.ok) throw new Error(r.error);
                      return r.value;
                    }},
                  }},
                }};
                "#
            );

            let combined = format!(
                "{prelude}\n{module_code}\n;(function(){{\n{invocation_snippet}\n}})();"
            );

            let eval_result: String = ctx
                .eval(combined)
                .catch(&ctx)
                .map_err(|e| KernelError::Module(format!("JS error in '{}': {e}", module.manifest.id)))?;

            let envelope: Value = serde_json::from_str(&eval_result)
                .map_err(|e| KernelError::Module(format!("invalid module JSON result: {e}")))?;

            Ok(envelope.get("value").cloned().unwrap_or(Value::Null))
        })
    }
}

fn resolve_entry(module: &LoadedModule) -> KernelResult<PathBuf> {
    let entry = module.manifest.entry.as_deref().ok_or_else(|| {
        KernelError::Module(format!("module '{}' has no entry script", module.manifest.id))
    })?;
    let path = module.dir.join(entry);
    if !path.is_file() {
        return Err(KernelError::NotFound(format!(
            "module entry not found: {}",
            path.display()
        )));
    }
    Ok(path)
}

pub fn interpolate(template: &str, project: &ProjectRecord, inputs: &Value) -> String {
    let mut out = template
        .replace("{{project.root}}", &project.root_path)
        .replace("{{project.name}}", &project.name)
        .replace("{{project.id}}", &project.id);

    if let Some(map) = inputs.as_object() {
        for (k, v) in map {
            let token = format!("{{{{input.{k}}}}}");
            let replacement = match v {
                Value::String(s) => s.clone(),
                Value::Bool(b) => b.to_string(),
                Value::Number(n) => n.to_string(),
                Value::Null => String::new(),
                Value::Array(arr) => arr
                    .iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
                other => other.to_string(),
            };
            out = out.replace(&token, &replacement);
        }
    }

    // Also allow {{env.VAR}} expansion
    let mut cursor = 0;
    while let Some(rel_start) = out[cursor..].find("{{env.") {
        let start = cursor + rel_start;
        if let Some(rel_end) = out[start..].find("}}") {
            let end = start + rel_end;
            let var_name = &out[start + 6..end];
            let val = std::env::var(var_name).unwrap_or_default();
            out.replace_range(start..end + 2, &val);
            cursor = start + val.len();
        } else {
            break;
        }
    }

    let _ = Path::new(&out);
    out
}
