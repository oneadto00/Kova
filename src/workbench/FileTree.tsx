import React, { useCallback, useEffect, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Eye,
  EyeOff,
  File,
  FileCode,
  FileJson,
  FileText,
  Folder,
  FolderOpen,
  Image,
  Loader2,
  RefreshCw,
  Search,
  X,
} from "lucide-react";
import * as api from "../api/kova";
import type { FileEntry } from "../types/kova";

interface FileTreeProps {
  projectId: string;
  fsTick: number;
  selectedPath?: string | null;
  onSelectFile: (entry: FileEntry) => void;
  onNotify: (kind: "ok" | "error", text: string) => void;
}

function getFileIcon(name: string) {
  const ext = name.includes(".") ? name.split(".").pop()?.toLowerCase() ?? "" : "";
  if (["json", "jsonc", "yaml", "yml", "toml"].includes(ext)) {
    return <FileJson size={14} className="tree-file-icon json" />;
  }
  if (["md", "markdown", "txt", "docx", "pdf", "rtf", "rst"].includes(ext)) {
    return <FileText size={14} className="tree-file-icon doc" />;
  }
  if (["png", "jpg", "jpeg", "svg", "webp", "gif", "ico"].includes(ext)) {
    return <Image size={14} className="tree-file-icon img" />;
  }
  if (
    ["rs", "ts", "tsx", "js", "jsx", "py", "go", "c", "h", "cpp", "hpp", "java", "css", "html", "sh"].includes(
      ext
    )
  ) {
    return <FileCode size={14} className="tree-file-icon code" />;
  }
  return <File size={14} className="tree-file-icon" />;
}

export const FileTree: React.FC<FileTreeProps> = ({
  projectId,
  fsTick,
  selectedPath,
  onSelectFile,
  onNotify,
}) => {
  const [includeHidden, setIncludeHidden] = useState(false);
  const [filterText, setFilterText] = useState("");
  const [childrenMap, setChildrenMap] = useState<Record<string, FileEntry[]>>({});
  const [expandedDirs, setExpandedDirs] = useState<Set<string>>(() => new Set());
  const [loadingDirs, setLoadingDirs] = useState<Set<string>>(() => new Set());

  const loadDir = useCallback(
    async (relPath: string, hiddenFlag: boolean) => {
      setLoadingDirs((prev) => new Set(prev).add(relPath));
      try {
        const list = await api.listProjectDir(projectId, relPath, hiddenFlag);
        setChildrenMap((prev) => ({ ...prev, [relPath]: list }));
      } catch (err) {
        onNotify("error", api.parseError(err));
      } finally {
        setLoadingDirs((prev) => {
          const next = new Set(prev);
          next.delete(relPath);
          return next;
        });
      }
    },
    [projectId, onNotify]
  );

  // Reset tree when switching projects
  useEffect(() => {
    setChildrenMap({});
    setExpandedDirs(new Set());
    loadDir(".", includeHidden);
  }, [projectId, includeHidden, loadDir]);

  // Refresh root and currently expanded dirs on filesystem changes
  useEffect(() => {
    if (fsTick <= 0) return;
    loadDir(".", includeHidden);
    expandedDirs.forEach((dir) => {
      loadDir(dir, includeHidden);
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fsTick]);

  const toggleDir = async (entry: FileEntry) => {
    const key = entry.relativePath;
    if (expandedDirs.has(key)) {
      setExpandedDirs((prev) => {
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
      return;
    }
    setExpandedDirs((prev) => new Set(prev).add(key));
    if (!childrenMap[key]) {
      await loadDir(key, includeHidden);
    }
  };

  const query = filterText.trim().toLowerCase();

  const renderNodes = (relPath: string, depth: number): React.ReactNode => {
    const entries = childrenMap[relPath] ?? [];
    const filtered = query
      ? entries.filter(
          (e) => e.isDir || e.name.toLowerCase().includes(query) || e.relativePath.toLowerCase().includes(query)
        )
      : entries;

    if (depth === 0 && filtered.length === 0 && !loadingDirs.has(".")) {
      return <div className="sidebar-empty-hint">{query ? "无匹配文件" : "空目录"}</div>;
    }

    return filtered.map((entry) => {
      const isExpanded = expandedDirs.has(entry.relativePath);
      const isLoading = loadingDirs.has(entry.relativePath);
      const isSelected = selectedPath === entry.relativePath;

      return (
        <React.Fragment key={entry.relativePath}>
          <button
            className={`tree-row ${isSelected ? "selected" : ""}`}
            style={{ paddingLeft: `${10 + depth * 14}px` }}
            title={entry.relativePath}
            onClick={() => {
              if (entry.isDir) {
                toggleDir(entry);
              } else {
                onSelectFile(entry);
              }
            }}
          >
            <span className="tree-chevron">
              {entry.isDir ? (
                isLoading ? (
                  <Loader2 size={12} className="spin" />
                ) : isExpanded ? (
                  <ChevronDown size={12} />
                ) : (
                  <ChevronRight size={12} />
                )
              ) : null}
            </span>
            {entry.isDir ? (
              isExpanded ? (
                <FolderOpen size={14} className="tree-folder-icon" />
              ) : (
                <Folder size={14} className="tree-folder-icon" />
              )
            ) : (
              getFileIcon(entry.name)
            )}
            <span className="tree-label truncate">{entry.name}</span>
          </button>

          {entry.isDir && isExpanded && renderNodes(entry.relativePath, depth + 1)}
        </React.Fragment>
      );
    });
  };

  return (
    <div className="file-tree-panel">
      <div className="sidebar-toolbar">
        <div className="sidebar-search">
          <Search size={12} className="text-muted" />
          <input
            type="text"
            value={filterText}
            onChange={(e) => setFilterText(e.target.value)}
            placeholder="过滤已展开文件..."
          />
          {filterText && (
            <button className="icon-btn xs" onClick={() => setFilterText("")}>
              <X size={11} />
            </button>
          )}
        </div>
        <button
          className={`icon-btn xs ${includeHidden ? "active-toggle" : ""}`}
          onClick={() => setIncludeHidden((v) => !v)}
          title={includeHidden ? "隐藏点文件" : "显示隐藏文件"}
        >
          {includeHidden ? <Eye size={13} /> : <EyeOff size={13} />}
        </button>
        <button
          className="icon-btn xs"
          onClick={() => {
            loadDir(".", includeHidden);
            expandedDirs.forEach((d) => loadDir(d, includeHidden));
          }}
          title="刷新目录树"
        >
          <RefreshCw size={12} />
        </button>
      </div>

      <div className="file-tree-scroll">{renderNodes(".", 0)}</div>
    </div>
  );
};
