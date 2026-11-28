use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::error::{KernelError, KernelResult};
use crate::events::{EventBus, KernelEvent};
use crate::module::manifest::{
    LoadedModule, ModuleCategory, ModuleManifest, ModuleScope, ModuleSource, OfficialCatalogEntry,
};
use crate::platform;
use crate::storage::Storage;

const EXTRA_DIRS_SETTING_KEY: &str = "extra_module_dirs";
const DISABLED_MODULES_KEY: &str = "disabled_modules";
const DELETED_BUILTIN_MODULES_KEY: &str = "deleted_builtin_modules";
const PROJECT_MODULE_OVERRIDES_KEY: &str = "project_module_overrides";

const MATCH_IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".venv",
    "venv",
    "__pycache__",
    ".idea",
    ".vscode",
    ".DS_Store",
];

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectModuleOverride {
    #[serde(default)]
    enabled: Vec<String>,
    #[serde(default)]
    disabled: Vec<String>,
}

pub struct ModuleRegistry {
    builtin_dir: PathBuf,
    user_dir: PathBuf,
    storage: Arc<Storage>,
    events: EventBus,
    modules: RwLock<Vec<LoadedModule>>,
    builtin_catalog: RwLock<Vec<ModuleManifest>>,
}

impl ModuleRegistry {
    pub fn new(
        builtin_dir: PathBuf,
        user_dir: PathBuf,
        storage: Arc<Storage>,
        events: EventBus,
    ) -> KernelResult<Self> {
        let _ = fs::create_dir_all(&user_dir);
        let registry = Self {
            builtin_dir,
            user_dir,
            storage,
            events,
            modules: RwLock::new(Vec::new()),
            builtin_catalog: RwLock::new(Vec::new()),
        };
        registry.reload()?;
        Ok(registry)
    }

    pub fn user_modules_dir(&self) -> &Path {
        &self.user_dir
    }

    pub fn reload(&self) -> KernelResult<Vec<LoadedModule>> {
        let disabled: HashSet<String> = self
            .read_string_list(DISABLED_MODULES_KEY)
            .into_iter()
            .collect();
        let deleted_builtins: HashSet<String> = self
            .read_string_list(DELETED_BUILTIN_MODULES_KEY)
            .into_iter()
            .collect();

        // 1. Discover full official catalog from built-in bundle
        let mut catalog: Vec<ModuleManifest> = Vec::new();
        let mut by_id: HashMap<String, LoadedModule> = HashMap::new();

        if let Ok(entries) = fs::read_dir(&self.builtin_dir) {
            for item in entries.flatten() {
                let p = item.path();
                if p.is_dir() && p.join("module.json").is_file() {
                    if let Some(manifest) = read_manifest(&p) {
                        catalog.push(manifest.clone());
                        if !deleted_builtins.contains(&manifest.id) {
                            let is_enabled = !disabled.contains(&manifest.id);
                            let (compatible, incompatibility_reason) =
                                evaluate_os_compatibility(&manifest);
                            by_id.insert(
                                manifest.id.clone(),
                                LoadedModule {
                                    manifest,
                                    dir: p,
                                    source: ModuleSource::Builtin,
                                    enabled: is_enabled,
                                    matched: false,
                                    match_reason: None,
                                    compatible,
                                    incompatibility_reason,
                                },
                            );
                        }
                    }
                }
            }
        }
        catalog.sort_by_key(|a| a.name.to_lowercase());
        if let Ok(mut guard) = self.builtin_catalog.write() {
            *guard = catalog;
        }

        // 2. User global modules (~/.kova/modules/)
        self.scan_dir(&self.user_dir, ModuleSource::User, &disabled, &mut by_id);

        // 3. Linked local module directories
        for extra in self.extra_module_dirs() {
            if extra.join("module.json").is_file() {
                self.load_single_dir(&extra, ModuleSource::Linked, &disabled, &mut by_id);
            } else {
                self.scan_dir(&extra, ModuleSource::Linked, &disabled, &mut by_id);
            }
        }

        let mut list: Vec<LoadedModule> = by_id.into_values().collect();
        list.sort_by(|a, b| {
            let a_builtin = a.source == ModuleSource::Builtin;
            let b_builtin = b.source == ModuleSource::Builtin;
            b_builtin
                .cmp(&a_builtin)
                .then_with(|| a.manifest.name.to_lowercase().cmp(&b.manifest.name.to_lowercase()))
        });

        let count = list.len();
        if let Ok(mut guard) = self.modules.write() {
            *guard = list.clone();
        }
        self.events.emit(KernelEvent::ModulesReloaded { count });
        Ok(list)
    }

