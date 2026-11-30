import React, { useMemo, useState } from "react";
import { Columns2, FileDiff, Rows3, TableProperties } from "lucide-react";
import { useI18n } from "../i18n";
import type { DiffHunk, DiffMode, JsonValue, StructuredDiffEntry } from "../types/protocol";

export interface DiffViewProps {
  title?: string;
  mode: DiffMode;
  leftLabel: string;
  rightLabel: string;
  hunks: DiffHunk[];
  structuredChanges: StructuredDiffEntry[];
}

interface WordSegment {
  text: string;
  changed: boolean;
}

function diffLineWords(oldLine: string, newLine: string): [WordSegment[], WordSegment[]] {
  const a = oldLine.split(/(\s+)/);
  const b = newLine.split(/(\s+)/);
  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < a.length - prefix &&
    suffix < b.length - prefix &&
    a[a.length - 1 - suffix] === b[b.length - 1 - suffix]
  ) {
    suffix += 1;
  }

  const buildSegments = (arr: string[]): WordSegment[] => {
    const segs: WordSegment[] = [];
    if (prefix > 0) segs.push({ text: arr.slice(0, prefix).join(""), changed: false });
    const midEnd = arr.length - suffix;
    if (midEnd > prefix) segs.push({ text: arr.slice(prefix, midEnd).join(""), changed: true });
    if (suffix > 0) segs.push({ text: arr.slice(midEnd).join(""), changed: false });
    return segs;
  };

  return [buildSegments(a), buildSegments(b)];
}

interface SplitRow {
  leftNum?: number;
  leftText?: string;
  leftSegs?: WordSegment[];
  leftType: "ctx" | "del" | "empty";
  rightNum?: number;
  rightText?: string;
  rightSegs?: WordSegment[];
  rightType: "ctx" | "add" | "empty";
}

function buildSplitRows(hunk: DiffHunk): SplitRow[] {
  const rows: SplitRow[] = [];
  let oldNum = hunk.oldStart;
  let newNum = hunk.newStart;
  const raw = hunk.lines.filter((l) => !l.startsWith("@@"));

  let i = 0;
  while (i < raw.length) {
    const line = raw[i];
    if (line.startsWith("-")) {
      const dels: Array<{ num: number; text: string }> = [];
      const adds: Array<{ num: number; text: string }> = [];
      while (i < raw.length && raw[i].startsWith("-")) {
        dels.push({ num: oldNum++, text: raw[i].slice(1) });
        i += 1;
      }
      while (i < raw.length && raw[i].startsWith("+")) {
        adds.push({ num: newNum++, text: raw[i].slice(1) });
        i += 1;
      }
      const maxPairs = Math.max(dels.length, adds.length);
      for (let p = 0; p < maxPairs; p += 1) {
        const d = dels[p];
        const a = adds[p];
        let leftSegs: WordSegment[] | undefined;
        let rightSegs: WordSegment[] | undefined;
        if (d && a) {
          [leftSegs, rightSegs] = diffLineWords(d.text, a.text);
        }
        rows.push({
          leftNum: d?.num,
          leftText: d?.text,
          leftSegs,
          leftType: d ? "del" : "empty",
          rightNum: a?.num,
          rightText: a?.text,
          rightSegs,
          rightType: a ? "add" : "empty",
        });
      }
    } else if (line.startsWith("+")) {
      rows.push({
        leftType: "empty",
        rightNum: newNum++,
        rightText: line.slice(1),
        rightType: "add",
      });
      i += 1;
    } else {
      const text = line.startsWith(" ") ? line.slice(1) : line;
      rows.push({
        leftNum: oldNum++,
        leftText: text,
        leftType: "ctx",
        rightNum: newNum++,
        rightText: text,
        rightType: "ctx",
      });
      i += 1;
    }
  }
  return rows;
}

function formatJsonBrief(val?: JsonValue): string {
  if (val === undefined) return "—";
  if (val === null) return "null";
  if (typeof val === "string") return val;
  try {
    return JSON.stringify(val, null, 2);
  } catch {
    return String(val);
  }
}

