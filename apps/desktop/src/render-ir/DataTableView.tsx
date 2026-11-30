import React, { useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  ArrowDown,
  ArrowUp,
  ArrowUpDown,
  Copy,
  Download,
  Search,
  Table2,
  X,
} from "lucide-react";
import type { DataTablePage, ExportFormat, JsonValue } from "../types/protocol";

export interface DataTableViewProps {
  title?: string;
  page: DataTablePage;
  sortable?: boolean;
  filterable?: boolean;
  onFetchPage?: (cursor: string) => void;
  onExport?: (format: ExportFormat) => void;
  loadingMore?: boolean;
}

function formatCellPreview(val: JsonValue): string {
  if (val === null || val === undefined) return "NULL";
  if (typeof val === "string") return val;
  if (typeof val === "number" || typeof val === "boolean") return String(val);
  try {
    return JSON.stringify(val);
  } catch {
    return String(val);
  }
}

function compareCells(a: JsonValue, b: JsonValue): number {
  if (a === b) return 0;
  if (a === null || a === undefined) return -1;
  if (b === null || b === undefined) return 1;
  if (typeof a === "number" && typeof b === "number") return a - b;
  return formatCellPreview(a).localeCompare(formatCellPreview(b), undefined, {
    numeric: true,
    sensitivity: "base",
  });
}