    pub fn list_all(&self) -> Vec<LoadedModule> {
        self.modules.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn get(&self, id: &str) -> Option<LoadedModule> {
        self.modules
            .read()
            .ok()
            .and_then(|g| g.iter().find(|m| m.manifest.id == id).cloned())
    }

    pub fn list_for_project(&self, project_id: &str, project_root: &Path) -> Vec<LoadedModule> {
        let overrides = self.read_project_overrides();
        let proj_ovr = overrides.get(project_id);

        self.list_all()
            .into_iter()
            .map(|mut m| {
                if m.enabled && m.compatible && m.manifest.scope != ModuleScope::Global {
                    if let Some(ovr) = proj_ovr {
                        if ovr.disabled.iter().any(|id| id == &m.manifest.id) {
                            m.matched = false;
                            m.match_reason = Some("已在本项目停用".into());
                            return m;
                        }
                        if ovr.enabled.iter().any(|id| id == &m.manifest.id) {
                            m.matched = true;
                            m.match_reason = Some("本项目手动启用".into());
                            return m;
                        }
                    }
                    let (matched, reason) = evaluate_match(project_root, &m.manifest);
                    m.matched = matched;
                    m.match_reason = reason;
                } else {
                    m.matched = false;
                    m.match_reason = None;
                }
                m
            })
            .collect()
    }

    /// Manually enables (`Some(true)`), disables (`Some(false)`), or resets to auto-match (`None`)
    /// a module for a specific project without affecting other projects.
    pub fn set_project_module_override(
        &self,
        project_id: &str,
        module_id: &str,
        enabled: Option<bool>,
    ) -> KernelResult<()> {
        if self.get(module_id).is_none() {
            return Err(KernelError::NotFound(format!("模块不存在：{module_id}")));
        }
        let mut map = self.read_project_overrides();
        let entry = map.entry(project_id.to_string()).or_default();
        entry.enabled.retain(|id| id != module_id);
        entry.disabled.retain(|id| id != module_id);
        match enabled {
            Some(true) => entry.enabled.push(module_id.to_string()),
            Some(false) => entry.disabled.push(module_id.to_string()),
            None => {}
        }
        if entry.enabled.is_empty() && entry.disabled.is_empty() {
            map.remove(project_id);
        }
        self.storage
            .set_setting(PROJECT_MODULE_OVERRIDES_KEY, &json!(map))?;
        Ok(())
    }

    fn read_project_overrides(&self) -> HashMap<String, ProjectModuleOverride> {
        self.storage
            .get_setting(PROJECT_MODULE_OVERRIDES_KEY)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value::<HashMap<String, ProjectModuleOverride>>(v).ok())
            .unwrap_or_default()
    }

    /// Lists modules available in standalone Toolbox (Global) mode (`scope == Global || Both`).
    pub fn list_for_toolbox(&self) -> Vec<LoadedModule> {
        self.list_all()
            .into_iter()
            .filter(|m| matches!(m.manifest.scope, ModuleScope::Global | ModuleScope::Both))
            .map(|mut m| {
                if m.enabled && m.compatible {
                    m.matched = true;
                    m.match_reason = Some("独立工具箱可用".into());
                } else {
                    m.matched = false;
                    m.match_reason = None;
                }
                m
            })
            .collect()
    }

    pub fn set_module_enabled(&self, module_id: &str, enabled: bool) -> KernelResult<Vec<LoadedModule>> {
        if self.get(module_id).is_none() {
            return Err(KernelError::NotFound(format!("模块不存在：{module_id}")));
        }
        let mut disabled = self.read_string_list(DISABLED_MODULES_KEY);
        if enabled {
            disabled.retain(|id| id != module_id);
        } else if !disabled.iter().any(|id| id == module_id) {
            disabled.push(module_id.to_string());
        }
        self.storage
            .set_setting(DISABLED_MODULES_KEY, &json!(disabled))?;
        self.reload()
    }

