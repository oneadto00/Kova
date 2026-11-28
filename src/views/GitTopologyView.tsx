import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDownToLine,
  ArrowUpFromLine,
  Check,
  Cloud,
  Copy,
  Eye,
  GitBranch,
  GitCommitHorizontal,
  GitCompare,
  Link2,
  Loader2,
  Minus,
  PanelRightClose,
  PanelRightOpen,
  Plus,
  RefreshCw,
  Sparkles,
  Tag,
  Undo2,
  X,
} from "lucide-react";
import * as api from "../api/kova";
import { DiffViewer } from "../components/DiffViewer";
import { GitCommandDock } from "../components/GitCommandDock";
import { SplitPane } from "../workbench/SplitPane";
import type {
  ActionResult,
  DiffResponse,
  GitCommitDetail,
  GitFileChange,
  GitFileDiff,
  GitTopologyData,
} from "../types/kova";
import { computePseudo3DGitLayout } from "../utils/gitGraphLayout";

const RICH_DIFF_EXTS = new Set([
  "docx", "odt", "epub", "rtf", "doc",
  "xlsx", "xls", "ods", "pptx", "ppt",
  "pdf", "json", "yaml", "yml", "toml", "csv", "tsv", "md", "markdown",
]);

function isRichDocOrStructured(filePath: string, binary?: boolean): boolean {
  if (binary) return true;
  const ext = filePath.includes(".") ? filePath.split(".").pop()?.toLowerCase() ?? "" : "";
  return RICH_DIFF_EXTS.has(ext);
}

interface GitTopologyViewProps {
  projectId: string;
  projectName: string;
  fsTick: number;
  onNotify: (kind: "ok" | "error", text: string) => void;
  onTopologyMeta?: (meta: { isRepo: boolean; changeCount: number; branch: string | null }) => void;
  onOpenFullDiff?: (relPath: string, baseRev: string, targetRev: string) => void;
  onOpenPreview?: (relPath: string) => void;
}

function shortTitle(subject: string, maxLen = 22): string {
  const s = subject.trim();
  return s.length > maxLen ? `${s.slice(0, maxLen)}…` : s;
}

function buildTubularPath(x1: number, y1: number, x2: number, y2: number): string {
  if (Math.abs(x1 - x2) < 1) {
    return `M ${x1} ${y1} L ${x2} ${y2}`;
  }
  const dy = y2 - y1;
  const c1y = y1 + dy * 0.45;
  const c2y = y2 - dy * 0.45;
  return `M ${x1} ${y1} C ${x1} ${c1y}, ${x2} ${c2y}, ${x2} ${y2}`;
}