export const DataTableView: React.FC<DataTableViewProps> = ({
  title,
  page,
  sortable = true,
  filterable = true,
  onFetchPage,
  onExport,
  loadingMore = false,
}) => {
  const [filterText, setFilterText] = useState("");
  const [sortState, setSortState] = useState<{ colIdx: number; dir: "asc" | "desc" } | null>(
    null,
  );
  const [inspectedCell, setInspectedCell] = useState<{
    colName: string;
    dataType: string;
    value: JsonValue;
  } | null>(null);

  const parentRef = useRef<HTMLDivElement | null>(null);

  const processedRows = useMemo(() => {
    const q = filterText.trim().toLowerCase();
    let rows = page.rows;
    if (q) {
      rows = rows.filter((row) =>
        row.some((cell) => formatCellPreview(cell).toLowerCase().includes(q)),
      );
    }
    if (sortState) {
      const { colIdx, dir } = sortState;
      rows = [...rows].sort((a, b) => {
        const cmp = compareCells(a[colIdx] ?? null, b[colIdx] ?? null);
        return dir === "asc" ? cmp : -cmp;
      });
    }
    return rows;
  }, [page.rows, filterText, sortState]);

  const rowVirtualizer = useVirtualizer({
    count: processedRows.length,
    getScrollElement: () => parentRef.current,
    estimateSize: () => 29,
    overscan: 12,
  });

  const toggleSort = (colIdx: number) => {
    if (!sortable) return;
    setSortState((prev) => {
      if (!prev || prev.colIdx !== colIdx) return { colIdx, dir: "asc" };
      if (prev.dir === "asc") return { colIdx, dir: "desc" };
      return null;
    });
  };

  const totalWidth = Math.max(400, page.columns.length * 165 + 48);

  return (
    <div className="ir-container" data-testid="ir-data-table">
      <div className="ir-toolbar">
        <div className="ir-toolbar-group">
          <Table2 size={14} />
          <span style={{ fontWeight: 600 }}>{title || "Data Table"}</span>
          <span className="badge">
            {processedRows.length}
            {page.totalHint ? ` / ~${page.totalHint}` : ""} rows
          </span>
          <span className="badge">{page.columns.length} cols</span>
          {page.truncated && <span className="badge badge-warn">Truncated</span>}
        </div>

        <div className="ir-toolbar-group">
          {filterable && (
            <div style={{ position: "relative", width: 180 }}>
              <Search
                size={12}
                style={{
                  position: "absolute",
                  left: 8,
                  top: "50%",
                  transform: "translateY(-50%)",
                  color: "var(--text-muted)",
                }}
              />
              <input
                type="text"
                className="input input-sm"
                style={{ paddingLeft: 26 }}
                placeholder="Filter rows…"
                value={filterText}
                onChange={(e) => setFilterText(e.target.value)}
              />
            </div>
          )}

          {page.nextCursor && onFetchPage && (
            <button
              type="button"
              className="btn btn-xs btn-primary"
              disabled={loadingMore}
              onClick={() => onFetchPage(page.nextCursor!)}
            >
              {loadingMore ? "Loading…" : "Next Page"}
            </button>
          )}

          {onExport && (
            <>
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => onExport("csv")}
                title="Export CSV Artifact"
              >
                <Download size={12} />
                CSV
              </button>
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => onExport("json")}
                title="Export JSON Artifact"
              >
                JSON
              </button>
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => onExport("markdown")}
                title="Export Markdown Artifact"
              >
                MD
              </button>
            </>
          )}
        </div>
      </div>

      <div ref={parentRef} className="ir-table-viewport">
        <div style={{ minWidth: totalWidth }}>
          <div className="ir-table-header">
            <div
              className="ir-table-cell"
              style={{ flex: "0 0 48px", minWidth: 48, textAlign: "right", color: "var(--text-muted)" }}
            >
              #
            </div>
            {page.columns.map((col, idx) => {
              const isSorted = sortState?.colIdx === idx;
              return (
                <div
                  key={`${col.name}-${idx}`}
                  className="ir-table-cell"
                  style={{
                    flex: "0 0 165px",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 4,
                    cursor: sortable ? "pointer" : "default",
                  }}
                  onClick={() => toggleSort(idx)}
                  title={`${col.name} (${col.dataType}${col.nullable ? ", nullable" : ""})`}
                >
                  <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                    {col.name}
                    <span style={{ color: "var(--text-muted)", fontWeight: 400, marginLeft: 4 }}>
                      {col.dataType}
                    </span>
                  </span>
                  {sortable &&
                    (isSorted ? (
                      sortState.dir === "asc" ? (
                        <ArrowUp size={11} />
                      ) : (
                        <ArrowDown size={11} />
                      )
                    ) : (
                      <ArrowUpDown size={11} style={{ opacity: 0.35 }} />
                    ))}
                </div>
              );
            })}
          </div>

          {processedRows.length === 0 ? (
            <div className="empty-state" style={{ padding: 24 }}>
              No rows match the current filter.
            </div>
          ) : (
            <div
              style={{
                height: `${rowVirtualizer.getTotalSize()}px`,
                width: "100%",
                position: "relative",
              }}
            >
              {rowVirtualizer.getVirtualItems().map((vRow) => {
                const row = processedRows[vRow.index];
                return (
                  <div
                    key={vRow.key}
                    className="ir-table-row"
                    style={{
                      position: "absolute",
                      top: 0,
                      left: 0,
                      width: "100%",
                      height: `${vRow.size}px`,
                      transform: `translateY(${vRow.start}px)`,
                    }}
                  >
                    <div
                      className="ir-table-cell"
                      style={{
                        flex: "0 0 48px",
                        minWidth: 48,
                        textAlign: "right",
                        color: "var(--text-muted)",
                      }}
                    >
                      {vRow.index + 1}
                    </div>
                    {page.columns.map((col, colIdx) => {
                      const val = row[colIdx] ?? null;
                      const isNull = val === null || val === undefined;
                      const preview = formatCellPreview(val);
                      return (
                        <div
                          key={colIdx}
                          className={`ir-table-cell${isNull ? " ir-table-cell-null" : ""}`}
                          style={{ flex: "0 0 165px", cursor: "pointer" }}
                          title="Click to inspect full cell value"
                          onClick={() =>
                            setInspectedCell({
                              colName: col.name,
                              dataType: col.dataType,
                              value: val,
                            })
                          }
                        >
                          {preview}
                        </div>
                      );
                    })}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>

      {inspectedCell && (
        <div className="modal-backdrop" onClick={() => setInspectedCell(null)}>
          <div className="modal-card" style={{ maxWidth: 560 }} onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <div className="panel-title">
                <span className="mono">{inspectedCell.colName}</span>
                <span className="badge">{inspectedCell.dataType}</span>
              </div>
              <button
                type="button"
                className="btn btn-ghost btn-icon"
                onClick={() => setInspectedCell(null)}
              >
                <X size={14} />
              </button>
            </div>
            <div className="modal-body">
              <pre
                className="mono"
                style={{
                  margin: 0,
                  padding: 12,
                  borderRadius: 6,
                  background: "var(--bg-inset)",
                  border: "1px solid var(--border-subtle)",
                  whiteSpace: "pre-wrap",
                  wordBreak: "break-word",
                  maxHeight: 360,
                  overflow: "auto",
                  fontSize: 12,
                }}
              >
                {typeof inspectedCell.value === "string"
                  ? inspectedCell.value
                  : JSON.stringify(inspectedCell.value, null, 2)}
              </pre>
            </div>
            <div className="modal-footer">
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => {
                  const text =
                    typeof inspectedCell.value === "string"
                      ? inspectedCell.value
                      : JSON.stringify(inspectedCell.value, null, 2);
                  void navigator.clipboard.writeText(text);
                }}
              >
                <Copy size={12} />
                Copy Value
              </button>
              <button
                type="button"
                className="btn btn-xs btn-primary"
                onClick={() => setInspectedCell(null)}
              >
                Close
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