    pub fn delete_module(&self, module_id: &str) -> KernelResult<Vec<LoadedModule>> {
        let Some(target) = self.get(module_id) else {
            return Err(KernelError::NotFound(format!("模块不存在：{module_id}")));
        };

        match target.source {
            ModuleSource::Builtin => {
                let mut deleted = self.read_string_list(DELETED_BUILTIN_MODULES_KEY);
                if !deleted.iter().any(|id| id == module_id) {
                    deleted.push(module_id.to_string());
                }
                self.storage
                    .set_setting(DELETED_BUILTIN_MODULES_KEY, &json!(deleted))?;
            }
            ModuleSource::User => {
                platform::move_to_trash(&target.dir)?;
            }
            ModuleSource::Linked => {
                let dir_str = target.dir.to_string_lossy().into_owned();
                let mut dirs = self.read_string_list(EXTRA_DIRS_SETTING_KEY);
                let prev_len = dirs.len();
                dirs.retain(|d| d != &dir_str);
                if dirs.len() == prev_len {
                    platform::move_to_trash(&target.dir)?;
                } else {
                    self.storage
                        .set_setting(EXTRA_DIRS_SETTING_KEY, &json!(dirs))?;
                }
            }
        }

        let mut disabled = self.read_string_list(DISABLED_MODULES_KEY);
        disabled.retain(|id| id != module_id);
        self.storage
            .set_setting(DISABLED_MODULES_KEY, &json!(disabled))?;

        self.reload()
    }

    pub fn list_official_catalog(&self) -> Vec<OfficialCatalogEntry> {
        let loaded = self.list_all();
        let catalog = self
            .builtin_catalog
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();

        let mut entries: Vec<OfficialCatalogEntry> = catalog
            .into_iter()
            .map(|m| {
                let existing = loaded.iter().find(|lm| lm.manifest.id == m.id);
                let (compatible, _) = evaluate_os_compatibility(&m);
                OfficialCatalogEntry {
                    download_url: Some(format!(
                        "https://github.com/kova-workbench/modules/releases/latest/download/{}.tar.gz",
                        m.id
                    )),
                    id: m.id,
                    name: m.name,
                    version: m.version,
                    description: m.description,
                    icon: m.icon,
                    scope: m.scope,
                    category: m.category,
                    os: m.os,
                    compatible,
                    coming_soon: false,
                    installed: existing.is_some(),
                    enabled: existing.map(|e| e.enabled).unwrap_or(false),
                }
            })
            .collect();

        // Hardware module stays in the official store as "Coming Soon" (no download yet)
        if !entries.iter().any(|e| e.id == "kova-hw-tools") {
            entries.push(OfficialCatalogEntry {
                id: "kova-hw-tools".into(),
                name: "硬件开发与嵌入式工具链".into(),
                version: "开发中".into(),
                description: "嵌入式固件编译、原生串口监视与波形、独占烧录租约与硬件工程计算器（正在开发中，暂未开放下载）".into(),
                icon: "cpu".into(),
                scope: ModuleScope::Both,
                category: ModuleCategory::Hardware,
                os: Vec::new(),
                compatible: true,
                coming_soon: true,
                installed: false,
                enabled: false,
                download_url: None,
            });
        }

        entries
    }

    pub fn install_official_module(&self, module_id: &str) -> KernelResult<Vec<LoadedModule>> {
        if module_id == "kova-hw-tools" {
            return Err(KernelError::InvalidInput(
                "「硬件开发与嵌入式工具链」正在开发中，暂未开放下载".into(),
            ));
        }

        let exists_in_catalog = self
            .builtin_catalog
            .read()
            .map(|g| g.iter().any(|m| m.id == module_id))
            .unwrap_or(false);
        if !exists_in_catalog {
            return Err(KernelError::NotFound(format!(
                "未找到官方模块：{module_id}"
            )));
        }

        let mut deleted = self.read_string_list(DELETED_BUILTIN_MODULES_KEY);
        deleted.retain(|id| id != module_id);
        self.storage
            .set_setting(DELETED_BUILTIN_MODULES_KEY, &json!(deleted))?;

        let mut disabled = self.read_string_list(DISABLED_MODULES_KEY);
        disabled.retain(|id| id != module_id);
        self.storage
            .set_setting(DISABLED_MODULES_KEY, &json!(disabled))?;

        self.reload()
    }

    pub fn extra_module_dirs(&self) -> Vec<PathBuf> {
        self.read_string_list(EXTRA_DIRS_SETTING_KEY)
            .into_iter()
            .map(PathBuf::from)
            .collect()
    }

