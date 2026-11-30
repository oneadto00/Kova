import React, { useMemo, useState } from "react";
import { Braces, ChevronDown, ChevronRight, Copy, Search } from "lucide-react";
import { useI18n } from "../i18n";
import type { JsonValue } from "../types/protocol";

export interface TreeJsonViewProps {
  title?: string;
  root: JsonValue;
}

interface TreeNodeProps {
  label: string;
  path: string;
  value: JsonValue;
  depth: number;
  searchQuery: string;
  forceExpandState: "none" | "all" | "collapse";
  onCopy: (text: string) => void;
}

function isExpandable(val: JsonValue): val is JsonValue[] | Record<string, JsonValue> {
  return val !== null && typeof val === "object";
}

function matchesSearch(label: string, path: string, val: JsonValue, query: string): boolean {
  if (!query) return false;
  const q = query.toLowerCase();
  if (label.toLowerCase().includes(q) || path.toLowerCase().includes(q)) return true;
  if (!isExpandable(val)) {
    return String(val).toLowerCase().includes(q);
  }
  return false;
}

function subtreeHasMatch(label: string, path: string, val: JsonValue, query: string): boolean {
  if (!query) return false;
  if (matchesSearch(label, path, val, query)) return true;
  if (Array.isArray(val)) {
    return val.some((item, i) => subtreeHasMatch(String(i), `${path}[${i}]`, item, query));
  }
  if (val && typeof val === "object") {
    return Object.entries(val).some(([k, v]) =>
      subtreeHasMatch(k, `${path}.${k}`, v, query),
    );
  }
  return false;
}

const TreeNode: React.FC<TreeNodeProps> = ({
  label,
  path,
  value,
  depth,
  searchQuery,
  forceExpandState,
  onCopy,
}) => {
  const { t } = useI18n();
  const [localExpanded, setLocalExpanded] = useState(depth < 2);
  const expandable = isExpandable(value);
  const directMatch = matchesSearch(label, path, value, searchQuery);
  const childMatch = useMemo(
    () => (searchQuery && expandable ? subtreeHasMatch(label, path, value, searchQuery) : false),
    [label, path, value, searchQuery, expandable],
  );

  const expanded =
    forceExpandState === "all"
      ? true
      : forceExpandState === "collapse"
        ? depth === 0
        : searchQuery
          ? childMatch || localExpanded
          : localExpanded;

  const entries: Array<[string, string, JsonValue]> = useMemo(() => {
    if (!expandable) return [];
    if (Array.isArray(value)) {
      return value.map((item, i) => [String(i), `${path}[${i}]`, item]);
    }
    return Object.entries(value).map(([k, v]) => [k, `${path}.${k}`, v]);
  }, [expandable, value, path]);

  const summary = Array.isArray(value)
    ? `[${value.length}]`
    : expandable
      ? `{${Object.keys(value).length}}`
      : typeof value === "string"
        ? `"${value}"`
        : String(value);

  const valColor =
    value === null
      ? "var(--text-muted)"
      : typeof value === "string"
        ? "var(--ok)"
        : typeof value === "number"
          ? "var(--warn)"
          : typeof value === "boolean"
            ? "var(--info)"
            : "var(--text-secondary)";

  return (
    <div>
      <div
        className={`ir-tree-row${directMatch ? " match" : ""}`}
        style={{ paddingLeft: depth * 14 + 4 }}
      >
        {expandable ? (
          <button
            type="button"
            className="btn btn-ghost btn-xs"
            style={{ padding: 1 }}
            onClick={() => setLocalExpanded((prev) => !prev)}
            aria-label={expanded ? t("ir.tree.collapseNode") : t("ir.tree.expandNode")}
          >
            {expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
          </button>
        ) : (
          <span style={{ width: 16, display: "inline-block" }} />
        )}

        <span style={{ color: "var(--accent)", fontWeight: 500 }}>{label}:</span>
        <span
          style={{
            color: valColor,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
            flex: 1,
          }}
        >
          {summary}
        </span>

        <button
          type="button"
          className="btn btn-ghost btn-xs"
          title={t("ir.tree.copyPathTitle", { path })}
          onClick={() => onCopy(path)}
        >
          {t("ir.tree.pathBtn")}
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-xs"
          title={t("ir.tree.copyValueTitle")}
          onClick={() =>
            onCopy(typeof value === "string" ? value : JSON.stringify(value, null, 2))
          }
        >
          <Copy size={11} />
        </button>
      </div>

      {expandable &&
        expanded &&
        entries.map(([k, childPath, childVal]) => (
          <TreeNode
            key={childPath}
            label={k}
            path={childPath}
            value={childVal}
            depth={depth + 1}
            searchQuery={searchQuery}
            forceExpandState={forceExpandState}
            onCopy={onCopy}
          />
        ))}
    </div>
  );
};

export const TreeJsonView: React.FC<TreeJsonViewProps> = ({ title, root }) => {
  const { t } = useI18n();
  const [search, setSearch] = useState("");
  const [expandMode, setExpandMode] = useState<"none" | "all" | "collapse">("none");
  const [copiedNote, setCopiedNote] = useState<string | null>(null);

  const handleCopy = (text: string) => {
    void navigator.clipboard?.writeText(text).catch(() => {});
    setCopiedNote(t("common.copied"));
    setTimeout(() => setCopiedNote(null), 1200);
  };

  return (
    <div className="ir-container" data-testid="ir-tree-json">
      <div className="ir-toolbar">
        <div className="ir-toolbar-group">
          <Braces size={14} />
          <span style={{ fontWeight: 600 }}>{title || t("ir.tree.defaultTitle")}</span>
          {copiedNote && <span className="badge badge-ok">{copiedNote}</span>}
        </div>
        <div className="ir-toolbar-group">
          <div style={{ position: "relative", width: 170 }}>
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
              style={{ paddingLeft: 25 }}
              placeholder={t("ir.tree.searchPlaceholder")}
              value={search}
              onChange={(e) => {
                setSearch(e.target.value);
                setExpandMode("none");
              }}
            />
          </div>
          <button
            type="button"
            className="btn btn-xs"
            onClick={() => setExpandMode("all")}
          >
            {t("ir.tree.expandAll")}
          </button>
          <button
            type="button"
            className="btn btn-xs"
            onClick={() => setExpandMode("collapse")}
          >
            {t("ir.tree.collapse")}
          </button>
        </div>
      </div>

      <div className="ir-tree-body">
        <TreeNode
          label="$"
          path="$"
          value={root}
          depth={0}
          searchQuery={search}
          forceExpandState={expandMode}
          onCopy={handleCopy}
        />
      </div>
    </div>
  );
};