export const GitTopologyView: React.FC<GitTopologyViewProps> = ({
  projectId,
  projectName,
  fsTick,
  onNotify,
  onTopologyMeta,
  onOpenFullDiff,
  onOpenPreview,
}) => {
  const [data, setData] = useState<GitTopologyData | null>(null);
  const [loading, setLoading] = useState(true);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [branchFilter, setBranchFilter] = useState<string>("__all__");

  // Only opens detailed node sheet when user explicitly clicks a node!
  const [selectedNode, setSelectedNode] = useState<string | null>(null);
  const [commitDetail, setCommitDetail] = useState<GitCommitDetail | null>(null);
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [expandedDiffFile, setExpandedDiffFile] = useState<string | null>(null);
  const [richCommitDiff, setRichCommitDiff] = useState<DiffResponse | null>(null);

  // Working tree state when user clicks the 3D working-tree node
  const [selectedChange, setSelectedChange] = useState<GitFileChange | null>(null);
  const [fileDiff, setFileDiff] = useState<GitFileDiff | null>(null);
  const [richWorkingDiff, setRichWorkingDiff] = useState<DiffResponse | null>(null);
  const [quickCommitMsg, setQuickCommitMsg] = useState("");

  // Init / Unborn repo state
  const [initBranch, setInitBranch] = useState("main");
  const [initRemoteUrl, setInitRemoteUrl] = useState("");
  const [initCommit, setInitCommit] = useState(true);
  const [unbornCommitMsg, setUnbornCommitMsg] = useState("");
  const [unbornRemoteName, setUnbornRemoteName] = useState("origin");
  const [unbornRemoteUrl, setUnbornRemoteUrl] = useState("");

  // Dynamic responsive sizing for VS Code workbench SplitPane & ResizeObserver
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [dockWidth, setDockWidth] = useState(336);
  const [dockVisible, setDockVisible] = useState(true);
  const [containerWidth, setContainerWidth] = useState(960);

  useEffect(() => {
    const el = containerRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const w = Math.round(entry.contentRect.width);
        if (w > 0) setContainerWidth(w);
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const loadTopology = useCallback(
    async (silent = false) => {
      if (!silent) setLoading(true);
      try {
        const res = await api.queryModule<GitTopologyData>(projectId, "kova-git", "topology", {
          limit: 180,
          branchFilter,
        });
        setData(res);
        onTopologyMeta?.({
          isRepo: res.isRepo,
          changeCount: res.changes.totalCount,
          branch: res.headBranch,
        });
        setSelectedNode((prev) => {
          if (prev === "working-tree" && res.changes.totalCount === 0) return null;
          if (prev && prev !== "working-tree" && !res.commits.some((c) => c.hash === prev)) {
            return null;
          }
          return prev;
        });
      } catch (err) {
        onNotify("error", api.parseError(err));
      } finally {
        setLoading(false);
      }
    },
    [projectId, branchFilter, onNotify, onTopologyMeta]
  );

  useEffect(() => {
    loadTopology(false);
  }, [loadTopology]);

  useEffect(() => {
    if (fsTick > 0) loadTopology(true);
  }, [fsTick, loadTopology]);

  // Fetch commit details ONLY when a specific commit node is clicked
  useEffect(() => {
    if (!selectedNode || selectedNode === "working-tree" || !data?.hasCommits) {
      setCommitDetail(null);
      setExpandedDiffFile(null);
      return;
    }
    let cancelled = false;
    setLoadingDetail(true);
    setExpandedDiffFile(null);
    api
      .queryModule<GitCommitDetail>(projectId, "kova-git", "commitDetail", { hash: selectedNode })
      .then((detail) => {
        if (!cancelled) setCommitDetail(detail);
      })
      .catch(() => {
        if (!cancelled) setCommitDetail(null);
      })
      .finally(() => {
        if (!cancelled) setLoadingDetail(false);
      });
    return () => {
      cancelled = true;
    };
  }, [projectId, selectedNode, data?.hasCommits]);

  // Fetch diff for clicked working-tree file (auto-upgrades binary/Office/structured docs via kernel diffGitFile)
  useEffect(() => {
    if (selectedNode !== "working-tree" || !selectedChange) {
      setFileDiff(null);
      setRichWorkingDiff(null);
      return;
    }
    let cancelled = false;
    setRichWorkingDiff(null);

    if (isRichDocOrStructured(selectedChange.path, selectedChange.binary)) {
      const baseRev = selectedChange.kind === "untracked" ? "__EMPTY__" : "HEAD";
      const targetRev = selectedChange.kind === "staged" ? ":0" : "__WORKING__";
      api
        .diffGitFile(projectId, selectedChange.path, baseRev, targetRev)
        .then((res) => {
          if (!cancelled) {
            setRichWorkingDiff(res);
            setFileDiff({
              path: selectedChange.path,
              diff: res.unifiedDiff,
              isUntracked: selectedChange.kind === "untracked",
            });
          }
        })
        .catch(() => {
          if (!cancelled) setRichWorkingDiff(null);
        });
    } else {
      api
        .queryModule<GitFileDiff>(projectId, "kova-git", "diff", {
          path: selectedChange.path,
          staged: selectedChange.kind === "staged",
          kind: selectedChange.kind,
        })
        .then((d) => {
          if (!cancelled) setFileDiff(d);
        })
        .catch(() => {
          if (!cancelled) setFileDiff(null);
        });
    }
    return () => {
      cancelled = true;
    };
  }, [projectId, selectedNode, selectedChange]);

  const executeGit = async (
    actionId: string,
    inputs: Record<string, unknown> = {},
    confirmText?: string
  ): Promise<ActionResult | null> => {
    if (confirmText && !window.confirm(confirmText)) return null;
    setBusyAction(actionId);
    try {
      const res = await api.invokeModuleAction(projectId, "kova-git", actionId, inputs);
      if (res.ok) {
        if (res.summary) onNotify("ok", res.summary);
        await loadTopology(true);
      } else {
        onNotify("error", res.summary || res.stderr || "Git 操作失败");
      }
      return res;
    } catch (err) {
      onNotify("error", api.parseError(err));
      return null;
    } finally {
      setBusyAction(null);
    }
  };

  const layout = useMemo(() => {
    if (!data) {
      return computePseudo3DGitLayout([], [], null, false);
    }
    return computePseudo3DGitLayout(
      data.commits,
      data.mainlineHashes ?? [],
      data.headOid,
      data.changes.totalCount > 0
    );
  }, [data]);

  const selectedCommitObj = useMemo(() => {
    if (!data || !selectedNode || selectedNode === "working-tree") return null;
    return data.commits.find((c) => c.hash === selectedNode) ?? null;
  }, [data, selectedNode]);

  if (loading && !data) {
    return (
      <div className="center-loading">
        <Loader2 size={20} className="spin" />
        <span>正在构建 Git 拓扑...</span>
      </div>
    );
  }

  if (!data) return null;

  // ---- STATE A: Not a Git Repository ----
  if (!data.isRepo) {
    return (
      <div className="git-empty-wrap">
        <div className="git-init-card">
          <div className="git-init-icon">
            <GitBranch size={26} />
          </div>
          <h2>初始化 Git 仓库</h2>
          <p className="text-muted">
            为 <strong>{projectName}</strong> 创建本地仓库并可选链接云端地址。
          </p>

          <form
            className="git-init-form"
            onSubmit={async (e) => {
              e.preventDefault();
              await executeGit("initRepo", {
                defaultBranch: initBranch.trim() || "main",
                remoteName: "origin",
                remoteUrl: initRemoteUrl.trim(),
                initialCommit: initCommit,
                commitMessage: "Initial commit",
              });
            }}
          >
            <div className="field">
              <label>主干分支名称</label>
              <input
                type="text"
                value={initBranch}
                onChange={(e) => setInitBranch(e.target.value)}
                placeholder="main"
              />
            </div>

            <div className="field">
              <label>链接云端仓库（可选）</label>
              <input
                type="text"
                value={initRemoteUrl}
                onChange={(e) => setInitRemoteUrl(e.target.value)}
                placeholder="https://github.com/user/repo.git 或 git@github.com:user/repo.git"
                className="mono"
              />
            </div>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={initCommit}
                onChange={(e) => setInitCommit(e.target.checked)}
              />
              <span>自动创建首个提交节点</span>
            </label>

            <button type="submit" className="btn-primary btn-lg" disabled={busyAction !== null}>
              {busyAction === "initRepo" ? <Loader2 size={15} className="spin" /> : <Sparkles size={15} />}
              初始化仓库
            </button>
          </form>
        </div>
      </div>
    );
  }

  // ---- STATE B: Unborn Repository (Initialized, 0 Commits) ----
  if (!data.hasCommits) {
    return (
      <div className="git-empty-wrap">
        <div className="git-unborn-grid">
          <div className="card-surface">
            <div className="card-title-row">
              <GitCommitHorizontal size={18} className="text-accent" />
              <h3>创建首个提交节点</h3>
            </div>
            <p className="text-muted">
              当前分支 <code className="pill-code">{data.headBranch || "main"}</code> 尚无提交，待提交{" "}
              <strong>{data.changes.totalCount}</strong> 项文件。
            </p>
            <form
              className="stack-md"
              onSubmit={async (e) => {
                e.preventDefault();
                const res = await executeGit("commit", {
                  message: unbornCommitMsg.trim() || "Initial commit",
                  stageAllFirst: true,
                });
                if (res?.ok) setUnbornCommitMsg("");
              }}
            >
              <input
                type="text"
                value={unbornCommitMsg}
                onChange={(e) => setUnbornCommitMsg(e.target.value)}
                placeholder="Initial commit"
              />
              <button type="submit" className="btn-primary" disabled={busyAction !== null}>
                {busyAction === "commit" ? <Loader2 size={14} className="spin" /> : <Check size={14} />}
                暂存全部并创建首个节点
              </button>
            </form>
          </div>

          <div className="card-surface">
            <div className="card-title-row">
              <Cloud size={18} className="text-purple" />
              <h3>链接云端仓库</h3>
            </div>
            {data.remotes.length > 0 && (
              <div className="remote-list-compact">
                {data.remotes.map((r) => (
                  <div key={r.name} className="remote-item-row">
                    <span className="pill-code">{r.name}</span>
                    <span className="mono text-muted truncate flex-1" style={{ fontSize: 12 }}>
                      {r.fetchUrl}
                    </span>
                    <button
                      className="btn-ghost btn-xs"
                      onClick={() => executeGit("fetch", { remote: r.name })}
                    >
                      Fetch
                    </button>
                  </div>
                ))}
              </div>
            )}
            <form
              className="stack-sm"
              onSubmit={async (e) => {
                e.preventDefault();
                const res = await executeGit("addRemote", {
                  name: unbornRemoteName.trim() || "origin",
                  url: unbornRemoteUrl.trim(),
                });
                if (res?.ok) setUnbornRemoteUrl("");
              }}
            >
              <div className="input-row">
                <input
                  type="text"
                  style={{ width: 92, flex: "none" }}
                  value={unbornRemoteName}
                  onChange={(e) => setUnbornRemoteName(e.target.value)}
                  placeholder="origin"
                />
                <input
                  type="text"
                  value={unbornRemoteUrl}
                  onChange={(e) => setUnbornRemoteUrl(e.target.value)}
                  placeholder="https://github.com/user/repo.git"
                  className="mono"
                />
              </div>
              <button
                type="submit"
                className="btn-secondary"
                disabled={busyAction !== null || !unbornRemoteUrl.trim()}
              >
                <Link2 size={14} /> 保存云端链接
              </button>
            </form>
          </div>
        </div>
      </div>
    );
  }

  // ---- STATE C: Left Pseudo-3D Topology Graph + Right All-Git Command Dock ----
  const localBranches = data.branches.filter((b) => !b.isRemote);
  const hasRemote = data.remotes.length > 0;
  const allWorkingChanges: GitFileChange[] = [
    ...data.changes.conflicted,
    ...data.changes.staged,
    ...data.changes.unstaged,
    ...data.changes.untracked,
  ];

  const handleToggleCommitFileDiff = async (filePath: string, isBinary = false) => {
    if (expandedDiffFile === filePath) {
      setExpandedDiffFile(null);
      setRichCommitDiff(null);
      return;
    }
    setExpandedDiffFile(filePath);
    setRichCommitDiff(null);
    if (!selectedNode || selectedNode === "working-tree") return;
    try {
      if (isRichDocOrStructured(filePath, isBinary)) {
        const parentRev = commitDetail?.parents?.[0] || "__EMPTY__";
        const rich = await api.diffGitFile(projectId, filePath, parentRev, selectedNode);
        setRichCommitDiff(rich);
      }
      const detail = await api.queryModule<GitCommitDetail>(projectId, "kova-git", "commitDetail", {
        hash: selectedNode,
        filePath,
      });
      setCommitDetail(detail);
    } catch {
      // ignore
    }
  };

  return (
    <div ref={containerRef} className="git-workbench">
      {/* Minimal Top Bar */}
      <div className="git-toolbar">
        <div className="git-toolbar-left">
          <div className="branch-pill-static">
            <GitBranch size={13} />
            <span>{data.detached ? "游离 HEAD" : data.headBranch}</span>
          </div>

          <select
            className="select-sm"
            value={branchFilter}
            onChange={(e) => setBranchFilter(e.target.value)}
            title="拓扑范围"
          >
            <option value="__all__">全部拓扑</option>
            {localBranches.map((b) => (
              <option key={b.fullName} value={b.name}>
                仅 {b.name}
              </option>
            ))}
          </select>

          {data.changes.totalCount > 0 && (
            <button
              className={`agent-stat-pill ${selectedNode === "working-tree" ? "active" : ""}`}
              onClick={() =>
                setSelectedNode((prev) => (prev === "working-tree" ? null : "working-tree"))
              }
            >
              <span>工作区 {data.changes.totalCount} 文件</span>
              <span className="stat-add">+{data.changes.totalAdditions}</span>
              <span className="stat-del">-{data.changes.totalDeletions}</span>
            </button>
          )}
        </div>

        <div className="git-toolbar-right">
          <button
            className="btn-secondary btn-sm"
            onClick={() => executeGit("fetch")}
            disabled={busyAction !== null || !hasRemote}
          >
            {busyAction === "fetch" ? <Loader2 size={13} className="spin" /> : <RefreshCw size={13} />}
            Fetch
          </button>
          <button
            className="btn-secondary btn-sm"
            onClick={() => executeGit("pull")}
            disabled={busyAction !== null || !hasRemote}
          >
            {busyAction === "pull" ? <Loader2 size={13} className="spin" /> : <ArrowDownToLine size={13} />}
            Pull
            {data.behind > 0 && <span className="badge-num warn">↓{data.behind}</span>}
          </button>
          <button
            className="btn-primary btn-sm"
            onClick={() => executeGit("push", { setUpstream: !data.upstream })}
            disabled={busyAction !== null || !hasRemote}
          >
            {busyAction === "push" ? <Loader2 size={13} className="spin" /> : <ArrowUpFromLine size={13} />}
            Push
            {data.ahead > 0 && <span className="badge-num light">↑{data.ahead}</span>}
          </button>
          <button
            className="icon-btn"
            onClick={() => setDockVisible((v) => !v)}
            title={dockVisible ? "收起 Git 命令面板" : "展开 Git 命令面板"}
          >
            {dockVisible ? <PanelRightClose size={14} /> : <PanelRightOpen size={14} />}
          </button>
        </div>
      </div>

      {/* Main Two-Column Workspace: Resizable SplitPane (Pseudo-3D Topology + Git Command Dock) */}
      <SplitPane
        direction="horizontal"
        mode="second-px"
        size={Math.min(dockWidth, Math.max(240, Math.floor(containerWidth * 0.55)))}
        defaultSize={336}
        minSize={240}
        maxSize={520}
        maxFraction={0.55}
        secondHidden={!dockVisible}
        onSizeChange={setDockWidth}
        className="git-studio-split-pane"
        first={
        <div className="git-canvas-column">
          {/* Pseudo-3D SVG Topology Stage */}
          <div className="topo3d-stage" onClick={() => setSelectedNode(null)}>
            <svg
              width={layout.width}
              height={layout.height}
              className="topo3d-svg"
              viewBox={`0 0 ${layout.width} ${layout.height}`}
            >
              <defs>
                <filter id="node-shadow-3d" x="-40%" y="-40%" width="180%" height="200%">
                  <feDropShadow dx="0" dy="7" stdDeviation="4.5" floodColor="#000000" floodOpacity="0.22" />
                </filter>
                <filter id="edge-shadow-3d" x="-20%" y="-10%" width="140%" height="130%">
                  <feDropShadow dx="0" dy="5" stdDeviation="3" floodColor="#000000" floodOpacity="0.16" />
                </filter>
              </defs>

              {/* Center Mainline Subtle Axis Guide */}
              <line
                x1={layout.centerX}
                y1={20}
                x2={layout.centerX}
                y2={layout.height - 20}
                stroke="var(--border)"
                strokeWidth={1}
                strokeDasharray="4 6"
              />

              {/* 1. Pseudo-3D Tubular Edges */}
              <g filter="url(#edge-shadow-3d)">
                {layout.edges.map((edge) => {
                  const d = buildTubularPath(edge.fromX, edge.fromY, edge.toX, edge.toY);
                  const w = edge.isMainline ? 6 : 4.5;
                  return (
                    <g key={edge.id}>
                      {/* Lower 3D extruded bevel */}
                      <path
                        d={d}
                        transform="translate(0, 3)"
                        fill="none"
                        stroke={edge.palette.side}
                        strokeWidth={w}
                        strokeLinecap="round"
                      />
                      {/* Main glossy tube */}
                      <path
                        d={d}
                        fill="none"
                        stroke={edge.palette.top}
                        strokeWidth={w}
                        strokeLinecap="round"
                      />
                      {/* Top specular highlight */}
                      <path
                        d={d}
                        transform="translate(0, -1)"
                        fill="none"
                        stroke="#ffffff"
                        strokeOpacity={0.34}
                        strokeWidth={1.3}
                        strokeLinecap="round"
                      />
                    </g>
                  );
                })}
              </g>

              {/* Working Tree Dashed 3D Connector */}
              {layout.workingNode && (
                <line
                  x1={layout.workingNode.x}
                  y1={layout.workingNode.y + 10}
                  x2={layout.workingNode.headX}
                  y2={layout.workingNode.headY - 12}
                  stroke={layout.workingNode.palette.top}
                  strokeWidth={3.5}
                  strokeDasharray="5 5"
                  strokeLinecap="round"
                />
              )}

              {/* 2. Floating 3D Working Tree Node */}
              {layout.workingNode && (() => {
                const wn = layout.workingNode;
                const isSel = selectedNode === "working-tree";
                return (
                  <g
                    className={`node3d-group ${isSel ? "selected" : ""}`}
                    transform={`translate(${wn.x}, ${wn.y})`}
                    onClick={(e) => {
                      e.stopPropagation();
                      setSelectedNode("working-tree");
                    }}
                  >
                    {isSel && (
                      <ellipse cx={0} cy={2} rx={22} ry={14} fill={wn.palette.glow} />
                    )}
                    <g filter="url(#node-shadow-3d)">
                      <ellipse cx={0} cy={6} rx={14} ry={8.5} fill={wn.palette.side} />
                      <rect x={-14} y={0} width={28} height={6} fill={wn.palette.side} />
                      <ellipse cx={0} cy={0} rx={14} ry={8.5} fill={wn.palette.top} />
                      <ellipse cx={-3} cy={-2} rx={7} ry={3.4} fill={wn.palette.topLight} fillOpacity={0.75} />
                    </g>
                    <g transform="translate(22, -10)">
                      <foreignObject width={155} height={24} style={{ overflow: "visible" }}>
                        <div className="node3d-label right">
                          <span className="ref-badge working">工作区</span>
                          <span className="stat-add mono">+{data.changes.totalAdditions}</span>
                          <span className="stat-del mono">-{data.changes.totalDeletions}</span>
                        </div>
                      </foreignObject>
                    </g>
                  </g>
                );
              })()}

              {/* 3. Pseudo-3D Extruded Commit Nodes (Minimal Outer View: NO author, NO time, NO hash) */}
              {layout.nodes.map((node) => {
                const isSel = selectedNode === node.commit.hash;
                const rx = node.isMainline ? 15 : 13;
                const ry = node.isMainline ? 9.5 : 8;
                const depth = node.isMainline ? 7 : 6;
                const labelSide = node.lane < 0 ? "left" : "right";
                const labelX = labelSide === "left" ? -168 : rx + 12;

                return (
                  <g
                    key={node.commit.hash}
                    className={`node3d-group ${isSel ? "selected" : ""} ${node.isHead ? "is-head" : ""}`}
                    transform={`translate(${node.x}, ${node.y})`}
                    onClick={(e) => {
                      e.stopPropagation();
                      setSelectedNode(node.commit.hash);
                    }}
                  >
                    {/* Glowing 3D Halo for HEAD or Selected Node */}
                    {(node.isHead || isSel) && (
                      <ellipse
                        cx={0}
                        cy={depth / 2}
                        rx={rx + 8}
                        ry={ry + 6}
                        fill={node.palette.glow}
                      />
                    )}

                    {/* Extruded 3D Cylinder Body */}
                    <g filter="url(#node-shadow-3d)">
                      <ellipse cx={0} cy={depth} rx={rx} ry={ry} fill={node.palette.side} />
                      <rect x={-rx} y={0} width={rx * 2} height={depth} fill={node.palette.side} />
                      <ellipse
                        cx={0}
                        cy={0}
                        rx={rx}
                        ry={ry}
                        fill={node.palette.top}
                        stroke={isSel ? "#ffffff" : "rgba(255,255,255,0.45)"}
                        strokeWidth={isSel ? 2 : 1}
                      />
                      {/* Glossy Top Specular Cap */}
                      <ellipse
                        cx={-rx * 0.22}
                        cy={-ry * 0.22}
                        rx={rx * 0.45}
                        ry={ry * 0.36}
                        fill={node.palette.topLight}
                        fillOpacity={0.78}
                      />
                    </g>

                    {/* Minimal Outer Label: Only Ref Badges + Short Title (No author/time/hash) */}
                    <foreignObject
                      x={labelX}
                      y={-15}
                      width={154}
                      height={36}
                      style={{ overflow: "visible", pointerEvents: "none" }}
                    >
                      <div className={`node3d-label ${labelSide}`}>
                        {node.commit.refs.length > 0 && (
                          <div className="node3d-refs">
                            {node.commit.refs.slice(0, 2).map((ref, idx) => (
                              <span
                                key={`${ref.kind}-${ref.name}-${idx}`}
                                className={`ref-badge ${ref.kind}`}
                              >
                                {ref.kind === "tag" && <Tag size={9} />}
                                {ref.kind === "remote" && <Cloud size={9} />}
                                {ref.name}
                              </span>
                            ))}
                          </div>
                        )}
                        <div className="node3d-title">{shortTitle(node.commit.subject)}</div>
                      </div>
                    </foreignObject>
                  </g>
                );
              })}
            </svg>
          </div>

          {/* Click-in Node Detail Sheet (Author, Time, Hash & AI-Agent "+n -n" Changes Appear Here) */}
          {selectedNode && (
            <div className="node-detail-sheet">
              {selectedNode === "working-tree" ? (
                <>
                  <div className="node-sheet-head">
                    <div className="btn-group">
                      <span className="ref-badge working">工作区</span>
                      <strong>未提交更改</strong>
                      <span className="stat-add mono">+{data.changes.totalAdditions}</span>
                      <span className="stat-del mono">-{data.changes.totalDeletions}</span>
                    </div>
                    <div className="btn-group">
                      <button
                        className="btn-secondary btn-xs"
                        onClick={() => executeGit("stageAll")}
                        disabled={busyAction !== null}
                      >
                        全部暂存
                      </button>
                      <button className="icon-btn xs" onClick={() => setSelectedNode(null)}>
                        <X size={14} />
                      </button>
                    </div>
                  </div>

                  {/* Quick inline commit row */}
                  <form
                    className="sheet-quick-commit"
                    onSubmit={async (e) => {
                      e.preventDefault();
                      if (!quickCommitMsg.trim()) return;
                      const res = await executeGit("commit", {
                        message: quickCommitMsg.trim(),
                        stageAllFirst: data.changes.staged.length === 0,
                      });
                      if (res?.ok) setQuickCommitMsg("");
                    }}
                  >
                    <input
                      type="text"
                      value={quickCommitMsg}
                      onChange={(e) => setQuickCommitMsg(e.target.value)}
                      placeholder="输入提交信息，回车即可提交..."
                    />
                    <button
                      type="submit"
                      className="btn-primary btn-xs"
                      disabled={!quickCommitMsg.trim() || busyAction !== null}
                    >
                      <Check size={12} /> 提交
                    </button>
                  </form>

                  {/* AI-Agent Minimalist File Change List: filename  +n -n */}
                  <div className="agent-diff-list">
                    {allWorkingChanges.map((item) => {
                      const isOpen =
                        selectedChange?.path === item.path && selectedChange?.kind === item.kind;
                      return (
                        <div key={`${item.kind}-${item.path}`} className="agent-diff-block">
                          <div
                            className={`agent-diff-row ${isOpen ? "active" : ""}`}
                            onClick={() => setSelectedChange(isOpen ? null : item)}
                          >
                            <span className="agent-file-name mono truncate" title={item.path}>
                              {item.path}
                            </span>
                            <div className="agent-file-right">
                              {item.binary ? (
                                <span className="text-muted mono" style={{ fontSize: 11 }}>
                                  binary
                                </span>
                              ) : (
                                <span className="agent-numstat mono">
                                  <span className="stat-add">+{item.additions}</span>
                                  <span className="stat-del">-{item.deletions}</span>
                                </span>
                              )}
                              {item.kind === "staged" ? (
                                <button
                                  className="icon-btn xs"
                                  title="取消暂存"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    executeGit("unstage", { paths: [item.path] });
                                  }}
                                >
                                  <Minus size={11} />
                                </button>
                              ) : (
                                <>
                                  <button
                                    className="icon-btn xs"
                                    title="暂存"
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      executeGit("stage", { paths: [item.path] });
                                    }}
                                  >
                                    <Plus size={11} />
                                  </button>
                                  <button
                                    className="icon-btn xs danger"
                                    title="丢弃修改"
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      executeGit(
                                        "discard",
                                        { path: item.path, kind: item.kind },
                                        `确定丢弃 ${item.path} 的修改吗？`
                                      );
                                    }}
                                  >
                                    <Undo2 size={11} />
                                  </button>
                                </>
                              )}
                              {onOpenPreview && (
                                <button
                                  className="icon-btn xs"
                                  title="只读预览文件"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    onOpenPreview(item.path);
                                  }}
                                >
                                  <Eye size={11} />
                                </button>
                              )}
                              {onOpenFullDiff && (
                                <button
                                  className="icon-btn xs"
                                  title="在主标签页打开完整对比"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    const baseRev = item.kind === "untracked" ? "__EMPTY__" : "HEAD";
                                    const targetRev = item.kind === "staged" ? ":0" : "__WORKING__";
                                    onOpenFullDiff(item.path, baseRev, targetRev);
                                  }}
                                >
                                  <GitCompare size={11} />
                                </button>
                              )}
                            </div>
                          </div>
                          {isOpen && (richWorkingDiff || fileDiff) && (
                            <div className="agent-inline-diff">
                              {richWorkingDiff && (
                                <div className="git-rich-diff-bar">
                                  <span className="pill-code">
                                    {richWorkingDiff.mode === "document"
                                      ? "文档内容可读 Diff"
                                      : richWorkingDiff.mode === "structured"
                                        ? "结构化数据 Diff"
                                        : "文档对比"}
                                  </span>
                                  {onOpenFullDiff && (
                                    <button
                                      className="btn-ghost btn-xs"
                                      onClick={() => {
                                        const baseRev = item.kind === "untracked" ? "__EMPTY__" : "HEAD";
                                        const targetRev = item.kind === "staged" ? ":0" : "__WORKING__";
                                        onOpenFullDiff(item.path, baseRev, targetRev);
                                      }}
                                    >
                                      <GitCompare size={11} /> 在主标签页打开完整对比
                                    </button>
                                  )}
                                </div>
                              )}
                              <DiffViewer diff={richWorkingDiff?.unifiedDiff || fileDiff?.diff || ""} />
                            </div>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </>
              ) : loadingDetail ? (
                <div className="center-loading" style={{ padding: 20 }}>
                  <Loader2 size={16} className="spin" />
                </div>
              ) : commitDetail ? (
                <>
                  <div className="node-sheet-head">
                    <div style={{ minWidth: 0 }}>
                      <div className="node-sheet-title truncate">{commitDetail.subject}</div>
                      <div className="node-sheet-meta">
                        <span>{commitDetail.authorName}</span>
                        <span>·</span>
                        <span>{commitDetail.relativeTime}</span>
                        <span>·</span>
                        <button
                          className="hash-copy-btn mono"
                          onClick={() => {
                            navigator.clipboard?.writeText(commitDetail.hash);
                            onNotify("ok", `已复制 ${commitDetail.shortHash}`);
                          }}
                          title="复制完整编号"
                        >
                          {commitDetail.shortHash} <Copy size={10} />
                        </button>
                      </div>
                    </div>
                    <button className="icon-btn xs" onClick={() => setSelectedNode(null)}>
                      <X size={14} />
                    </button>
                  </div>

                  {commitDetail.body && (
                    <pre className="node-sheet-body">{commitDetail.body}</pre>
                  )}

                  {/* AI-Agent Minimalist Commit Changes: filename  +n -n */}
                  <div className="agent-diff-list">
                    {commitDetail.files.map((f) => {
                      const isOpen = expandedDiffFile === f.path;
                      const parentRev = commitDetail.parents[0] || "__EMPTY__";
                      return (
                        <div key={f.path} className="agent-diff-block">
                          <div
                            className={`agent-diff-row ${isOpen ? "active" : ""}`}
                            onClick={() => handleToggleCommitFileDiff(f.path, f.binary)}
                          >
                            <span className="agent-file-name mono truncate" title={f.path}>
                              {f.path}
                            </span>
                            <div className="agent-file-right">
                              {f.binary ? (
                                <span className="text-muted mono" style={{ fontSize: 11 }}>
                                  doc/bin
                                </span>
                              ) : (
                                <span className="agent-numstat mono">
                                  <span className="stat-add">+{f.additions}</span>
                                  <span className="stat-del">-{f.deletions}</span>
                                </span>
                              )}
                              {onOpenFullDiff && (
                                <button
                                  className="icon-btn xs"
                                  title="在主标签页打开完整对比"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    onOpenFullDiff(f.path, parentRev, commitDetail.hash);
                                  }}
                                >
                                  <GitCompare size={11} />
                                </button>
                              )}
                            </div>
                          </div>
                          {isOpen && (richCommitDiff || commitDetail.selectedFile === f.path) && (
                            <div className="agent-inline-diff">
                              {richCommitDiff && (
                                <div className="git-rich-diff-bar">
                                  <span className="pill-code">
                                    {richCommitDiff.mode === "document"
                                      ? "文档内容可读 Diff"
                                      : richCommitDiff.mode === "structured"
                                        ? "结构化数据 Diff"
                                        : "文档对比"}
                                  </span>
                                  {onOpenFullDiff && (
                                    <button
                                      className="btn-ghost btn-xs"
                                      onClick={() =>
                                        onOpenFullDiff(f.path, parentRev, commitDetail.hash)
                                      }
                                    >
                                      <GitCompare size={11} /> 在主标签页打开完整对比
                                    </button>
                                  )}
                                </div>
                              )}
                              <DiffViewer diff={richCommitDiff?.unifiedDiff || commitDetail.diff} />
                            </div>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </>
              ) : null}
            </div>
          )}
        </div>
        }
        second={
        <GitCommandDock
          topology={data}
          selectedCommit={selectedCommitObj}
          busyAction={busyAction}
          onExecute={executeGit}
          onClearSelectedNode={() => setSelectedNode(null)}
        />
        }
      />
    </div>
  );
};