    pub fn add_module_dir(&self, dir_path: &str) -> KernelResult<Vec<LoadedModule>> {
        let p = PathBuf::from(dir_path.trim());
        if !p.is_dir() {
            return Err(KernelError::NotFound(format!(
                "模块目录不存在：{}",
                p.display()
            )));
        }
        let canonical = fs::canonicalize(&p)?;
        let canonical_str = canonical.to_string_lossy().into_owned();

        let mut dirs = self.read_string_list(EXTRA_DIRS_SETTING_KEY);
        if !dirs.iter().any(|d| d == &canonical_str) {
            dirs.push(canonical_str);
            self.storage
                .set_setting(EXTRA_DIRS_SETTING_KEY, &json!(dirs))?;
        }
        self.reload()
    }

    pub fn remove_module_dir(&self, dir_path: &str) -> KernelResult<Vec<LoadedModule>> {
        let mut dirs = self.read_string_list(EXTRA_DIRS_SETTING_KEY);
        dirs.retain(|d| d != dir_path);
        self.storage
            .set_setting(EXTRA_DIRS_SETTING_KEY, &json!(dirs))?;
        self.reload()
    }

    pub fn create_sample_module(&self) -> KernelResult<PathBuf> {
        let dir = self.user_dir.join("quick-tools");
        fs::create_dir_all(&dir)?;

        let manifest = serde_json::json!({
            "id": "user.quick-tools",
            "name": "快捷工具箱",
            "version": "1.0.0",
            "description": "常用项目统计与快捷命令执行",
            "icon": "wrench",
            "ui": "declarative",
            "author": "You",
            "scope": "both",
            "category": "utility",
            "match": {
                "alwaysShow": true,
                "allowManualEnable": true
            },
            "entry": "index.js",
            "actions": [
                {
                    "id": "project-stats",
                    "label": "统计项目文件与体积",
                    "description": "快速统计当前项目的目录占用与文件数",
                    "group": "常用检查",
                    "kind": "script",
                    "handler": "projectStats"
                },
                {
                    "id": "search-text",
                    "label": "搜索项目内容",
                    "description": "按关键字快速检索当前项目文本文件",
                    "group": "常用检查",
                    "kind": "exec",
                    "command": "grep",
                    "args": ["-rnI", "--exclude-dir=.git", "--exclude-dir=node_modules", "--exclude-dir=target", "{{input.keyword}}", "."],
                    "cwd": "{{project.root}}",
                    "inputs": [
                        {
                            "name": "keyword",
                            "label": "关键字",
                            "type": "text",
                            "required": true,
                            "placeholder": "输入要搜索的文本..."
                        }
                    ]
                }
            ]
        });

        fs::write(
            dir.join("module.json"),
            serde_json::to_string_pretty(&manifest).unwrap() + "\n",
        )?;

        let script = r#"exports.actions = {
  projectStats() {
    const du = kova.exec("du", ["-sh", "."], { title: "统计目录体积" });
    const entries = kova.fs.listDir(".", false);
    const dirs = entries.filter((e) => e.isDir).length;
    const files = entries.length - dirs;
    return {
      ok: du.ok,
      summary: `顶层 ${dirs} 个目录、${files} 个文件 · 总体积 ${du.stdout.trim().split(/\s+/)[0] || "-"}`,
      stdout: du.stdout,
      stderr: du.stderr,
    };
  },
};
"#;
        fs::write(dir.join("index.js"), script)?;
        let _ = self.reload();
        Ok(dir)
    }

    fn read_string_list(&self, key: &str) -> Vec<String> {
        self.storage
            .get_setting(key)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
            .unwrap_or_default()
    }

    fn scan_dir(
        &self,
        parent: &Path,
        source: ModuleSource,
        disabled: &HashSet<String>,
        out: &mut HashMap<String, LoadedModule>,
    ) {
        let Ok(entries) = fs::read_dir(parent) else {
            return;
        };
        for item in entries.flatten() {
            let p = item.path();
            if p.is_dir() && p.join("module.json").is_file() {
                self.load_single_dir(&p, source, disabled, out);
            }
        }
    }

    fn load_single_dir(
        &self,
        dir: &Path,
        source: ModuleSource,
        disabled: &HashSet<String>,
        out: &mut HashMap<String, LoadedModule>,
    ) {
        let Some(manifest) = read_manifest(dir) else {
            return;
        };
        let is_enabled = !disabled.contains(&manifest.id);
        let (compatible, incompatibility_reason) = evaluate_os_compatibility(&manifest);
        out.insert(
            manifest.id.clone(),
            LoadedModule {
                manifest,
                dir: dir.to_path_buf(),
                source,
                enabled: is_enabled,
                matched: false,
                match_reason: None,
                compatible,
                incompatibility_reason,
            },
        );
    }
}

