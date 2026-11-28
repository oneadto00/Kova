import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  ArrowLeftRight,
  Columns2,
  Copy,
  File,
  GitCompare,
  List,
  Loader2,
  RefreshCw,
  Rows2,
} from "lucide-react";
import * as api from "../api/kova";
import type { DiffLineItem, DiffResponse } from "../types/kova";

export interface UniversalDiffViewProps {
  mode: "git" | "files";
  projectId?: string | null;
  relPath?: string;
  baseRev?: string;
  targetRev?: string;
  leftPath?: string;
  rightPath?: string;
  fsTick: number;
  onNotify: (kind: "ok" | "error", text: string) => void;
}

const MODE_LABELS: Record<string, string> = {
  text: "代码 / 文本 Diff",
  structured: "结构化数据 Diff",
  document: "办公 / 开发文档 Diff",
  binary: "二进制摘要 Diff",
};

interface SplitPair {
  left: DiffLineItem | null;
  right: DiffLineItem | null;
}

function buildSplitPairs(lines: DiffLineItem[]): SplitPair[] {
  const pairs: SplitPair[] = [];
  let i = 0;
  while (i < lines.length) {
    const cur = lines[i];
    if (cur.kind === "equal") {
      pairs.push({ left: cur, right: cur });
      i++;
      continue;
    }
    const dels: DiffLineItem[] = [];
    const adds: DiffLineItem[] = [];
    while (i < lines.length && lines[i].kind === "del") {
      dels.push(lines[i]);
      i++;
    }
    while (i < lines.length && lines[i].kind === "add") {
      adds.push(lines[i]);
      i++;
    }
    const maxLen = Math.max(dels.length, adds.length);
    for (let k = 0; k < maxLen; k++) {
      pairs.push({ left: dels[k] ?? null, right: adds[k] ?? null });
    }
    if (maxLen === 0) {
      pairs.push({ left: cur, right: cur });
      i++;
    }
  }
  return pairs;
}

function renderLineWithInline(item: DiffLineItem): React.ReactNode {
  if (!item.inlineSegments || item.inlineSegments.length === 0) {
    return item.text || " ";
  }
  return item.inlineSegments.map((seg, idx) => {
    if (seg.kind === "add") {
      return <span key={idx} className="diff-inline-add">{seg.text}</span>;
    }
    if (seg.kind === "del") {
      return <span key={idx} className="diff-inline-del">{seg.text}</span>;
    }
    return <React.Fragment key={idx}>{seg.text}</React.Fragment>;
  });
}

