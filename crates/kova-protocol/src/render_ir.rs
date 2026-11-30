use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dag::TestReport;
use crate::scope::ArtifactRecord;
use crate::session::DataTablePage;

/// Markdown outline entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownHeading {
    pub level: u8,
    pub title: String,
    pub anchor: String,
}

/// Chart visualization type for `RenderIr::ChartSpec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChartType {
    Line,
    Bar,
    Scatter,
    Area,
    Distribution,
}

/// Named data series inside `RenderIr::ChartSpec`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartSeries {
    pub name: String,
    pub points: Vec<(Value, f64)>,
}

/// Diff rendering style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffMode {
    Split,
    Unified,
    Structured,
}

/// Single diff hunk for text diffs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<String>,
}

/// Field-level diff entry for structured document or config diffs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredDiffEntry {
    pub path: String,
    pub change: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
}

/// Node in a lightweight directed topology graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyNode {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub status: String,
}

/// Edge in a lightweight directed topology graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyEdge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub status: String,
}

/// Universal Render IR v1: exactly 10 presentation primitives decoupling kernel/modules from desktop UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RenderIr {
    CodeText {
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "filePath")]
        file_path: Option<String>,
        #[serde(default = "default_start_line", rename = "startLine")]
        start_line: u32,
        #[serde(default, rename = "totalLines")]
        total_lines: u32,
        #[serde(default)]
        truncated: bool,
    },
    Markdown {
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default)]
        toc: Vec<MarkdownHeading>,
    },
    DataTable {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        page: DataTablePage,
        #[serde(default = "default_true")]
        sortable: bool,
        #[serde(default = "default_true")]
        filterable: bool,
    },
    ChartSpec {
        title: String,
        #[serde(rename = "chartType")]
        chart_type: ChartType,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "xLabel")]
        x_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "yLabel")]
        y_label: Option<String>,
        series: Vec<ChartSeries>,
    },
    TreeJson {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        root: Value,
    },
    DiffView {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        mode: DiffMode,
        #[serde(rename = "leftLabel")]
        left_label: String,
        #[serde(rename = "rightLabel")]
        right_label: String,
        #[serde(default)]
        hunks: Vec<DiffHunk>,
        #[serde(default, rename = "structuredChanges")]
        structured_changes: Vec<StructuredDiffEntry>,
    },
    SafeHtml {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(rename = "previewUrl")]
        preview_url: String,
        mime: String,
        #[serde(default, rename = "sandboxFlags")]
        sandbox_flags: Vec<String>,
    },
    TestReport {
        report: TestReport,
    },
    TopologyGraph {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        nodes: Vec<TopologyNode>,
        edges: Vec<TopologyEdge>,
    },
    ArtifactList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        artifacts: Vec<ArtifactRecord>,
    },
}

fn default_start_line() -> u32 {
    1
}

fn default_true() -> bool {
    true
}