fn read_manifest(dir: &Path) -> Option<ModuleManifest> {
    let raw = fs::read_to_string(dir.join("module.json")).ok()?;
    let manifest = serde_json::from_str::<ModuleManifest>(&raw).ok()?;
    if manifest.id.trim().is_empty() {
        return None;
    }
    Some(manifest)
}

pub fn evaluate_os_compatibility(manifest: &ModuleManifest) -> (bool, Option<String>) {
    if manifest.os.is_empty() {
        return (true, None);
    }
    let cur = platform::current_os();
    if manifest.os.iter().any(|o| o.eq_ignore_ascii_case(cur)) {
        (true, None)
    } else {
        (
            false,
            Some(format!(
                "当前系统 ({cur}) 不支持，需要: {}",
                manifest.os.join(", ")
            )),
        )
    }
}

fn evaluate_match(project_root: &Path, manifest: &ModuleManifest) -> (bool, Option<String>) {
    let rule = &manifest.match_rule;
    if rule.always_show {
        return (true, Some("通用模块".into()));
    }

    if !rule.all_files.is_empty() {
        let all_ok = rule.all_files.iter().all(|f| project_root.join(f).exists());
        if !all_ok {
            return (false, None);
        }
    }

    for dir in &rule.any_dirs {
        if project_root.join(dir).exists() {
            return (true, Some(format!("检测到 {dir}/")));
        }
    }

    for file in &rule.any_files {
        if project_root.join(file).exists() {
            return (true, Some(format!("检测到 {file}")));
        }
    }

    if !rule.any_extensions.is_empty() {
        let min_count = rule.min_extension_files.unwrap_or(1).max(1);
        let ext_set: HashSet<String> = rule
            .any_extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        if let Some((count, sample_ext)) = scan_matching_extensions(project_root, &ext_set, min_count) {
            let reason = if count > 1 {
                format!("检测到 {count} 个 .{sample_ext} 等文件")
            } else {
                format!("检测到 .{sample_ext} 文件")
            };
            return (true, Some(reason));
        }
    }

    if !rule.all_files.is_empty() {
        return (true, Some(format!("匹配 {}", rule.all_files.join(", "))));
    }

    (false, None)
}

/// Scans depth 0..=2 inside `root` (skipping VCS & build caches) for files matching `exts`.
fn scan_matching_extensions(
    root: &Path,
    exts: &HashSet<String>,
    min_count: usize,
) -> Option<(usize, String)> {
    struct ExtScanState<'a> {
        exts: &'a HashSet<String>,
        min_count: usize,
        matched_count: usize,
        first_ext: Option<String>,
        visited: usize,
        max_entries: usize,
    }

    impl ExtScanState<'_> {
        fn walk(&mut self, dir: &Path, depth: usize) {
            if depth > 2 || self.visited >= self.max_entries || self.matched_count >= self.min_count
            {
                return;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for item in entries.flatten() {
                if self.visited >= self.max_entries || self.matched_count >= self.min_count {
                    break;
                }
                self.visited += 1;
                let name = item.file_name().to_string_lossy().into_owned();
                if MATCH_IGNORED_DIRS.contains(&name.as_str()) {
                    continue;
                }
                let Ok(ft) = item.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                let path = item.path();
                if ft.is_dir() {
                    if !name.starts_with('.') {
                        self.walk(&path, depth + 1);
                    }
                } else if ft.is_file() {
                    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                        let lower = ext.to_lowercase();
                        if self.exts.contains(&lower) {
                            self.matched_count += 1;
                            if self.first_ext.is_none() {
                                self.first_ext = Some(lower);
                            }
                        }
                    }
                }
            }
        }
    }

    let mut state = ExtScanState {
        exts,
        min_count,
        matched_count: 0,
        first_ext: None,
        visited: 0,
        max_entries: 1500,
    };
    state.walk(root, 0);

    if state.matched_count >= min_count {
        Some((state.matched_count, state.first_ext.unwrap_or_default()))
    } else {
        None
    }
}
