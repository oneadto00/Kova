use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModuleScope {
    #[default]
    Project,
    Global,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleCategory {
    Software,
    Hardware,
    OfficeDocs,
    DevDocs,
    #[default]
    Utility,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_icon")]
    pub icon: String,
    /// Built-in UI renderer hint: "declarative" (default) or "git" (dedicated topology UI).
    #[serde(default = "default_ui")]
    pub ui: String,
    #[serde(default)]
    pub author: Option<String>,
    /// Execution scope: "project" (default), "global" (toolbox only), or "both".
    #[serde(default)]
    pub scope: ModuleScope,
    /// Domain category: "software" | "hardware" | "office-docs" | "dev-docs" | "utility".
    #[serde(default)]
    pub category: ModuleCategory,
    /// Allowed operating systems (e.g. ["macos", "linux", "windows"]). Empty means all OSes.
    #[serde(default)]
    pub os: Vec<String>,
    #[serde(default, rename = "match")]
    pub match_rule: ModuleMatchRule,
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub actions: Vec<ModuleActionDef>,
}

fn default_icon() -> String {
    "puzzle".to_string()
}

fn default_ui() -> String {
    "declarative".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleMatchRule {
    #[serde(default)]
    pub any_files: Vec<String>,
    #[serde(default)]
    pub all_files: Vec<String>,
    #[serde(default)]
    pub any_dirs: Vec<String>,
    /// Match by file extension (lowercase without dot, e.g. ["docx", "pdf", "typ"]) scanned at depth 0..=2.
    #[serde(default)]
    pub any_extensions: Vec<String>,
    /// Optional minimum number of files matching `any_extensions` (defaults to 1).
    #[serde(default)]
    pub min_extension_files: Option<usize>,
    #[serde(default = "default_true")]
    pub allow_manual_enable: bool,
    #[serde(default)]
    pub always_show: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionKind {
    #[default]
    Exec,
    Pipeline,
    Script,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectOption {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileFilter {
    pub name: String,
    #[serde(default)]
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionInputDef {
    pub name: String,
    pub label: String,
    /// Supported types: "text" | "textarea" | "select" | "boolean" | "file" | "files" | "dir" | "dynamicSelect"
    #[serde(default = "default_input_type", rename = "type")]
    pub input_type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default_value: Option<serde_json::Value>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub options: Vec<SelectOption>,
    #[serde(default)]
    pub filters: Vec<FileFilter>,
    #[serde(default)]
    pub options_query: Option<String>,
}

fn default_input_type() -> String {
    "text".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionArtifact {
    pub path: String,
    pub label: String,
    #[serde(default = "default_artifact_kind")]
    pub kind: String,
}

fn default_artifact_kind() -> String {
    "file".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionTable {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineStepDef {
    #[serde(default)]
    pub title: Option<String>,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleActionDef {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub danger: bool,
    #[serde(default)]
    pub confirm_message: Option<String>,
    #[serde(default)]
    pub inputs: Vec<ActionInputDef>,
    #[serde(default)]
    pub kind: ActionKind,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub steps: Vec<PipelineStepDef>,
    #[serde(default)]
    pub handler: Option<String>,
    #[serde(default = "default_true")]
    pub stream: bool,
    #[serde(default = "default_true")]
    pub record_activity: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedModule {
    pub manifest: ModuleManifest,
    pub dir: PathBuf,
    pub source: ModuleSource,
    pub enabled: bool,
    pub matched: bool,
    pub match_reason: Option<String>,
    #[serde(default = "default_true")]
    pub compatible: bool,
    #[serde(default)]
    pub incompatibility_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialCatalogEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub icon: String,
    #[serde(default)]
    pub scope: ModuleScope,
    #[serde(default)]
    pub category: ModuleCategory,
    #[serde(default)]
    pub os: Vec<String>,
    #[serde(default = "default_true")]
    pub compatible: bool,
    #[serde(default)]
    pub coming_soon: bool,
    pub installed: bool,
    pub enabled: bool,
    pub download_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModuleSource {
    Builtin,
    User,
    Linked,
}
