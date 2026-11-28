import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Code2,
  Columns2,
  Copy,
  Cpu,
  Database,
  ExternalLink,
  Eye,
  FileCode,
  FileSpreadsheet,
  FileText,
  FolderOpen,
  GitCompare,
  Globe,
  Image as ImageIcon,
  Layers,
  Loader2,
  Monitor,
  Presentation,
  RefreshCw,
  Search,
  ShieldAlert,
  ShieldCheck,
  Smartphone,
  Sparkles,
  Tablet,
  X,
} from "lucide-react";
import * as api from "../api/kova";
import type {
  ExecutionScope,
  HeadingItem,
  PreviewOptions,
  PreviewPayload,
  PreviewResponse,
  SpreadsheetSheet,
} from "../types/kova";

export interface PreviewMetaSummary {
  fileName: string;
  fullPath: string;
  byteSize: number;
  mime: string;
  kind: PreviewPayload["kind"];
  formatLabel: string;
}

export interface UniversalPreviewViewProps {
  scope: ExecutionScope;
  filePath: string;
  projectRoot?: string | null;
  fsTick: number;
  /** M3 handoff: jump & highlight a 1-based line number in code/markdown preview */
  highlightLine?: number | null;
  onHeadingsChange?: (headings: HeadingItem[]) => void;
  onMetaChange?: (meta: PreviewMetaSummary | null) => void;
  onOpenDiffWithHead?: (filePath: string) => void;
  onOpenInSplit?: (filePath: string) => void;
  onPreviewFile?: (filePath: string, title?: string) => void;
  onNotify: (kind: "ok" | "error", text: string) => void;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function appendCacheBust(url: string, bust: number): string {
  const sep = url.includes("?") ? "&" : "?";
  return `${url}${sep}v=${bust}`;
}

function defaultExportSibling(fullPath: string, ext: string): string {
  const slashIdx = Math.max(fullPath.lastIndexOf("/"), fullPath.lastIndexOf("\\"));
  const dir = slashIdx >= 0 ? fullPath.slice(0, slashIdx + 1) : "";
  const file = slashIdx >= 0 ? fullPath.slice(slashIdx + 1) : fullPath;
  const dotIdx = file.lastIndexOf(".");
  const stem = dotIdx > 0 ? file.slice(0, dotIdx) : file;
  return `${dir}${stem}.kova-export.${ext}`;
}

function kindLabel(payload: PreviewPayload): string {
  switch (payload.kind) {
    case "code":
      return payload.language.toUpperCase();
    case "structuredData":
      return payload.format.toUpperCase();
    case "htmlSandbox":
      return "HTML 沙盒";
    case "markdown":
      return payload.format.toUpperCase();
    case "pdf":
      return "PDF";
    case "officeDocument":
      return payload.format.toUpperCase();
    case "spreadsheet":
      return payload.format.toUpperCase();
    case "presentation":
      return payload.format.toUpperCase();
    case "image":
      return payload.rawSvg ? "SVG" : "IMAGE";
    case "hexDump":
      return payload.format.toUpperCase();
    case "elfSummary":
      return `ELF ${payload.bits}-bit`;
    case "stm32Ioc":
      return "STM32 .ioc";
    case "hardwareCad":
      return payload.format.toUpperCase();
    case "sqliteSummary":
      return "SQLite (只读)";
    case "archiveTree":
      return payload.format.toUpperCase();
    case "unsupportedSpecial":
      return "专有/受限文件";
  }
}

// ============================================================================
// Lightweight Safe Syntax Highlighter (Zero dangerouslySetInnerHTML)
// ============================================================================

const CODE_KEYWORDS = new Set([
  "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "for", "while", "loop",
  "if", "else", "match", "return", "use", "mod", "crate", "super", "self", "Self", "const",
  "static", "type", "where", "async", "await", "move", "ref", "true", "false", "as", "in",
  "function", "var", "class", "extends", "import", "export", "default", "from", "interface",
  "new", "try", "catch", "finally", "throw", "switch", "case", "break", "continue", "null",
  "undefined", "void", "typeof", "keyof", "readonly", "def", "lambda", "with", "yield",
  "elif", "pass", "None", "True", "False", "package", "func", "go", "defer", "chan", "select",
  "int", "char", "float", "double", "long", "short", "unsigned", "signed", "sizeof", "typedef",
  "SELECT", "FROM", "WHERE", "CREATE", "TABLE", "INSERT", "UPDATE", "DELETE", "JOIN", "PRIMARY", "KEY",
]);

function highlightCodeLine(line: string, language: string): React.ReactNode {
  if (!line) return " ";
  const trimmed = line.trimStart();
  if (
    trimmed.startsWith("//") ||
    trimmed.startsWith("--") ||
    (trimmed.startsWith("#") &&
      ["python", "bash", "yaml", "toml", "ini", "makefile", "dockerfile", "cmake", "ruby", "r"].includes(language))
  ) {
    return <span className="tok-comment">{line}</span>;
  }

  const parts: React.ReactNode[] = [];
  const regex = /("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`|\/\/.*$|#[^"'\n]*$|\b0x[0-9a-fA-F]+\b|\b\d+(?:\.\d+)?\b|\b[A-Za-z_][A-Za-z0-9_]*\b)/g;
  let last = 0;
  let match: RegExpExecArray | null;
  let key = 0;

  while ((match = regex.exec(line)) !== null) {
    if (match.index > last) {
      parts.push(line.slice(last, match.index));
    }
    const token = match[0];
    if (token.startsWith("//") || (token.startsWith("#") && language === "python")) {
      parts.push(<span key={key++} className="tok-comment">{token}</span>);
    } else if (token.startsWith('"') || token.startsWith("'") || token.startsWith("`")) {
      parts.push(<span key={key++} className="tok-string">{token}</span>);
    } else if (/^(?:0x[0-9a-fA-F]+|\d)/.test(token)) {
      parts.push(<span key={key++} className="tok-number">{token}</span>);
    } else if (CODE_KEYWORDS.has(token)) {
      parts.push(<span key={key++} className="tok-keyword">{token}</span>);
    } else if (/^[A-Z][A-Za-z0-9_]*$/.test(token)) {
      parts.push(<span key={key++} className="tok-type">{token}</span>);
    } else {
      parts.push(token);
    }
    last = match.index + token.length;
  }
  if (last < line.length) {
    parts.push(line.slice(last));
  }
  return parts;
}

// ============================================================================
// Safe Rich Markdown Renderer (GFM Tables, Tasks, Code, Mermaid/Math Cards)
// ============================================================================

function renderInlineMarkdown(text: string): React.ReactNode {
  const parts: React.ReactNode[] = [];
  const regex = /(`[^`]+`|\*\*[^*]+\*\*|~~[^~]+~~|\*[^*]+\*|\[([^\]]+)\]\(([^)]+)\))/g;
  let last = 0;
  let m: RegExpExecArray | null;
  let idx = 0;

  while ((m = regex.exec(text)) !== null) {
    if (m.index > last) parts.push(text.slice(last, m.index));
    const tok = m[0];
    if (tok.startsWith("`")) {
      parts.push(<code key={idx++} className="md-inline-code mono">{tok.slice(1, -1)}</code>);
    } else if (tok.startsWith("**")) {
      parts.push(<strong key={idx++}>{tok.slice(2, -2)}</strong>);
    } else if (tok.startsWith("~~")) {
      parts.push(<del key={idx++}>{tok.slice(2, -2)}</del>);
    } else if (tok.startsWith("*")) {
      parts.push(<em key={idx++}>{tok.slice(1, -1)}</em>);
    } else if (tok.startsWith("[")) {
      const label = m[2] || tok;
      const href = m[3] || "";
      parts.push(
        <span key={idx++} className="md-link-badge" title={href}>
          {label}
        </span>
      );
    }
    last = m.index + tok.length;
  }
  if (last < text.length) parts.push(text.slice(last));
  return parts;
}