export const DiffView: React.FC<DiffViewProps> = ({
  title,
  mode,
  leftLabel,
  rightLabel,
  hunks,
  structuredChanges,
}) => {
  const { t } = useI18n();
  const hasHunks = hunks.length > 0;
  const hasStructured = structuredChanges.length > 0;
  const defaultTab: DiffMode =
    mode === "structured" && hasStructured
      ? "structured"
      : mode === "split"
        ? "split"
        : hasHunks
          ? "unified"
          : hasStructured
            ? "structured"
            : "unified";

  const [viewMode, setViewMode] = useState<DiffMode>(defaultTab);

  const stats = useMemo(() => {
    let added = 0;
    let removed = 0;
    for (const h of hunks) {
      for (const l of h.lines) {
        if (l.startsWith("+") && !l.startsWith("+++")) added += 1;
        else if (l.startsWith("-") && !l.startsWith("---")) removed += 1;
      }
    }
    return { added, removed };
  }, [hunks]);

  return (
    <div className="ir-container" data-testid="ir-diff-view">
      <div className="ir-toolbar">
        <div className="ir-toolbar-group">
          <FileDiff size={14} />
          <span style={{ fontWeight: 600 }}>{title || t("ir.diff.defaultTitle")}</span>
          <span className="badge mono">
            {leftLabel} → {rightLabel}
          </span>
          {hasHunks && (
            <>
              <span className="badge badge-ok">+{stats.added}</span>
              <span className="badge badge-err">-{stats.removed}</span>
            </>
          )}
          {hasStructured && (
            <span className="badge badge-info">
              {t("ir.diff.structuralCount", { count: structuredChanges.length })}
            </span>
          )}
        </div>

        <div className="tab-strip">
          <button
            type="button"
            className={`tab-btn${viewMode === "unified" ? " active" : ""}`}
            onClick={() => setViewMode("unified")}
          >
            <Rows3 size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
            {t("ir.diff.unified")}
          </button>
          <button
            type="button"
            className={`tab-btn${viewMode === "split" ? " active" : ""}`}
            onClick={() => setViewMode("split")}
          >
            <Columns2 size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
            {t("ir.diff.split")}
          </button>
          {hasStructured && (
            <button
              type="button"
              className={`tab-btn${viewMode === "structured" ? " active" : ""}`}
              onClick={() => setViewMode("structured")}
            >
              <TableProperties size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
              {t("ir.diff.structured", { count: structuredChanges.length })}
            </button>
          )}
        </div>
      </div>

      {viewMode === "structured" ? (
        <div className="ir-diff-scroll" style={{ padding: 10 }}>
          {structuredChanges.length === 0 ? (
            <div className="empty-state">{t("ir.diff.noStructured")}</div>
          ) : (
            <table style={{ width: "100%", borderCollapse: "collapse", fontSize: 12 }}>
              <thead>
                <tr style={{ background: "var(--bg-elevated)", textAlign: "left" }}>
                  <th style={{ padding: "6px 8px", borderBottom: "1px solid var(--border-default)" }}>
                    {t("ir.diff.colPath")}
                  </th>
                  <th style={{ padding: "6px 8px", borderBottom: "1px solid var(--border-default)" }}>
                    {t("ir.diff.colChange")}
                  </th>
                  <th style={{ padding: "6px 8px", borderBottom: "1px solid var(--border-default)" }}>
                    {t("ir.diff.colBefore", { label: leftLabel })}
                  </th>
                  <th style={{ padding: "6px 8px", borderBottom: "1px solid var(--border-default)" }}>
                    {t("ir.diff.colAfter", { label: rightLabel })}
                  </th>
                </tr>
              </thead>
              <tbody>
                {structuredChanges.map((entry, idx) => {
                  const badgeCls =
                    entry.change === "added"
                      ? "badge-ok"
                      : entry.change === "removed"
                        ? "badge-err"
                        : "badge-warn";
                  const changeText =
                    entry.change === "added"
                      ? t("ir.diff.added")
                      : entry.change === "removed"
                        ? t("ir.diff.removed")
                        : t("ir.diff.modified");
                  return (
                    <tr key={`${entry.path}-${idx}`} style={{ borderBottom: "1px solid var(--border-subtle)" }}>
                      <td className="mono" style={{ padding: "6px 8px", verticalAlign: "top" }}>
                        {entry.path}
                      </td>
                      <td style={{ padding: "6px 8px", verticalAlign: "top" }}>
                        <span className={`badge ${badgeCls}`}>{changeText}</span>
                      </td>
                      <td
                        className="mono"
                        style={{
                          padding: "6px 8px",
                          verticalAlign: "top",
                          color: "var(--diff-del-fg)",
                          whiteSpace: "pre-wrap",
                          wordBreak: "break-word",
                        }}
                      >
                        {formatJsonBrief(entry.before)}
                      </td>
                      <td
                        className="mono"
                        style={{
                          padding: "6px 8px",
                          verticalAlign: "top",
                          color: "var(--diff-add-fg)",
                          whiteSpace: "pre-wrap",
                          wordBreak: "break-word",
                        }}
                      >
                        {formatJsonBrief(entry.after)}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>
      ) : hunks.length === 0 ? (
        <div className="empty-state">
          {t("ir.diff.noTextual", { left: leftLabel, right: rightLabel })}
        </div>
      ) : viewMode === "split" ? (
        <div className="ir-diff-scroll">
          {hunks.map((hunk, hIdx) => {
            const splitRows = buildSplitRows(hunk);
            return (
              <div key={hIdx}>
                <div className="ir-diff-hunk-hdr">
                  @@ -{hunk.oldStart},{hunk.oldLines} +{hunk.newStart},{hunk.newLines} @@
                </div>
                {splitRows.map((row, rIdx) => (
                  <div key={rIdx} className="ir-diff-split">
                    <div
                      className={`ir-diff-split-cell${row.leftType === "del" ? " ir-diff-line del" : ""}`}
                    >
                      <span className="ir-code-gutter" style={{ width: 42, minWidth: 42 }}>
                        {row.leftNum ?? ""}
                      </span>
                      <span>
                        {row.leftSegs
                          ? row.leftSegs.map((seg, sIdx) => (
                              <span
                                key={sIdx}
                                className={seg.changed ? "ir-diff-word-del" : undefined}
                              >
                                {seg.text}
                              </span>
                            ))
                          : row.leftText ?? ""}
                      </span>
                    </div>
                    <div
                      className={`ir-diff-split-cell${row.rightType === "add" ? " ir-diff-line add" : ""}`}
                    >
                      <span className="ir-code-gutter" style={{ width: 42, minWidth: 42 }}>
                        {row.rightNum ?? ""}
                      </span>
                      <span>
                        {row.rightSegs
                          ? row.rightSegs.map((seg, sIdx) => (
                              <span
                                key={sIdx}
                                className={seg.changed ? "ir-diff-word-add" : undefined}
                              >
                                {seg.text}
                              </span>
                            ))
                          : row.rightText ?? ""}
                      </span>
                    </div>
                  </div>
                ))}
              </div>
            );
          })}
        </div>
      ) : (
        <div className="ir-diff-scroll">
          {hunks.map((hunk, hIdx) => {
            const splitRows = buildSplitRows(hunk);
            return (
              <div key={hIdx}>
                <div className="ir-diff-hunk-hdr">
                  @@ -{hunk.oldStart},{hunk.oldLines} +{hunk.newStart},{hunk.newLines} @@
                </div>
                {splitRows.map((row, rIdx) => {
                  const elems: React.ReactNode[] = [];
                  if (row.leftType === "ctx") {
                    elems.push(
                      <div key={`c-${rIdx}`} className="ir-diff-line">
                        <span className="ir-code-gutter" style={{ width: 44, minWidth: 44 }}>
                          {row.leftNum}
                        </span>
                        <span> {row.leftText}</span>
                      </div>,
                    );
                  } else {
                    if (row.leftType === "del") {
                      elems.push(
                        <div key={`d-${rIdx}`} className="ir-diff-line del">
                          <span className="ir-code-gutter" style={{ width: 44, minWidth: 44 }}>
                            {row.leftNum}
                          </span>
                          <span>
                            -
                            {row.leftSegs
                              ? row.leftSegs.map((seg, sIdx) => (
                                  <span
                                    key={sIdx}
                                    className={seg.changed ? "ir-diff-word-del" : undefined}
                                  >
                                    {seg.text}
                                  </span>
                                ))
                              : row.leftText}
                          </span>
                        </div>,
                      );
                    }
                    if (row.rightType === "add") {
                      elems.push(
                        <div key={`a-${rIdx}`} className="ir-diff-line add">
                          <span className="ir-code-gutter" style={{ width: 44, minWidth: 44 }}>
                            {row.rightNum}
                          </span>
                          <span>
                            +
                            {row.rightSegs
                              ? row.rightSegs.map((seg, sIdx) => (
                                  <span
                                    key={sIdx}
                                    className={seg.changed ? "ir-diff-word-add" : undefined}
                                  >
                                    {seg.text}
                                  </span>
                                ))
                              : row.rightText}
                          </span>
                        </div>,
                      );
                    }
                  }
                  return <React.Fragment key={rIdx}>{elems}</React.Fragment>;
                })}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
};