export const UniversalDiffView: React.FC<UniversalDiffViewProps> = ({
  mode,
  projectId,
  relPath = "",
  baseRev: initialBase = "HEAD",
  targetRev: initialTarget = "__WORKING__",
  leftPath: initialLeft = "",
  rightPath: initialRight = "",
  fsTick,
  onNotify,
}) => {
  const [baseRev, setBaseRev] = useState(initialBase);
  const [targetRev, setTargetRev] = useState(initialTarget);
  const [leftPath, setLeftPath] = useState(initialLeft);
  const [rightPath, setRightPath] = useState(initialRight);

  const [diff, setDiff] = useState<DiffResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [viewMode, setViewMode] = useState<"split" | "unified" | "structured">("split");

  useEffect(() => {
    setBaseRev(initialBase);
    setTargetRev(initialTarget);
  }, [initialBase, initialTarget, relPath]);

  useEffect(() => {
    setLeftPath(initialLeft);
    setRightPath(initialRight);
  }, [initialLeft, initialRight]);

  const runDiff = useCallback(
    async (silent = false) => {
      if (mode === "git") {
        if (!projectId || !relPath) return;
      } else {
        if (!leftPath.trim() || !rightPath.trim()) {
          setDiff(null);
          return;
        }
      }
      if (!silent) setLoading(true);
      setError(null);
      try {
        const res =
          mode === "git"
            ? await api.diffGitFile(projectId!, relPath, baseRev, targetRev)
            : await api.diffFiles(leftPath.trim(), rightPath.trim());
        setDiff(res);
      } catch (err) {
        setError(api.parseError(err));
      } finally {
        setLoading(false);
      }
    },
    [mode, projectId, relPath, baseRev, targetRev, leftPath, rightPath]
  );

  useEffect(() => {
    runDiff(false);
  }, [runDiff]);

  useEffect(() => {
    if (fsTick > 0 && mode === "git" && targetRev === "__WORKING__") {
      runDiff(true);
    }
  }, [fsTick, mode, targetRev, runDiff]);

  const splitPairs = useMemo(() => buildSplitPairs(diff?.lines ?? []), [diff?.lines]);

  return (
    <div className="universal-preview-root">
      {/* Top Diff Header */}
      <div className="preview-header-bar">
        <div className="preview-header-left">
          <GitCompare size={15} className="text-accent" />
          <strong className="truncate">
            {mode === "git" ? `文档 / 代码对比 · ${relPath}` : "本地双文件只读对比"}
          </strong>
          {diff && (
            <>
              <span className="pill-code">{MODE_LABELS[diff.mode] ?? diff.mode}</span>
              <span className="pill-code mono">{diff.fileType.toUpperCase()}</span>
              <span className="stat-add mono">+{diff.additions}</span>
              <span className="stat-del mono">-{diff.deletions}</span>
            </>
          )}
        </div>

        <div className="preview-header-actions">
          <div className="segmented-mini">
            <button
              className={viewMode === "split" ? "active" : ""}
              onClick={() => setViewMode("split")}
              title="左右并排对比"
            >
              <Columns2 size={11} /> 并排
            </button>
            <button
              className={viewMode === "unified" ? "active" : ""}
              onClick={() => setViewMode("unified")}
              title="统一视图"
            >
              <Rows2 size={11} /> 统一
            </button>
            {diff && diff.structuredChanges.length > 0 && (
              <button
                className={viewMode === "structured" ? "active" : ""}
                onClick={() => setViewMode("structured")}
                title="结构化路径变更列表"
              >
                <List size={11} /> 结构变更 ({diff.structuredChanges.length})
              </button>
            )}
          </div>

          {diff && (
            <button
              className="btn-ghost btn-xs"
              onClick={() => {
                navigator.clipboard?.writeText(diff.unifiedDiff);
                onNotify("ok", "已复制 Unified Diff");
              }}
            >
              <Copy size={12} /> 复制 Diff
            </button>
          )}
          <button className="icon-btn xs" onClick={() => runDiff(false)} title="重新对比">
            <RefreshCw size={13} className={loading ? "spin" : ""} />
          </button>
        </div>
      </div>

      {/* Revision / File Picker Subbar */}
      <div className="preview-subbar">
        {mode === "git" ? (
          <div className="btn-group" style={{ width: "100%", flexWrap: "wrap" }}>
            <span className="text-muted" style={{ fontSize: 12 }}>基准版本 (Base):</span>
            <input
              type="text"
              className="mono"
              style={{ width: 150, height: 26, padding: "2px 8px", fontSize: 12 }}
              value={baseRev}
              onChange={(e) => setBaseRev(e.target.value)}
              placeholder="HEAD 或提交哈希"
            />
            <span className="text-muted" style={{ fontSize: 12 }}>目标版本 (Target):</span>
            <input
              type="text"
              className="mono"
              style={{ width: 150, height: 26, padding: "2px 8px", fontSize: 12 }}
              value={targetRev}
              onChange={(e) => setTargetRev(e.target.value)}
              placeholder="__WORKING__ 或提交哈希"
            />
            <button className="btn-secondary btn-xs" onClick={() => runDiff(false)}>
              应用对比
            </button>
            <span className="text-muted" style={{ fontSize: 11.5, marginLeft: "auto" }}>
              通过 git show 只读提取，绝不切换工作树
            </span>
          </div>
        ) : (
          <div className="local-diff-picker-row">
            <div className="input-row flex-1">
              <input
                type="text"
                className="mono"
                style={{ height: 26, fontSize: 12 }}
                value={leftPath}
                onChange={(e) => setLeftPath(e.target.value)}
                placeholder="左侧旧版本文件（支持 DOCX/XLSX/PDF/MD/JSON/代码）"
              />
              <button
                className="btn-secondary btn-xs"
                onClick={async () => {
                  const picked = await api.pickFile("选择左侧对比文件");
                  if (picked) setLeftPath(picked);
                }}
              >
                <File size={11} /> 左文件
              </button>
            </div>
            <button
              className="icon-btn xs"
              title="互换左右文件"
              onClick={() => {
                setLeftPath(rightPath);
                setRightPath(leftPath);
              }}
            >
              <ArrowLeftRight size={13} />
            </button>
            <div className="input-row flex-1">
              <input
                type="text"
                className="mono"
                style={{ height: 26, fontSize: 12 }}
                value={rightPath}
                onChange={(e) => setRightPath(e.target.value)}
                placeholder="右侧新版本文件"
              />
              <button
                className="btn-secondary btn-xs"
                onClick={async () => {
                  const picked = await api.pickFile("选择右侧对比文件");
                  if (picked) setRightPath(picked);
                }}
              >
                <File size={11} /> 右文件
              </button>
            </div>
          </div>
        )}
      </div>

      {diff && diff.warnings.length > 0 && (
        <div className="preview-notice-bar">{diff.warnings.join(" · ")}</div>
      )}

      {error && (
        <div className="alert error" style={{ margin: 12 }}>
          对比失败：{error}
        </div>
      )}

      {/* Body */}
      <div className="preview-body-wrap">
        {loading && !diff ? (
          <div className="center-loading">
            <Loader2 size={18} className="spin" />
            <span>正在提取文档并计算差异...</span>
          </div>
        ) : !diff ? (
          <div className="stage-empty-state">
            <GitCompare size={28} className="text-muted" />
            <div className="stage-empty-title">选择两侧文件以开始只读对比</div>
            <p className="text-muted">
              支持代码、Markdown、JSON / YAML / TOML / CSV 以及 Word (.docx)、Excel (.xlsx)、PPTX、PDF 文档内容对比。
            </p>
          </div>
        ) : viewMode === "structured" && diff.structuredChanges.length > 0 ? (
          <div className="preview-table-scroll">
            <table className="preview-data-table mono">
              <thead>
                <tr>
                  <th>变更路径</th>
                  <th>类型</th>
                  <th>变更前</th>
                  <th>变更后</th>
                </tr>
              </thead>
              <tbody>
                {diff.structuredChanges.map((ch, idx) => (
                  <tr key={`${ch.path}-${idx}`}>
                    <td><strong>{ch.path}</strong></td>
                    <td>
                      <span className={`pill-code diff-kind-${ch.kind}`}>{ch.kind}</span>
                    </td>
                    <td className="diff-cell-del">{ch.before ?? "-"}</td>
                    <td className="diff-cell-add">{ch.after ?? "-"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : diff.additions === 0 && diff.deletions === 0 ? (
          <div className="stage-empty-state">
            <div className="stage-empty-title">两侧内容完全一致，无差异</div>
            <p className="text-muted mono" style={{ fontSize: 12 }}>
              {diff.leftLabel} === {diff.rightLabel}
            </p>
          </div>
        ) : viewMode === "unified" ? (
          <div className="preview-code-scroll mono">
            {diff.lines.map((line, idx) => (
              <div key={idx} className={`udiff-row udiff-${line.kind}`}>
                <span className="udiff-ln">{line.oldLine ?? ""}</span>
                <span className="udiff-ln">{line.newLine ?? ""}</span>
                <span className="udiff-sign">
                  {line.kind === "add" ? "+" : line.kind === "del" ? "-" : " "}
                </span>
                <span className="udiff-text">{renderLineWithInline(line)}</span>
              </div>
            ))}
          </div>
        ) : (
          <div className="udiff-split-scroll mono">
            <div className="udiff-split-head">
              <div className="truncate">{diff.leftLabel}</div>
              <div className="truncate">{diff.rightLabel}</div>
            </div>
            {splitPairs.map((pair, idx) => (
              <div key={idx} className="udiff-split-row">
                <div className={`udiff-split-cell ${pair.left ? `udiff-${pair.left.kind}` : "udiff-pad"}`}>
                  <span className="udiff-ln">{pair.left?.oldLine ?? ""}</span>
                  <span className="udiff-text">
                    {pair.left ? renderLineWithInline(pair.left) : " "}
                  </span>
                </div>
                <div className={`udiff-split-cell ${pair.right ? `udiff-${pair.right.kind}` : "udiff-pad"}`}>
                  <span className="udiff-ln">{pair.right?.newLine ?? ""}</span>
                  <span className="udiff-text">
                    {pair.right ? renderLineWithInline(pair.right) : " "}
                  </span>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
};