const RichMarkdownBody: React.FC<{
  markdown: string;
  headings?: HeadingItem[];
}> = ({ markdown, headings = [] }) => {
  const lines = markdown.split(/\r?\n/);
  const blocks: React.ReactNode[] = [];
  let i = 0;
  let headingCounter = 0;

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!trimmed) {
      i++;
      continue;
    }

    // Fenced code / mermaid / math blocks
    if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
      const fence = trimmed.startsWith("```") ? "```" : "~~~";
      const lang = trimmed.slice(3).trim().toLowerCase();
      i++;
      const codeLines: string[] = [];
      while (i < lines.length && !lines[i].trim().startsWith(fence)) {
        codeLines.push(lines[i]);
        i++;
      }
      if (i < lines.length) i++;
      const codeStr = codeLines.join("\n");
      if (lang === "mermaid") {
        blocks.push(
          <div key={`mermaid-${i}`} className="md-special-block mermaid">
            <div className="md-special-head">
              <Sparkles size={12} className="text-accent" />
              <span>Mermaid 图表定义</span>
            </div>
            <pre className="mono">{codeStr}</pre>
          </div>
        );
      } else if (lang === "math" || lang === "latex" || lang === "tex") {
        blocks.push(
          <div key={`math-${i}`} className="md-special-block math">
            <div className="md-special-head">
              <span>数学公式 ({lang.toUpperCase()})</span>
            </div>
            <pre className="mono">{codeStr}</pre>
          </div>
        );
      } else {
        blocks.push(
          <div key={`code-${i}`} className="md-code-block">
            {lang && <div className="md-code-lang mono">{lang}</div>}
            <pre className="mono">
              {codeLines.map((cl, ci) => (
                <div key={ci}>{highlightCodeLine(cl, lang || "plaintext")}</div>
              ))}
            </pre>
          </div>
        );
      }
      continue;
    }

    // Display math $$ ... $$
    if (trimmed.startsWith("$$")) {
      const mathLines: string[] = [];
      if (trimmed.length > 4 && trimmed.endsWith("$$")) {
        mathLines.push(trimmed.slice(2, -2).trim());
        i++;
      } else {
        i++;
        while (i < lines.length && !lines[i].trim().endsWith("$$")) {
          mathLines.push(lines[i]);
          i++;
        }
        if (i < lines.length) i++;
      }
      blocks.push(
        <div key={`dmath-${i}`} className="md-special-block math">
          <div className="md-special-head"><span>LaTeX 公式块</span></div>
          <pre className="mono">{mathLines.join("\n")}</pre>
        </div>
      );
      continue;
    }

    // Horizontal rule
    if (/^(-{3,}|\*{3,}|_{3,})$/.test(trimmed)) {
      blocks.push(<hr key={`hr-${i}`} className="md-hr" />);
      i++;
      continue;
    }

    // Heading
    const hMatch = /^(#{1,6})\s+(.+)$/.exec(trimmed);
    if (hMatch) {
      const lvl = hMatch[1].length;
      const text = hMatch[2].replace(/\s+#+$/, "").trim();
      const matchedHeading = headings[headingCounter];
      const anchorId = matchedHeading?.anchor || `md-h-${headingCounter}`;
      headingCounter++;
      const Tag = `h${lvl}` as "h1" | "h2" | "h3" | "h4" | "h5" | "h6";
      blocks.push(
        <Tag key={`h-${i}`} id={anchorId} className={`md-doc-h md-doc-h${lvl}`}>
          {renderInlineMarkdown(text)}
        </Tag>
      );
      i++;
      continue;
    }

    // GFM Table
    if (
      trimmed.startsWith("|") &&
      i + 1 < lines.length &&
      lines[i + 1].trim().startsWith("|") &&
      lines[i + 1].includes("---")
    ) {
      const splitRow = (r: string) =>
        r
          .replace(/^\|/, "")
          .replace(/\|$/, "")
          .split("|")
          .map((c) => c.trim());
      const headers = splitRow(trimmed);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i].trim().startsWith("|")) {
        rows.push(splitRow(lines[i].trim()));
        i++;
      }
      blocks.push(
        <div key={`tbl-${i}`} className="md-table-scroll">
          <table className="md-table">
            <thead>
              <tr>
                {headers.map((h, hi) => (
                  <th key={hi}>{renderInlineMarkdown(h)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((r, ri) => (
                <tr key={ri}>
                  {headers.map((_, ci) => (
                    <td key={ci}>{renderInlineMarkdown(r[ci] ?? "")}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
      continue;
    }

    // Blockquote
    if (trimmed.startsWith(">")) {
      const qLines: string[] = [];
      while (i < lines.length && lines[i].trim().startsWith(">")) {
        qLines.push(lines[i].trim().replace(/^>\s?/, ""));
        i++;
      }
      blocks.push(
        <blockquote key={`bq-${i}`} className="md-blockquote">
          {qLines.map((ql, qi) => (
            <div key={qi}>{renderInlineMarkdown(ql)}</div>
          ))}
        </blockquote>
      );
      continue;
    }

    // Unordered or task list
    if (/^[-*+]\s+/.test(trimmed)) {
      const items: React.ReactNode[] = [];
      while (i < lines.length && /^[-*+]\s+/.test(lines[i].trim())) {
        const content = lines[i].trim().replace(/^[-*+]\s+/, "");
        const taskMatch = /^\[( |x|X)\]\s+(.*)$/.exec(content);
        if (taskMatch) {
          const checked = taskMatch[1].toLowerCase() === "x";
          items.push(
            <li key={i} className="md-task-li">
              <span className={`md-task-box ${checked ? "checked" : ""}`}>
                {checked ? "✓" : ""}
              </span>
              <span>{renderInlineMarkdown(taskMatch[2])}</span>
            </li>
          );
        } else {
          items.push(<li key={i}>{renderInlineMarkdown(content)}</li>);
        }
        i++;
      }
      blocks.push(<ul key={`ul-${i}`} className="md-ul">{items}</ul>);
      continue;
    }

    // Ordered list
    if (/^\d+\.\s+/.test(trimmed)) {
      const items: React.ReactNode[] = [];
      while (i < lines.length && /^\d+\.\s+/.test(lines[i].trim())) {
        const content = lines[i].trim().replace(/^\d+\.\s+/, "");
        items.push(<li key={i}>{renderInlineMarkdown(content)}</li>);
        i++;
      }
      blocks.push(<ol key={`ol-${i}`} className="md-ol">{items}</ol>);
      continue;
    }

    // Paragraph
    const pLines: string[] = [trimmed];
    i++;
    while (
      i < lines.length &&
      lines[i].trim() !== "" &&
      !lines[i].trim().startsWith("#") &&
      !lines[i].trim().startsWith("```") &&
      !lines[i].trim().startsWith(">") &&
      !/^[-*+]\s+/.test(lines[i].trim()) &&
      !/^\d+\.\s+/.test(lines[i].trim()) &&
      !lines[i].trim().startsWith("|")
    ) {
      pLines.push(lines[i].trim());
      i++;
    }
    blocks.push(
      <p key={`p-${i}`} className="md-doc-p">
        {renderInlineMarkdown(pLines.join(" "))}
      </p>
    );
  }

  return <div className="md-doc-body">{blocks}</div>;
};

// ============================================================================
// Collapsible Read-Only JSON / YAML / TOML Tree Viewer
// ============================================================================

const JsonTreeNode: React.FC<{ name?: string; value: unknown; depth?: number }> = ({
  name,
  value,
  depth = 0,
}) => {
  const [expanded, setExpanded] = useState(depth < 2);

  if (value === null || typeof value !== "object") {
    const valCls =
      value === null
        ? "jtree-null"
        : typeof value === "string"
          ? "jtree-str"
          : typeof value === "number"
            ? "jtree-num"
            : "jtree-bool";
    return (
      <div className="jtree-leaf mono" style={{ paddingLeft: depth * 14 }}>
        {name !== undefined && <span className="jtree-key">{name}: </span>}
        <span className={valCls}>
          {typeof value === "string" ? `"${value}"` : String(value)}
        </span>
      </div>
    );
  }

  const isArr = Array.isArray(value);
  const entries = isArr
    ? (value as unknown[]).map((v, idx) => [String(idx), v] as const)
    : Object.entries(value as Record<string, unknown>);

  return (
    <div className="jtree-branch mono">
      <button
        type="button"
        className="jtree-toggle"
        style={{ paddingLeft: depth * 14 }}
        onClick={() => setExpanded((v) => !v)}
      >
        {expanded ? <ChevronDown size={11} /> : <ChevronRight size={11} />}
        {name !== undefined && <span className="jtree-key">{name}: </span>}
        <span className="jtree-meta">
          {isArr ? `[${entries.length}]` : `{${entries.length}}`}
        </span>
      </button>
      {expanded && (
        <div>
          {entries.slice(0, 300).map(([k, v]) => (
            <JsonTreeNode key={k} name={k} value={v} depth={depth + 1} />
          ))}
          {entries.length > 300 && (
            <div className="jtree-meta" style={{ paddingLeft: (depth + 1) * 14 }}>
              … 省略其余 {entries.length - 300} 项
            </div>
          )}
        </div>
      )}
    </div>
  );
};

// ============================================================================
// Reusable Filterable Read-Only Spreadsheet Table
// ============================================================================

const SheetGrid: React.FC<{ sheet: SpreadsheetSheet }> = ({ sheet }) => {
  const [filter, setFilter] = useState("");
  const q = filter.trim().toLowerCase();

  const filtered = useMemo(() => {
    if (!q) return sheet.rows;
    return sheet.rows.filter((r) => r.some((c) => c.toLowerCase().includes(q)));
  }, [sheet.rows, q]);

  return (
    <div className="preview-sheet-wrap">
      <div className="preview-subbar">
        <div className="sidebar-search" style={{ maxWidth: 260 }}>
          <Search size={12} className="text-muted" />
          <input
            type="text"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder={`筛选 ${sheet.rows.length} 行...`}
          />
          {filter && (
            <button className="icon-btn xs" onClick={() => setFilter("")}>
              <X size={11} />
            </button>
          )}
        </div>
        <span className="text-muted mono" style={{ fontSize: 11.5 }}>
          显示 {filtered.length} / {sheet.totalRows} 行
          {sheet.truncated ? "（已截断前部用于快速预览）" : ""}
        </span>
      </div>
      <div className="preview-table-scroll">
        <table className="preview-data-table">
          <thead>
            <tr>
              <th className="row-idx-col">#</th>
              {sheet.columns.map((col, idx) => (
                <th key={idx}>{col || `Col ${idx + 1}`}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {filtered.map((row, rIdx) => (
              <tr key={rIdx}>
                <td className="row-idx-col mono">{rIdx + 1}</td>
                {sheet.columns.map((_, cIdx) => (
                  <td key={cIdx}>{row[cIdx] ?? ""}</td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
};

// ============================================================================
// Main UniversalPreviewView Component (Strictly Read-Only)
// ============================================================================

export const UniversalPreviewView: React.FC<UniversalPreviewViewProps> = ({
  scope,
  filePath,
  fsTick,
  highlightLine,
  onHeadingsChange,
  onMetaChange,
  onOpenDiffWithHead,
  onOpenInSplit,
  onPreviewFile,
  onNotify,
}) => {
  const [data, setData] = useState<PreviewResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [cacheBust, setCacheBust] = useState(1);

  // Per-renderer UI state (read-only view controls only)
  const [codeStartLine, setCodeStartLine] = useState(1);
  const [codeSearch, setCodeSearch] = useState("");
  const [htmlInteractive, setHtmlInteractive] = useState(false); // Default SAFE STATIC MODE!
  const [htmlViewport, setHtmlViewport] = useState<"desktop" | "tablet" | "mobile">("desktop");
  const [htmlLayout, setHtmlLayout] = useState<"preview" | "source" | "split">("preview");
  const [mdViewMode, setMdViewMode] = useState<"rendered" | "source">("rendered");
  const [structViewMode, setStructViewMode] = useState<"visual" | "source">("visual");
  const [officeViewMode, setOfficeViewMode] = useState<"rendered" | "plain">("rendered");
  const [pdfViewMode, setPdfViewMode] = useState<"viewer" | "text">("viewer");
  const [svgViewMode, setSvgViewMode] = useState<"graphic" | "source">("graphic");
  const [imgZoom, setImgZoom] = useState<string>("fit");
  const [activeSheetIdx, setActiveSheetIdx] = useState(0);
  const [hexOffset, setHexOffset] = useState(0);
  const [sqliteTable, setSqliteTable] = useState<string | undefined>(undefined);
  const [sqliteOffset, setSqliteOffset] = useState(0);
  const [iocViewMode, setIocViewMode] = useState<"pins" | "raw">("pins");
  const [iocFilter, setIocFilter] = useState("");
  const [archiveFilter, setArchiveFilter] = useState("");
  const [elfFilter, setElfFilter] = useState("");
  const [transpiling, setTranspiling] = useState(false);

  const codeScrollRef = useRef<HTMLDivElement | null>(null);
  const scopeKey = scope.kind === "project" ? `p:${scope.projectId}` : `g:${scope.cwd ?? ""}`;

  // Reset per-file controls when opening a different file
  useEffect(() => {
    setCodeStartLine(1);
    setCodeSearch("");
    setHtmlInteractive(false); // Always default back to Safe Static Mode when opening any HTML file
    setHtmlLayout("preview");
    setMdViewMode("rendered");
    setStructViewMode("visual");
    setOfficeViewMode("rendered");
    setPdfViewMode("viewer");
    setSvgViewMode("graphic");
    setActiveSheetIdx(0);
    setHexOffset(0);
    setSqliteTable(undefined);
    setSqliteOffset(0);
  }, [filePath, scopeKey]);

  // If highlightLine jumps outside current code page, reposition codeStartLine automatically
  useEffect(() => {
    if (!highlightLine || highlightLine < 1) return;
    const pageStart = Math.max(1, Math.floor((highlightLine - 1) / 1000) * 1000 + 1);
    setCodeStartLine(pageStart);
  }, [highlightLine]);

  const loadPreview = useCallback(
    async (extraOpts: PreviewOptions = {}, silent = false) => {
      if (!silent) setLoading(true);
      setError(null);
      try {
        const res = await api.previewFile(scope, filePath, {
          startLine: codeStartLine,
          lineCount: 1000,
          hexOffset,
          hexLength: 4096,
          sqliteTable,
          sqliteOffset,
          ...extraOpts,
        });
        setData(res);
        setCacheBust((b) => b + 1);

        // Emit headings & meta to WorkbenchShell Secondary Sidebar
        const headings =
          res.payload.kind === "markdown"
            ? res.payload.headings
            : res.payload.kind === "officeDocument"
              ? res.payload.headings
              : [];
        onHeadingsChange?.(headings);
        onMetaChange?.({
          fileName: res.fileName,
          fullPath: res.path,
          byteSize: res.byteSize,
          mime: res.mime,
          kind: res.payload.kind,
          formatLabel: kindLabel(res.payload),
        });
      } catch (err) {
        setError(api.parseError(err));
        onHeadingsChange?.([]);
        onMetaChange?.(null);
      } finally {
        setLoading(false);
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [scopeKey, filePath, codeStartLine, hexOffset, sqliteTable, sqliteOffset]
  );

  useEffect(() => {
    loadPreview({}, false);
  }, [loadPreview]);

  // Live auto-refresh on external file save (ProjectWatcherManager fsTick)
  useEffect(() => {
    if (fsTick > 0) {
      loadPreview({}, true);
    }
  }, [fsTick, loadPreview]);

  // Smoothly scroll highlighted line into view (M3 jump-to-line support)
  useEffect(() => {
    if (!highlightLine || !codeScrollRef.current) return;
    const target = codeScrollRef.current.querySelector(`[data-line="${highlightLine}"]`);
    if (target) {
      target.scrollIntoView({ behavior: "smooth", block: "center" });
    }
  }, [highlightLine, data]);

  const handleQuickTranspile = async (targetFormat: "markdown" | "docx" | "html") => {
    if (!data) return;
    const ext = targetFormat === "markdown" ? "md" : targetFormat;
    const outPath = defaultExportSibling(data.path, ext);
    setTranspiling(true);
    try {
      const res = await api.transpileStructured({
        inputPath: data.path,
        targetFormat,
        outputPath: outPath,
        overwrite: true,
      });
      onNotify("ok", res.summary);
      if (res.outputPath && onPreviewFile) {
        onPreviewFile(res.outputPath, res.outputPath.split(/[\\/]/).pop());
      }
    } catch (err) {
      onNotify("error", api.parseError(err));
    } finally {
      setTranspiling(false);
    }
  };

  if (loading && !data) {
    return (
      <div className="center-loading">
        <Loader2 size={18} className="spin" />
        <span>正在解析只读预览...</span>
      </div>
    );
  }

  if (error && !data) {
    return (
      <div className="page-scroll">
        <div className="alert error" style={{ marginBottom: 12 }}>
          无法加载预览：{error}
        </div>
        <div className="btn-group">
          <button className="btn-secondary btn-sm" onClick={() => loadPreview({}, false)}>
            <RefreshCw size={13} /> 重试
          </button>
        </div>
      </div>
    );
  }

  if (!data) return null;
  const p = data.payload;

  const renderBody = () => {
    // 1. CODE
    if (p.kind === "code") {
      const lines = p.text.split(/\r?\n/);
      const q = codeSearch.trim().toLowerCase();
      const matchCount = q
        ? lines.filter((l) => l.toLowerCase().includes(q)).length
        : 0;
      const pageEnd = p.startLine + Math.max(p.lineCount, 1) - 1;

      return (
        <div className="preview-pane-col">
          <div className="preview-subbar">
            <div className="btn-group">
              <div className="sidebar-search" style={{ width: 220 }}>
                <Search size={12} className="text-muted" />
                <input
                  type="text"
                  value={codeSearch}
                  onChange={(e) => setCodeSearch(e.target.value)}
                  placeholder="在当前页中搜索..."
                />
                {codeSearch && (
                  <button className="icon-btn xs" onClick={() => setCodeSearch("")}>
                    <X size={11} />
                  </button>
                )}
              </div>
              {q && <span className="pill-code mono">{matchCount} 行命中</span>}
            </div>

            <div className="btn-group">
              <span className="text-muted mono" style={{ fontSize: 11.5 }}>
                第 {p.startLine}–{pageEnd} / {p.totalLines} 行 · {p.encoding}
              </span>
              {p.totalLines > 1000 && (
                <>
                  <button
                    className="btn-secondary btn-xs"
                    disabled={codeStartLine <= 1}
                    onClick={() => setCodeStartLine((s) => Math.max(1, s - 1000))}
                  >
                    <ChevronLeft size={12} /> 上页
                  </button>
                  <button
                    className="btn-secondary btn-xs"
                    disabled={pageEnd >= p.totalLines}
                    onClick={() => setCodeStartLine((s) => s + 1000)}
                  >
                    下页 <ChevronRight size={12} />
                  </button>
                </>
              )}
              <button
                className="btn-ghost btn-xs"
                onClick={() => {
                  navigator.clipboard?.writeText(p.text);
                  onNotify("ok", "已复制当前页代码");
                }}
              >
                <Copy size={12} /> 复制
              </button>
            </div>
          </div>

          <div ref={codeScrollRef} className="preview-code-scroll mono">
            {lines.map((line, idx) => {
              const lineNum = p.startLine + idx;
              const isHighlighted = highlightLine === lineNum;
              const isSearchHit = q.length > 0 && line.toLowerCase().includes(q);
              return (
                <div
                  key={lineNum}
                  data-line={lineNum}
                  className={`preview-code-line ${isHighlighted ? "highlighted" : ""} ${isSearchHit ? "search-hit" : ""}`}
                >
                  <span className="preview-ln">{lineNum}</span>
                  <span className="preview-code-text">
                    {highlightCodeLine(line, p.language)}
                  </span>
                </div>
              );
            })}
          </div>
        </div>
      );
    }

    // 2. HTML SANDBOX
    if (p.kind === "htmlSandbox") {
      const iframeSrc = appendCacheBust(
        htmlInteractive ? p.interactiveUrl : p.previewUrl,
        cacheBust
      );
      const sandboxAttr = htmlInteractive
        ? "allow-scripts allow-same-origin allow-forms"
        : "allow-same-origin";
      const frameWidth =
        htmlViewport === "mobile" ? "390px" : htmlViewport === "tablet" ? "768px" : "100%";

      const iframePane = (
        <div className="html-sandbox-stage">
          <div className="html-sandbox-frame-wrap" style={{ width: frameWidth }}>
            <iframe
              key={`${htmlInteractive ? "int" : "stat"}-${cacheBust}`}
              title={data.fileName}
              src={iframeSrc}
              sandbox={sandboxAttr}
              referrerPolicy="no-referrer"
              className="html-sandbox-iframe"
            />
          </div>
        </div>
      );

      const sourcePane = (
        <div className="preview-code-scroll mono">
          {p.rawHtml.split(/\r?\n/).map((line, idx) => (
            <div key={idx} className="preview-code-line">
              <span className="preview-ln">{idx + 1}</span>
              <span className="preview-code-text">{highlightCodeLine(line, "html")}</span>
            </div>
          ))}
        </div>
      );

      return (
        <div className="preview-pane-col">
          <div className="preview-subbar html-bar">
            <div className="btn-group">
              <button
                className={`btn-xs ${htmlInteractive ? "btn-danger" : "btn-secondary"}`}
                onClick={() => setHtmlInteractive((v) => !v)}
                title={
                  htmlInteractive
                    ? "当前允许沙盒内本地脚本执行，点击切回安全静态模式"
                    : "当前为安全静态模式（禁用 JS），点击允许本地交互脚本"
                }
              >
                {htmlInteractive ? <ShieldAlert size={12} /> : <ShieldCheck size={12} className="text-success" />}
                {htmlInteractive ? "交互模式（已启用本地脚本）" : "安全静态模式（禁用脚本）"}
              </button>

              <div className="segmented-mini">
                <button
                  className={htmlLayout === "preview" ? "active" : ""}
                  onClick={() => setHtmlLayout("preview")}
                >
                  <Globe size={11} /> 渲染
                </button>
                <button
                  className={htmlLayout === "source" ? "active" : ""}
                  onClick={() => setHtmlLayout("source")}
                >
                  <Code2 size={11} /> 源码
                </button>
                <button
                  className={htmlLayout === "split" ? "active" : ""}
                  onClick={() => setHtmlLayout("split")}
                >
                  <Columns2 size={11} /> 双栏
                </button>
              </div>
            </div>

            <div className="btn-group">
              {htmlLayout !== "source" && (
                <div className="segmented-mini">
                  <button
                    className={htmlViewport === "desktop" ? "active" : ""}
                    onClick={() => setHtmlViewport("desktop")}
                    title="桌面视口 (100%)"
                  >
                    <Monitor size={11} />
                  </button>
                  <button
                    className={htmlViewport === "tablet" ? "active" : ""}
                    onClick={() => setHtmlViewport("tablet")}
                    title="平板视口 (768px)"
                  >
                    <Tablet size={11} />
                  </button>
                  <button
                    className={htmlViewport === "mobile" ? "active" : ""}
                    onClick={() => setHtmlViewport("mobile")}
                    title="手机视口 (390px)"
                  >
                    <Smartphone size={11} />
                  </button>
                </div>
              )}
              <button
                className="icon-btn xs"
                onClick={() => setCacheBust((b) => b + 1)}
                title="重新加载预览"
              >
                <RefreshCw size={12} />
              </button>
              <span className="pill-code mono" title="127.0.0.1 独立源沙盒，严格隔离 Tauri IPC">
                IPC 隔离沙盒
              </span>
            </div>
          </div>

          {htmlLayout === "preview" ? (
            iframePane
          ) : htmlLayout === "source" ? (
            sourcePane
          ) : (
            <div className="html-dual-split">
              <div className="html-dual-half">{sourcePane}</div>
              <div className="html-dual-half">{iframePane}</div>
            </div>
          )}
        </div>
      );
    }

    // 3. MARKDOWN & DOC MARKUP (Typst / LaTeX / RST / AsciiDoc)
    if (p.kind === "markdown") {
      return (
        <div className="preview-pane-col">
          <div className="preview-subbar">
            <div className="segmented-mini">
              <button
                className={mdViewMode === "rendered" ? "active" : ""}
                onClick={() => setMdViewMode("rendered")}
              >
                <Eye size={11} /> 渲染视图
              </button>
              <button
                className={mdViewMode === "source" ? "active" : ""}
                onClick={() => setMdViewMode("source")}
              >
                <Code2 size={11} /> 源码
              </button>
            </div>
            <div className="btn-group">
              {p.canCompile && (
                <button
                  className="btn-primary btn-xs"
                  onClick={() => loadPreview({ compileTypst: true }, false)}
                >
                  <Sparkles size={12} /> 编译 Typst PDF 预览
                </button>
              )}
              <span className="text-muted mono" style={{ fontSize: 11.5 }}>
                {p.headings.length} 个大纲标题
              </span>
              <button
                className="btn-ghost btn-xs"
                onClick={() => {
                  navigator.clipboard?.writeText(p.rawText);
                  onNotify("ok", "已复制文档原文");
                }}
              >
                <Copy size={12} /> 复制
              </button>
            </div>
          </div>

          {p.compileHint && (
            <div className="preview-notice-bar">{p.compileHint}</div>
          )}

          {p.compiledPdfUrl ? (
            <div className="preview-pdf-wrap">
              <iframe
                title={`${data.fileName} (PDF)`}
                src={appendCacheBust(p.compiledPdfUrl, cacheBust)}
                className="preview-pdf-iframe"
              />
            </div>
          ) : mdViewMode === "rendered" ? (
            <div className="preview-doc-scroll">
              <RichMarkdownBody markdown={p.rawText} headings={p.headings} />
            </div>
          ) : (
            <div ref={codeScrollRef} className="preview-code-scroll mono">
              {p.rawText.split(/\r?\n/).map((line, idx) => (
                <div
                  key={idx}
                  data-line={idx + 1}
                  className={`preview-code-line ${highlightLine === idx + 1 ? "highlighted" : ""}`}
                >
                  <span className="preview-ln">{idx + 1}</span>
                  <span className="preview-code-text">{line || " "}</span>
                </div>
              ))}
            </div>
          )}
        </div>
      );
    }

    // 4. STRUCTURED DATA (JSON / YAML / TOML / XML / CSV / TSV)
    if (p.kind === "structuredData") {
      return (
        <div className="preview-pane-col">
          <div className="preview-subbar">
            <div className="segmented-mini">
              <button
                className={structViewMode === "visual" ? "active" : ""}
                onClick={() => setStructViewMode("visual")}
              >
                <Layers size={11} /> {p.tablePreview ? "表格 / 树" : "树形视图"}
              </button>
              <button
                className={structViewMode === "source" ? "active" : ""}
                onClick={() => setStructViewMode("source")}
              >
                <Code2 size={11} /> 原始源码
              </button>
            </div>

            <div className="btn-group">
              <span className="text-muted" style={{ fontSize: 11.5 }}>一键转译：</span>
              <button
                className="btn-secondary btn-xs"
                disabled={transpiling}
                onClick={() => handleQuickTranspile("markdown")}
              >
                转 Markdown
              </button>
              <button
                className="btn-secondary btn-xs"
                disabled={transpiling}
                onClick={() => handleQuickTranspile("docx")}
              >
                转 Word (.docx)
              </button>
              <button
                className="btn-secondary btn-xs"
                disabled={transpiling}
                onClick={() => handleQuickTranspile("html")}
              >
                转 HTML 报告
              </button>
            </div>
          </div>

          {p.parseError && (
            <div className="alert error" style={{ margin: "8px 12px 0" }}>
              解析警告：{p.parseError}（下方可切换查看原始源码）
            </div>
          )}

          {structViewMode === "visual" && p.tablePreview ? (
            <SheetGrid sheet={p.tablePreview} />
          ) : structViewMode === "visual" && p.parsedJson !== undefined && p.parsedJson !== null ? (
            <div className="preview-doc-scroll">
              <JsonTreeNode value={p.parsedJson} />
            </div>
          ) : (
            <div className="preview-code-scroll mono">
              {p.rawText.split(/\r?\n/).map((line, idx) => (
                <div key={idx} className="preview-code-line">
                  <span className="preview-ln">{idx + 1}</span>
                  <span className="preview-code-text">{highlightCodeLine(line, p.format)}</span>
                </div>
              ))}
            </div>
          )}
        </div>
      );
    }

    // 5. OFFICE DOCUMENTS (DOCX / ODT / RTF / EPUB / DOC)
    if (p.kind === "officeDocument") {
      const metaEntries = Object.entries(p.metadata);
      return (
        <div className="preview-pane-col">
          <div className="preview-subbar">
            <div className="segmented-mini">
              <button
                className={officeViewMode === "rendered" ? "active" : ""}
                onClick={() => setOfficeViewMode("rendered")}
              >
                <FileText size={11} /> 排版阅读
              </button>
              <button
                className={officeViewMode === "plain" ? "active" : ""}
                onClick={() => setOfficeViewMode("plain")}
              >
                <Code2 size={11} /> 纯文本
              </button>
            </div>
            <div className="btn-group">
              {metaEntries.slice(0, 3).map(([k, v]) => (
                <span key={k} className="pill-code">{k}: {v}</span>
              ))}
              <button
                className="btn-ghost btn-xs"
                onClick={() => {
                  navigator.clipboard?.writeText(p.plainText);
                  onNotify("ok", "已复制文档纯文本");
                }}
              >
                <Copy size={12} /> 复制文本
              </button>
            </div>
          </div>

          {p.warnings.length > 0 && (
            <div className="preview-notice-bar">{p.warnings.join(" · ")}</div>
          )}

          {officeViewMode === "rendered" ? (
            <div className="preview-doc-scroll">
              <RichMarkdownBody markdown={p.markdownText || p.plainText} headings={p.headings} />
            </div>
          ) : (
            <pre className="preview-plain-scroll mono">{p.plainText}</pre>
          )}
        </div>
      );
    }

    // 6. SPREADSHEET (XLSX / XLS / ODS)
    if (p.kind === "spreadsheet") {
      const sheet = p.sheets[activeSheetIdx] ?? p.sheets[0];
      return (
        <div className="preview-pane-col">
          <div className="preview-sheet-tabs">
            {p.sheets.map((s, idx) => (
              <button
                key={s.name}
                className={`preview-sheet-tab ${idx === activeSheetIdx ? "active" : ""}`}
                onClick={() => setActiveSheetIdx(idx)}
              >
                <FileSpreadsheet size={12} />
                <span>{s.name}</span>
                <span className="wb-tab-count mono">{s.totalRows}</span>
              </button>
            ))}
          </div>
          {sheet ? (
            <SheetGrid sheet={sheet} />
          ) : (
            <div className="stage-empty-state">工作簿中暂无可读取的数据表</div>
          )}
        </div>
      );
    }

    // 7. PRESENTATION (PPTX / PPT)
    if (p.kind === "presentation") {
      return (
        <div className="preview-pane-col">
          {p.warnings.length > 0 && (
            <div className="preview-notice-bar">{p.warnings.join(" · ")}</div>
          )}
          <div className="preview-doc-scroll">
            <div className="slides-grid">
              {p.slides.map((slide) => (
                <div key={slide.index} className="slide-card">
                  <div className="slide-card-head">
                    <span className="pill-code mono">Slide {slide.index}</span>
                    <Presentation size={13} className="text-accent" />
                    <strong>{slide.title}</strong>
                  </div>
                  <div className="slide-card-body">
                    {slide.texts.length === 0 ? (
                      <span className="text-muted">（本页无提取文本，可能为纯图形/图表页）</span>
                    ) : (
                      slide.texts.map((t, ti) => (
                        <p key={ti} className="slide-text-line">{t}</p>
                      ))
                    )}
                  </div>
                </div>
              ))}
            </div>
          </div>
        </div>
      );
    }

    // 8. PDF
    if (p.kind === "pdf") {
      return (
        <div className="preview-pane-col">
          <div className="preview-subbar">
            <div className="segmented-mini">
              <button
                className={pdfViewMode === "viewer" ? "active" : ""}
                onClick={() => setPdfViewMode("viewer")}
              >
                <Eye size={11} /> PDF 视图
              </button>
              <button
                className={pdfViewMode === "text" ? "active" : ""}
                onClick={() => setPdfViewMode("text")}
                disabled={!p.textExtractAvailable}
              >
                <FileText size={11} /> 提取纯文本
              </button>
            </div>
            <div className="btn-group">
              {p.pageCount && <span className="pill-code mono">约 {p.pageCount} 页</span>}
              {p.extractedText && (
                <button
                  className="btn-ghost btn-xs"
                  onClick={() => {
                    navigator.clipboard?.writeText(p.extractedText || "");
                    onNotify("ok", "已复制 PDF 提取文本");
                  }}
                >
                  <Copy size={12} /> 复制文本
                </button>
              )}
            </div>
          </div>

          {pdfViewMode === "text" && p.extractedText ? (
            <pre className="preview-plain-scroll mono">{p.extractedText}</pre>
          ) : (
            <div className="preview-pdf-wrap">
              <iframe
                key={`pdf-${cacheBust}`}
                title={data.fileName}
                src={appendCacheBust(p.previewUrl, cacheBust)}
                className="preview-pdf-iframe"
              />
            </div>
          )}
        </div>
      );
    }

    // 9. IMAGE & SVG
    if (p.kind === "image") {
      const zoomStyle: React.CSSProperties =
        imgZoom === "fit"
          ? { maxWidth: "100%", maxHeight: "100%", objectFit: "contain" }
          : { width: imgZoom, height: "auto" };
      return (
        <div className="preview-pane-col">
          <div className="preview-subbar">
            <div className="btn-group">
              {p.rawSvg && (
                <div className="segmented-mini">
                  <button
                    className={svgViewMode === "graphic" ? "active" : ""}
                    onClick={() => setSvgViewMode("graphic")}
                  >
                    <ImageIcon size={11} /> 矢量图
                  </button>
                  <button
                    className={svgViewMode === "source" ? "active" : ""}
                    onClick={() => setSvgViewMode("source")}
                  >
                    <Code2 size={11} /> SVG 源码
                  </button>
                </div>
              )}
              {p.width && p.height && (
                <span className="pill-code mono">{p.width} × {p.height} px</span>
              )}
              <span className="pill-code mono">{formatBytes(p.byteSize)}</span>
            </div>

            {(!p.rawSvg || svgViewMode === "graphic") && (
              <div className="segmented-mini">
                {[
                  { id: "fit", label: "适应" },
                  { id: "50%", label: "50%" },
                  { id: "100%", label: "100%" },
                  { id: "180%", label: "180%" },
                ].map((z) => (
                  <button
                    key={z.id}
                    className={imgZoom === z.id ? "active" : ""}
                    onClick={() => setImgZoom(z.id)}
                  >
                    {z.label}
                  </button>
                ))}
              </div>
            )}
          </div>

          {p.rawSvg && svgViewMode === "source" ? (
            <div className="preview-code-scroll mono">
              {p.rawSvg.split(/\r?\n/).map((line, idx) => (
                <div key={idx} className="preview-code-line">
                  <span className="preview-ln">{idx + 1}</span>
                  <span className="preview-code-text">{highlightCodeLine(line, "xml")}</span>
                </div>
              ))}
            </div>
          ) : (
            <div className="preview-image-stage">
              <img
                src={appendCacheBust(p.previewUrl, cacheBust)}
                alt={data.fileName}
                style={zoomStyle}
              />
            </div>
          )}
        </div>
      );
    }

    // 10. FIRMWARE HEX DUMP
    if (p.kind === "hexDump") {
      return (
        <div className="preview-pane-col">
          <div className="preview-subbar">
            <span className="text-muted mono" style={{ fontSize: 11.5 }}>
              {p.summary || `${p.format.toUpperCase()} · 总计 ${formatBytes(p.totalBytes)}`}
            </span>
            <div className="btn-group">
              <span className="pill-code mono">
                0x{p.offset.toString(16).toUpperCase().padStart(8, "0")} (+{p.length} B)
              </span>
              <button
                className="btn-secondary btn-xs"
                disabled={hexOffset === 0}
                onClick={() => setHexOffset((o) => Math.max(0, o - 4096))}
              >
                <ChevronLeft size={12} /> 上 4KB
              </button>
              <button
                className="btn-secondary btn-xs"
                disabled={hexOffset + p.length >= p.totalBytes}
                onClick={() => setHexOffset((o) => o + 4096)}
              >
                下 4KB <ChevronRight size={12} />
              </button>
            </div>
          </div>

          <div className="preview-hex-scroll mono">
            {p.lines.map((hl) => (
              <div key={hl.address} className="hex-row">
                <span className="hex-addr">{hl.address}</span>
                <span className="hex-bytes">{hl.hexBytes}</span>
                <span className="hex-ascii">{hl.ascii}</span>
              </div>
            ))}
          </div>
        </div>
      );
    }

    // 11. ELF FIRMWARE SUMMARY
    if (p.kind === "elfSummary") {
      const totalMem = Math.max(1, p.flashBytes + p.ramBytes);
      const flashPct = Math.round((p.flashBytes / totalMem) * 100);
      const ramPct = 100 - flashPct;
      const q = elfFilter.trim().toLowerCase();
      const filteredSections = q
        ? p.sections.filter((s) => s.name.toLowerCase().includes(q) || s.region.toLowerCase().includes(q))
        : p.sections;

      return (
        <div className="preview-doc-scroll">
          <div className="elf-meta-row">
            <span className="pill-code mono"><Cpu size={11} /> {p.arch}</span>
            <span className="pill-code mono">{p.bits}-bit · {p.endian}</span>
            <span className="pill-code mono">{p.elfType}</span>
            <span className="pill-code mono">Entry: {p.entryPoint}</span>
          </div>

          <div className="elf-mem-cards">
            <div className="elf-mem-card">
              <div className="elf-mem-head">
                <strong>Flash 占用估算</strong>
                <span className="mono">{formatBytes(p.flashBytes)} ({p.flashBytes} B)</span>
              </div>
              <div className="elf-bar-track">
                <div className="elf-bar-fill flash" style={{ width: `${Math.max(4, flashPct)}%` }} />
              </div>
            </div>
            <div className="elf-mem-card">
              <div className="elf-mem-head">
                <strong>RAM 占用估算</strong>
                <span className="mono">{formatBytes(p.ramBytes)} ({p.ramBytes} B)</span>
              </div>
              <div className="elf-bar-track">
                <div className="elf-bar-fill ram" style={{ width: `${Math.max(4, ramPct)}%` }} />
              </div>
            </div>
          </div>

          <div className="section-label" style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
            <span>ELF Sections ({filteredSections.length})</span>
            <input
              type="text"
              style={{ width: 200, height: 24, padding: "2px 8px", fontSize: 12 }}
              value={elfFilter}
              onChange={(e) => setElfFilter(e.target.value)}
              placeholder="过滤段名..."
            />
          </div>
          <div className="preview-table-scroll" style={{ maxHeight: 280, marginBottom: 18 }}>
            <table className="preview-data-table mono">
              <thead>
                <tr>
                  <th>段名</th>
                  <th>地址</th>
                  <th>大小</th>
                  <th>标志</th>
                  <th>区域</th>
                </tr>
              </thead>
              <tbody>
                {filteredSections.map((s, idx) => (
                  <tr key={`${s.name}-${idx}`}>
                    <td>{s.name}</td>
                    <td>{s.address}</td>
                    <td>{formatBytes(s.size)}</td>
                    <td>{s.flags || "-"}</td>
                    <td>{s.region}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>

          {p.topSymbols.length > 0 && (
            <>
              <div className="section-label">Top 占用符号 ({p.topSymbols.length})</div>
              <div className="preview-table-scroll" style={{ maxHeight: 280 }}>
                <table className="preview-data-table mono">
                  <thead>
                    <tr>
                      <th>符号名</th>
                      <th>地址</th>
                      <th>大小</th>
                      <th>类型</th>
                    </tr>
                  </thead>
                  <tbody>
                    {p.topSymbols.map((sym, idx) => (
                      <tr key={`${sym.name}-${idx}`}>
                        <td>{sym.name}</td>
                        <td>{sym.address}</td>
                        <td>{formatBytes(sym.size)}</td>
                        <td>{sym.kind}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </>
          )}
        </div>
      );
    }

    // 12. STM32CubeMX .ioc
    if (p.kind === "stm32Ioc") {
      const q = iocFilter.trim().toLowerCase();
      const filteredPins = q
        ? p.pins.filter(
            (pin) =>
              pin.pin.toLowerCase().includes(q) ||
              pin.signal.toLowerCase().includes(q) ||
              pin.label.toLowerCase().includes(q)
          )
        : p.pins;

      return (
        <div className="preview-pane-col">
          <div className="preview-subbar">
            <div className="btn-group">
              <span className="pill-code mono"><Cpu size={11} /> {p.mcuName}</span>
              <span className="pill-code">{p.mcuFamily}</span>
              {p.projectName && <span className="pill-code">{p.projectName}</span>}
              <div className="segmented-mini">
                <button
                  className={iocViewMode === "pins" ? "active" : ""}
                  onClick={() => setIocViewMode("pins")}
                >
                  引脚与外设
                </button>
                <button
                  className={iocViewMode === "raw" ? "active" : ""}
                  onClick={() => setIocViewMode("raw")}
                >
                  原始 .ioc
                </button>
              </div>
            </div>
            {iocViewMode === "pins" && (
              <input
                type="text"
                style={{ width: 200, height: 24, padding: "2px 8px", fontSize: 12 }}
                value={iocFilter}
                onChange={(e) => setIocFilter(e.target.value)}
                placeholder="筛选引脚 / 信号 / 标签..."
              />
            )}
          </div>

          {iocViewMode === "raw" ? (
            <pre className="preview-plain-scroll mono">{p.rawText}</pre>
          ) : (
            <div className="preview-doc-scroll">
              <div className="section-label">已使能外设 ({p.peripherals.length})</div>
              <div className="chip-cloud" style={{ marginBottom: 16 }}>
                {p.peripherals.map((ip) => (
                  <span key={ip} className="pill-code mono">{ip}</span>
                ))}
              </div>

              <div className="section-label">引脚映射表 ({filteredPins.length})</div>
              <div className="preview-table-scroll">
                <table className="preview-data-table mono">
                  <thead>
                    <tr>
                      <th>引脚</th>
                      <th>复用信号</th>
                      <th>模式</th>
                      <th>用户标签 (GPIO_Label)</th>
                    </tr>
                  </thead>
                  <tbody>
                    {filteredPins.map((pin) => (
                      <tr key={pin.pin}>
                        <td><strong>{pin.pin}</strong></td>
                        <td>{pin.signal || "-"}</td>
                        <td>{pin.mode || "-"}</td>
                        <td>{pin.label || "-"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}
        </div>
      );
    }

    // 13. HARDWARE CAD (Gerber / KiCad)
    if (p.kind === "hardwareCad") {
      return (
        <div className="preview-pane-col">
          <div className="preview-subbar">
            <span>{p.summary}</span>
            <div className="btn-group">
              {p.layers.slice(0, 6).map((l) => (
                <span key={l} className="pill-code mono">{l}</span>
              ))}
            </div>
          </div>
          <pre className="preview-plain-scroll mono">{p.rawText}</pre>
        </div>
      );
    }

    // 14. SQLITE SUMMARY (READ-ONLY)
    if (p.kind === "sqliteSummary") {
      return (
        <div className="preview-pane-col">
          <div className="preview-sheet-tabs">
            {p.tables.map((tbl) => (
              <button
                key={tbl.name}
                className={`preview-sheet-tab ${p.activeTable === tbl.name ? "active" : ""}`}
                onClick={() => {
                  setSqliteTable(tbl.name);
                  setSqliteOffset(0);
                }}
              >
                <Database size={12} />
                <span className="mono">{tbl.name}</span>
                <span className="wb-tab-count mono">{tbl.rowCount}</span>
              </button>
            ))}
          </div>

          <div className="preview-subbar">
            <span className="text-muted mono" style={{ fontSize: 11.5 }}>
              只读连接 (SQLITE_OPEN_READ_ONLY) · 表 {p.activeTable || "-"} · 第{" "}
              {p.totalRows === 0 ? 0 : p.offset + 1}–{p.offset + p.rows.length} / {p.totalRows} 行
            </span>
            <div className="btn-group">
              <button
                className="btn-secondary btn-xs"
                disabled={sqliteOffset === 0}
                onClick={() => setSqliteOffset((o) => Math.max(0, o - 100))}
              >
                <ChevronLeft size={12} /> 上 100 行
              </button>
              <button
                className="btn-secondary btn-xs"
                disabled={!p.truncated}
                onClick={() => setSqliteOffset((o) => o + 100)}
              >
                下 100 行 <ChevronRight size={12} />
              </button>
            </div>
          </div>

          <div className="preview-table-scroll">
            <table className="preview-data-table mono">
              <thead>
                <tr>
                  <th className="row-idx-col">#</th>
                  {p.columns.map((c) => (
                    <th key={c}>{c}</th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {p.rows.map((r, rIdx) => (
                  <tr key={rIdx}>
                    <td className="row-idx-col">{p.offset + rIdx + 1}</td>
                    {p.columns.map((_, cIdx) => (
                      <td key={cIdx}>{r[cIdx] ?? ""}</td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      );
    }

    // 15. ARCHIVE TREE
    if (p.kind === "archiveTree") {
      const q = archiveFilter.trim().toLowerCase();
      const filtered = q
        ? p.entries.filter((e) => e.path.toLowerCase().includes(q))
        : p.entries;
      return (
        <div className="preview-pane-col">
          <div className="preview-subbar">
            <div className="btn-group">
              <Archive size={13} className="text-accent" />
              <span className="mono" style={{ fontSize: 12 }}>
                共 {p.totalEntries} 项 · 解压后 {formatBytes(p.totalUncompressed)} · 压缩体积{" "}
                {formatBytes(p.totalCompressed)}
              </span>
            </div>
            <input
              type="text"
              style={{ width: 220, height: 24, padding: "2px 8px", fontSize: 12 }}
              value={archiveFilter}
              onChange={(e) => setArchiveFilter(e.target.value)}
              placeholder="过滤包内路径..."
            />
          </div>
          <div className="preview-table-scroll">
            <table className="preview-data-table mono">
              <thead>
                <tr>
                  <th>路径</th>
                  <th>类型</th>
                  <th>原始大小</th>
                  <th>压缩后</th>
                </tr>
              </thead>
              <tbody>
                {filtered.map((entry, idx) => (
                  <tr key={`${entry.path}-${idx}`}>
                    <td>{entry.path}</td>
                    <td>{entry.isDir ? "目录" : "文件"}</td>
                    <td>{entry.isDir ? "-" : formatBytes(entry.uncompressedSize)}</td>
                    <td>{entry.isDir ? "-" : formatBytes(entry.compressedSize)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      );
    }

    // 16. UNSUPPORTED SPECIAL DEGRADATION
    return (
      <div className="preview-doc-scroll">
        <div className="unsupported-special-card">
          <div className="btn-group" style={{ marginBottom: 8 }}>
            <ShieldAlert size={18} className="text-danger" />
            <strong>特殊 / 专有格式诚实降级展示</strong>
          </div>
          <p style={{ margin: "0 0 14px", fontSize: 13 }}>{p.reason}</p>

          <div className="unsupported-meta-grid mono">
            <div><span className="text-muted">MIME 推测：</span>{p.mimeGuess}</div>
            <div><span className="text-muted">文件体积：</span>{formatBytes(p.byteSize)} ({p.byteSize} B)</div>
            <div><span className="text-muted">SHA-256 前缀：</span>{p.sha256Prefix}</div>
          </div>

          <div className="btn-group" style={{ margin: "14px 0" }}>
            <button
              className="btn-primary btn-sm"
              onClick={() =>
                api.openInExternalApp(data.path).catch((e) => onNotify("error", api.parseError(e)))
              }
            >
              <ExternalLink size={13} /> 用系统默认专业软件打开
            </button>
            <button
              className="btn-secondary btn-sm"
              onClick={() =>
                api.openInFileManager(data.path).catch((e) => onNotify("error", api.parseError(e)))
              }
            >
              <FolderOpen size={13} /> 在文件管理器中显示
            </button>
          </div>

          <div className="section-label">文件头 256 字节摘要 (Hex Head)</div>
          <pre className="unsupported-hex-head mono">{p.hexHead}</pre>
        </div>
      </div>
    );
  };

  return (
    <div className="universal-preview-root">
      {/* Strictly Read-Only File Header Bar */}
      <div className="preview-header-bar">
        <div className="preview-header-left">
          <FileCode size={15} className="text-accent" />
          <strong className="truncate">{data.fileName}</strong>
          <span className="pill-code readonly-pill">只读</span>
          <span className="pill-code mono">{kindLabel(p)}</span>
          <span className="text-muted mono" style={{ fontSize: 11.5 }}>
            {formatBytes(data.byteSize)}
          </span>
        </div>

        <div className="preview-header-actions">
          {scope.kind === "project" && onOpenDiffWithHead && (
            <button
              className="btn-secondary btn-xs"
              onClick={() => onOpenDiffWithHead(filePath)}
              title="与 Git HEAD 版本对比差异"
            >
              <GitCompare size={12} /> 与 HEAD 对比
            </button>
          )}
          {onOpenInSplit && (
            <button
              className="btn-ghost btn-xs"
              onClick={() => onOpenInSplit(filePath)}
              title="在右侧分屏打开"
            >
              <Columns2 size={12} /> 分屏
            </button>
          )}
          <button
            className="btn-primary btn-xs"
            onClick={() =>
              api
                .openInExternalApp(data.path, highlightLine ?? undefined)
                .catch((e) => onNotify("error", api.parseError(e)))
            }
            title="使用外部专业软件打开并定位"
          >
            <ExternalLink size={12} /> 外部打开
          </button>
          <button
            className="icon-btn xs"
            onClick={() =>
              api.openInFileManager(data.path).catch((e) => onNotify("error", api.parseError(e)))
            }
            title="在文件管理器中显示"
          >
            <FolderOpen size={13} />
          </button>
          <button
            className="icon-btn xs"
            onClick={() => {
              navigator.clipboard?.writeText(data.path);
              onNotify("ok", "已复制文件路径");
            }}
            title="复制绝对路径"
          >
            <Copy size={13} />
          </button>
          <button
            className="icon-btn xs"
            onClick={() => loadPreview({}, false)}
            title="刷新预览"
          >
            <RefreshCw size={13} className={loading ? "spin" : ""} />
          </button>
        </div>
      </div>

      {/* Main Read-Only Preview Content */}
      <div className="preview-body-wrap">{renderBody()}</div>
    </div>
  );
};
