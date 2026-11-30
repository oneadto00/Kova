import React, { useCallback, useEffect, useState } from "react";
import {
  ArrowDownToLine,
  ArrowRightLeft,
  ArrowUpFromLine,
  Eye,
  FileDiff,
  FolderGit2,
  FolderOpen,
  GitBranch,
  GitCommitHorizontal,
  Minus,
  Network,
  Plus,
  RefreshCw,
  Trash2,
  X,
} from "lucide-react";
import { kovaApi, KovaRpcError, nativeBridge } from "../api/daemon";
import { useI18n } from "../i18n";
import { ArtifactListView } from "../render-ir/ArtifactListView";
import { DiffView } from "../render-ir/DiffView";
import { RenderIrView } from "../render-ir/RenderIrView";
import { TopologyGraphView } from "../render-ir/TopologyGraphView";
import { useKovaStore } from "../state/store";
import type {
  GitDiffResp,
  GitStatusResp,
  GitTopologyResp,
  RenderIr,
  ToolchainStatus,
} from "../types/protocol";

export const GitInspectWorkspace: React.FC = () => {
  const {
    activeScope,
    activeWorkspace,
    worktrees,
    artifacts,
    workspaceRevision,
    setActiveScope,
    syncSnapshot,
    waitForApprovalDecision,
    pushToast,
  } = useKovaStore();
  const { t } = useI18n();

  const [gitStatus, setGitStatus] = useState<GitStatusResp | null>(null);
  const [gitTopo, setGitTopo] = useState<GitTopologyResp | null>(null);
  const [gitDiff, setGitDiff] = useState<GitDiffResp | null>(null);
  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  const [leftRev, setLeftRev] = useState("");
  const [rightRev, setRightRev] = useState("");
  const [commitMsg, setCommitMsg] = useState("");
  const [mainTab, setMainTab] = useState<"diff" | "topology">("diff");
  const [busy, setBusy] = useState<string | null>(null);

  const [wtFormOpen, setWtFormOpen] = useState(false);
  const [wtBranch, setWtBranch] = useState("");
  const [wtPath, setWtPath] = useState("");

  const [docsDrawerOpen, setDocsDrawerOpen] = useState(false);
  const [docsTab, setDocsTab] = useState<"preview" | "convert">("preview");
  const [previewPath, setPreviewPath] = useState("");
  const [previewIr, setPreviewIr] = useState<RenderIr | null>(null);
  const [convInput, setConvInput] = useState("");
  const [convOutput, setConvOutput] = useState("");
  const [convFormat, setConvFormat] = useState("md");
  const [convOverwrite, setConvOverwrite] = useState(false);
  const [docToolchains, setDocToolchains] = useState<ToolchainStatus[]>([]);

  const runGitTask = useCallback(
    async <T,>(taskId: string, input: Record<string, unknown> = {}): Promise<T> => {
      try {
        return await kovaApi.moduleRunTask<T>({
          moduleId: "kova-git",
          taskId,
          scope: activeScope,
          input,
        });
      } catch (err) {
        if (err instanceof KovaRpcError && err.isApprovalRequired && err.approvalId) {
          const decision = await waitForApprovalDecision(err.approvalId);
          if (decision !== "approved") {
            throw new Error(t("git.toastApprovalCancelled"));
          }
          return await kovaApi.moduleRunTask<T>({
            moduleId: "kova-git",
            taskId,
            scope: activeScope,
            input,
            approvalId: err.approvalId,
          });
        }
        throw err;
      }
    },
    [activeScope, t, waitForApprovalDecision],
  );

  const refreshGit = useCallback(async () => {
    if (activeScope.kind === "global") {
      setGitStatus(null);
      setGitTopo(null);
      return;
    }
    setBusy("refresh");
    try {
      const [st, topo] = await Promise.all([
        runGitTask<GitStatusResp>("status"),
        runGitTask<GitTopologyResp>("topology", { limit: 28 }),
      ]);
      setGitStatus(st);
      setGitTopo(topo);
    } catch {
      setGitStatus(null);
      setGitTopo(null);
    } finally {
      setBusy(null);
    }
  }, [activeScope.kind, runGitTask]);

  useEffect(() => {
    void refreshGit();
  }, [refreshGit, workspaceRevision]);

  const loadDiff = async (filePath?: string, staged = false) => {
    setBusy("diff");
    setSelectedFile(filePath ?? null);
    setMainTab("diff");
    try {
      const res = await runGitTask<GitDiffResp>("diff", {
        ...(filePath ? { path: filePath } : {}),
        ...(leftRev.trim() ? { leftRev: leftRev.trim() } : {}),
        ...(rightRev.trim() ? { rightRev: rightRev.trim() } : {}),
        staged,
      });
      setGitDiff(res);
    } catch (err) {
      pushToast("err", t("git.toastDiffFail"), err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleStageToggle = async (path: string, stage: boolean) => {
    setBusy("stage");
    try {
      await runGitTask(stage ? "stage" : "unstage", { paths: [path] });
      await refreshGit();
    } catch (err) {
      pushToast(
        "err",
        stage ? t("git.toastStageFail") : t("git.toastUnstageFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleCommit = async () => {
    if (!commitMsg.trim()) return;
    setBusy("commit");
    try {
      await runGitTask("commit", { message: commitMsg.trim() });
      setCommitMsg("");
      await refreshGit();
      pushToast("ok", t("git.toastCommitted"));
    } catch (err) {
      pushToast("err", t("git.toastCommitFail"), err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleCreateWorktree = async () => {
    if (!wtBranch.trim() || !wtPath.trim()) return;
    setBusy("wt-create");
    try {
      const branchName = wtBranch.trim();
      await runGitTask("worktree_create", {
        branch: branchName,
        path: wtPath.trim(),
        createBranch: true,
      });
      setWtFormOpen(false);
      setWtBranch("");
      setWtPath("");
      await Promise.all([refreshGit(), syncSnapshot()]);
      pushToast("ok", t("git.toastWtCreated", { branch: branchName }));
    } catch (err) {
      pushToast(
        "err",
        t("git.toastWtCreateFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleRemoveWorktree = async (path: string) => {
    setBusy("wt-remove");
    try {
      await runGitTask("worktree_remove", { path, force: false });
      await Promise.all([refreshGit(), syncSnapshot()]);
      pushToast("ok", t("git.toastWtRemoved"), path);
    } catch (err) {
      pushToast(
        "err",
        t("git.toastWtRemoveFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handlePreviewFile = async (explicitPath?: string) => {
    const target = (explicitPath ?? previewPath).trim();
    if (!target) return;
    setBusy("preview");
    try {
      const ir = await kovaApi.modulePreview(target, activeScope);
      setPreviewIr(ir);
      setDocsDrawerOpen(true);
      setDocsTab("preview");
    } catch (err) {
      pushToast(
        "err",
        t("git.toastPreviewFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleConvertDoc = async () => {
    if (!convInput.trim() || !convOutput.trim()) return;
    setBusy("convert");
    try {
      await kovaApi.moduleRunTask({
        moduleId: "kova-docs",
        taskId: "convert",
        scope: activeScope,
        input: {
          inputPath: convInput.trim(),
          outputPath: convOutput.trim(),
          targetFormat: convFormat,
          overwrite: convOverwrite,
        },
      });
      await syncSnapshot();
      pushToast("ok", t("git.toastConverted", { format: convFormat.toUpperCase() }), convOutput.trim());
    } catch (err) {
      pushToast(
        "err",
        t("git.toastConvertFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleProbeDocToolchains = async () => {
    try {
      const res = await kovaApi.moduleRunTask<{ toolchains?: ToolchainStatus[] }>({
        moduleId: "kova-docs",
        taskId: "probe_toolchains",
        scope: activeScope,
      });
      setDocToolchains(res.toolchains ?? []);
    } catch (err) {
      pushToast("err", t("git.toastProbeFail"), err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column", overflow: "hidden" }}>
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          padding: "8px 14px",
          background: "var(--bg-surface)",
          borderBottom: "1px solid var(--border-subtle)",
        }}
      >
        <div className="ir-toolbar-group">
          <GitBranch size={14} style={{ color: "var(--accent)" }} />
          <strong>
            {gitStatus?.branch ?? (gitStatus?.detached ? t("git.detachedHead") : t("git.headerFallback"))}
          </strong>
          {gitStatus && (
            <>
              <span className="badge mono">↑{gitStatus.ahead} ↓{gitStatus.behind}</span>
              <span className={`badge ${gitStatus.clean ? "badge-ok" : "badge-warn"}`}>
                {gitStatus.clean
                  ? t("git.clean")
                  : t("git.changesCount", {
                      count:
                        gitStatus.staged.length +
                        gitStatus.unstaged.length +
                        gitStatus.untracked.length,
                    })}
              </span>
            </>
          )}
        </div>

        <div className="ir-toolbar-group">
          {gitStatus && (
            <>
              <button
                type="button"
                className="btn btn-xs"
                disabled={busy !== null}
                onClick={() => void runGitTask("fetch").then(() => refreshGit())}
              >
                <RefreshCw size={11} />
                {t("git.fetch")}
              </button>
              <button
                type="button"
                className="btn btn-xs"
                disabled={busy !== null}
                onClick={() => void runGitTask("pull").then(() => refreshGit())}
              >
                <ArrowDownToLine size={11} />
                {t("git.pull")}
              </button>
              <button
                type="button"
                className="btn btn-xs"
                disabled={busy !== null}
                onClick={() => void runGitTask("push").then(() => refreshGit())}
              >
                <ArrowUpFromLine size={11} />
                {t("git.push")}
              </button>
            </>
          )}
          <button
            type="button"
            className={`btn btn-xs ${docsDrawerOpen ? "btn-primary" : ""}`}
            onClick={() => {
              setDocsDrawerOpen((o) => !o);
              if (docToolchains.length === 0) void handleProbeDocToolchains();
            }}
          >
            <Eye size={12} />
            {t("git.docsDrawerBtn")}
          </button>
        </div>
      </div>

      <div style={{ flex: 1, minHeight: 0, display: "flex", overflow: "hidden" }}>
        <aside
          style={{
            width: 300,
            minWidth: 260,
            borderRight: "1px solid var(--border-subtle)",
            background: "var(--bg-surface)",
            display: "flex",
            flexDirection: "column",
            overflow: "auto",
          }}
        >
          <div className="panel-header" style={{ padding: "8px 10px" }}>
            <span className="panel-title" style={{ fontSize: 12 }}>
              <FolderGit2 size={13} style={{ color: "var(--info)" }} />
              {t("git.worktreesTitle", { count: gitTopo?.worktrees.length ?? worktrees.length })}
            </span>
            <button
              type="button"
              className="btn btn-xs"
              disabled={activeScope.kind === "global"}
              onClick={() => setWtFormOpen((o) => !o)}
            >
              <Plus size={11} />
              {t("common.add")}
            </button>
          </div>

          {wtFormOpen && (
            <div style={{ padding: 8, borderBottom: "1px solid var(--border-subtle)", display: "flex", flexDirection: "column", gap: 6 }}>
              <input
                className="input input-sm mono"
                placeholder={t("git.wtBranchPlaceholder")}
                value={wtBranch}
                onChange={(e) => setWtBranch(e.target.value)}
              />
              <input
                className="input input-sm mono"
                placeholder={t("git.wtPathPlaceholder")}
                value={wtPath}
                onChange={(e) => setWtPath(e.target.value)}
              />
              <div style={{ display: "flex", justifyContent: "flex-end", gap: 5 }}>
                <button type="button" className="btn btn-xs" onClick={() => setWtFormOpen(false)}>
                  {t("common.cancel")}
                </button>
                <button
                  type="button"
                  className="btn btn-xs btn-primary"
                  disabled={!wtBranch.trim() || !wtPath.trim() || busy !== null}
                  onClick={() => void handleCreateWorktree()}
                >
                  {t("git.createWorktree")}
                </button>
              </div>
            </div>
          )}

          <div style={{ padding: 8, borderBottom: "1px solid var(--border-subtle)", display: "flex", flexDirection: "column", gap: 5 }}>
            {(gitTopo?.worktrees ?? []).length === 0 ? (
              <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                {activeWorkspace ? t("git.noWorktrees") : t("git.openRepoHint")}
              </div>
            ) : (
              gitTopo!.worktrees.map((wt, idx) => {
                const hubMatch = worktrees.find((h) => h.path === wt.path);
                return (
                  <div
                    key={wt.path}
                    style={{
                      padding: "6px 8px",
                      borderRadius: 6,
                      background: "var(--bg-elevated)",
                      border: "1px solid var(--border-subtle)",
                      fontSize: 11.5,
                    }}
                  >
                    <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 4 }}>
                      <strong className="mono">{wt.branch || "detached"}</strong>
                      <div className="ir-toolbar-group">
                        {hubMatch && activeWorkspace && (
                          <button
                            type="button"
                            className="btn btn-xs"
                            onClick={() =>
                              setActiveScope({
                                kind: "worktree",
                                projectId: activeWorkspace.id,
                                worktreeId: hubMatch.id,
                              })
                            }
                          >
                            {t("git.focus")}
                          </button>
                        )}
                        {idx > 0 && (
                          <button
                            type="button"
                            className="btn btn-ghost btn-xs"
                            style={{ color: "var(--err)", padding: 2 }}
                            onClick={() => void handleRemoveWorktree(wt.path)}
                            title={t("git.removeWtTitle")}
                          >
                            <Trash2 size={11} />
                          </button>
                        )}
                      </div>
                    </div>
                    <div
                      className="mono"
                      style={{
                        fontSize: 10.5,
                        color: "var(--text-muted)",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                      title={wt.path}
                    >
                      {wt.path}
                    </div>
                  </div>
                );
              })
            )}
          </div>

          {gitStatus && (
            <>
              <div style={{ padding: 8, borderBottom: "1px solid var(--border-subtle)", display: "flex", flexDirection: "column", gap: 6 }}>
                <input
                  type="text"
                  className="input input-sm"
                  placeholder={t("git.commitPlaceholder")}
                  value={commitMsg}
                  onChange={(e) => setCommitMsg(e.target.value)}
                />
                <button
                  type="button"
                  className="btn btn-xs btn-primary"
                  disabled={!commitMsg.trim() || gitStatus.staged.length === 0 || busy !== null}
                  onClick={() => void handleCommit()}
                >
                  <GitCommitHorizontal size={12} />
                  {t("git.commitStaged", { count: gitStatus.staged.length })}
                </button>
              </div>

              <div style={{ padding: 8, display: "flex", flexDirection: "column", gap: 8 }}>
                {gitStatus.staged.length > 0 && (
                  <div>
                    <div style={{ fontSize: 11, fontWeight: 600, color: "var(--ok)", marginBottom: 4 }}>
                      {t("git.stagedSection", { count: gitStatus.staged.length })}
                    </div>
                    {gitStatus.staged.map((f) => (
                      <div key={`st-${f.path}`} className="ir-tree-row">
                        <span className="badge badge-ok mono" style={{ fontSize: 10 }}>{f.code}</span>
                        <span
                          className="mono"
                          style={{ flex: 1, fontSize: 11.5, cursor: "pointer", overflow: "hidden", textOverflow: "ellipsis" }}
                          onClick={() => void loadDiff(f.path, true)}
                        >
                          {f.path}
                        </span>
                        <button
                          type="button"
                          className="btn btn-ghost btn-xs"
                          onClick={() => void handleStageToggle(f.path, false)}
                          title={t("git.unstageTitle")}
                        >
                          <Minus size={11} />
                        </button>
                      </div>
                    ))}
                  </div>
                )}

                {gitStatus.unstaged.length > 0 && (
                  <div>
                    <div style={{ fontSize: 11, fontWeight: 600, color: "var(--warn)", marginBottom: 4 }}>
                      {t("git.modifiedSection", { count: gitStatus.unstaged.length })}
                    </div>
                    {gitStatus.unstaged.map((f) => (
                      <div key={`un-${f.path}`} className="ir-tree-row">
                        <span className="badge badge-warn mono" style={{ fontSize: 10 }}>{f.code}</span>
                        <span
                          className="mono"
                          style={{ flex: 1, fontSize: 11.5, cursor: "pointer", overflow: "hidden", textOverflow: "ellipsis" }}
                          onClick={() => void loadDiff(f.path, false)}
                        >
                          {f.path}
                        </span>
                        <button
                          type="button"
                          className="btn btn-ghost btn-xs"
                          onClick={() => void handleStageToggle(f.path, true)}
                          title={t("git.stageTitle")}
                        >
                          <Plus size={11} />
                        </button>
                      </div>
                    ))}
                  </div>
                )}

                {gitStatus.untracked.length > 0 && (
                  <div>
                    <div style={{ fontSize: 11, fontWeight: 600, color: "var(--text-muted)", marginBottom: 4 }}>
                      {t("git.untrackedSection", { count: gitStatus.untracked.length })}
                    </div>
                    {gitStatus.untracked.map((path) => (
                      <div key={`ut-${path}`} className="ir-tree-row">
                        <span className="badge mono" style={{ fontSize: 10 }}>?</span>
                        <span
                          className="mono"
                          style={{ flex: 1, fontSize: 11.5, cursor: "pointer", overflow: "hidden", textOverflow: "ellipsis" }}
                          onClick={() => void handlePreviewFile(path)}
                        >
                          {path}
                        </span>
                        <button
                          type="button"
                          className="btn btn-ghost btn-xs"
                          onClick={() => void handleStageToggle(path, true)}
                          title={t("git.stageTitle")}
                        >
                          <Plus size={11} />
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </>
          )}
        </aside>

        <div className="section-scroll" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}>
            <div className="tab-strip">
              <button
                type="button"
                className={`tab-btn${mainTab === "diff" ? " active" : ""}`}
                onClick={() => setMainTab("diff")}
              >
                <FileDiff size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
                {t("git.tabDiff")}
              </button>
              <button
                type="button"
                className={`tab-btn${mainTab === "topology" ? " active" : ""}`}
                onClick={() => setMainTab("topology")}
              >
                <Network size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
                {t("git.tabTopology")}
              </button>
            </div>

            {mainTab === "diff" && gitStatus && (
              <div className="ir-toolbar-group">
                <input
                  className="input input-sm mono"
                  style={{ width: 118 }}
                  placeholder={t("git.leftRevPlaceholder")}
                  value={leftRev}
                  onChange={(e) => setLeftRev(e.target.value)}
                />
                <span style={{ color: "var(--text-muted)" }}>→</span>
                <input
                  className="input input-sm mono"
                  style={{ width: 110 }}
                  placeholder={t("git.rightRevPlaceholder")}
                  value={rightRev}
                  onChange={(e) => setRightRev(e.target.value)}
                />
                <button
                  type="button"
                  className="btn btn-xs btn-primary"
                  onClick={() => void loadDiff(selectedFile ?? undefined, false)}
                >
                  {t("git.compare")}
                </button>
              </div>
            )}
          </div>

          {mainTab === "topology" && gitTopo ? (
            <TopologyGraphView
              title={gitTopo.topology.title}
              nodes={gitTopo.topology.nodes}
              edges={gitTopo.topology.edges}
            />
          ) : gitDiff ? (
            <DiffView
              title={
                gitDiff.delegated
                  ? `${gitDiff.diffView.title || t("git.docDiffFallback")}${t("git.polymorphicDiffSuffix")}`
                  : gitDiff.diffView.title
              }
              mode={gitDiff.diffView.mode}
              leftLabel={gitDiff.diffView.leftLabel}
              rightLabel={gitDiff.diffView.rightLabel}
              hunks={gitDiff.diffView.hunks}
              structuredChanges={gitDiff.diffView.structuredChanges}
            />
          ) : (
            <div className="panel">
              <div className="empty-state">
                <FileDiff size={28} />
                <strong>{t("git.emptyDiffTitle")}</strong>
                <span style={{ fontSize: 12 }}>{t("git.emptyDiffDesc")}</span>
                <button
                  type="button"
                  className="btn btn-xs btn-primary"
                  onClick={() => setDocsDrawerOpen(true)}
                >
                  {t("git.openDocsBtn")}
                </button>
              </div>
            </div>
          )}
        </div>

        {docsDrawerOpen && (
          <aside
            style={{
              width: 480,
              minWidth: 380,
              borderLeft: "1px solid var(--border-default)",
              background: "var(--bg-surface)",
              display: "flex",
              flexDirection: "column",
              overflow: "hidden",
            }}
          >
            <div className="panel-header">
              <div className="tab-strip">
                <button
                  type="button"
                  className={`tab-btn${docsTab === "preview" ? " active" : ""}`}
                  onClick={() => setDocsTab("preview")}
                >
                  <Eye size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
                  {t("git.docsTabPreview")}
                </button>
                <button
                  type="button"
                  className={`tab-btn${docsTab === "convert" ? " active" : ""}`}
                  onClick={() => setDocsTab("convert")}
                >
                  <ArrowRightLeft size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
                  {t("git.docsTabConvert")}
                </button>
              </div>
              <button
                type="button"
                className="btn btn-ghost btn-xs"
                onClick={() => setDocsDrawerOpen(false)}
              >
                <X size={14} />
              </button>
            </div>

            <div className="section-scroll" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              {docsTab === "preview" && (
                <>
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      type="text"
                      className="input input-sm mono"
                      placeholder={t("git.previewPathPlaceholder")}
                      value={previewPath}
                      onChange={(e) => setPreviewPath(e.target.value)}
                    />
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() =>
                        void nativeBridge.pickFile(t("git.pickPreviewTitle")).then((p) => {
                          if (p) {
                            setPreviewPath(p);
                            void handlePreviewFile(p);
                          }
                        })
                      }
                    >
                      <FolderOpen size={12} />
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs btn-primary"
                      disabled={!previewPath.trim() || busy !== null}
                      onClick={() => void handlePreviewFile()}
                    >
                      {t("common.preview")}
                    </button>
                  </div>

                  {previewIr ? (
                    <RenderIrView ir={previewIr} />
                  ) : (
                    <div className="empty-state">{t("git.previewEmptyHint")}</div>
                  )}
                </>
              )}

              {docsTab === "convert" && (
                <>
                  <div className="form-field">
                    <label className="form-label">{t("git.inputFileLabel")}</label>
                    <div style={{ display: "flex", gap: 6 }}>
                      <input
                        className="input input-sm mono"
                        placeholder={t("git.inputFilePlaceholder")}
                        value={convInput}
                        onChange={(e) => setConvInput(e.target.value)}
                      />
                      <button
                        type="button"
                        className="btn btn-xs"
                        onClick={() =>
                          void nativeBridge
                            .pickFile(t("git.pickSourceTitle"))
                            .then((p) => p && setConvInput(p))
                        }
                      >
                        <FolderOpen size={12} />
                      </button>
                    </div>
                  </div>

                  <div className="form-grid">
                    <div className="form-field">
                      <label className="form-label">{t("git.targetFormatLabel")}</label>
                      <select
                        className="select select-sm"
                        value={convFormat}
                        onChange={(e) => setConvFormat(e.target.value)}
                      >
                        <option value="md">Markdown (.md)</option>
                        <option value="html">{t("git.formatHtml")}</option>
                        <option value="docx">{t("git.formatDocx")}</option>
                        <option value="pdf">{t("git.formatPdf")}</option>
                        <option value="json">JSON (.json)</option>
                        <option value="yaml">YAML (.yaml)</option>
                        <option value="toml">TOML (.toml)</option>
                        <option value="csv">CSV (.csv)</option>
                      </select>
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("git.outputPathLabel")}</label>
                      <input
                        className="input input-sm mono"
                        placeholder="/tmp/output.docx"
                        value={convOutput}
                        onChange={(e) => setConvOutput(e.target.value)}
                      />
                    </div>
                  </div>

                  <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                    <label style={{ display: "inline-flex", alignItems: "center", gap: 5, fontSize: 12 }}>
                      <input
                        type="checkbox"
                        checked={convOverwrite}
                        onChange={(e) => setConvOverwrite(e.target.checked)}
                      />
                      {t("git.allowOverwrite")}
                    </label>
                    <button
                      type="button"
                      className="btn btn-xs btn-primary"
                      disabled={!convInput.trim() || !convOutput.trim() || busy !== null}
                      onClick={() => void handleConvertDoc()}
                    >
                      <ArrowRightLeft size={12} />
                      {t("git.convertAndRegister")}
                    </button>
                  </div>

                  {docToolchains.length > 0 && (
                    <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                      {docToolchains.map((tc) => (
                        <span
                          key={tc.tool}
                          className={`badge mono ${tc.available ? "badge-ok" : "badge-warn"}`}
                          title={tc.available ? tc.path : tc.installRemediation?.previewCommand}
                        >
                          {tc.tool}: {tc.available ? t("common.ready") : t("common.missing")}
                        </span>
                      ))}
                    </div>
                  )}

                  <ArtifactListView
                    title={t("git.generatedArtifacts")}
                    artifacts={artifacts}
                    onPreviewArtifact={(art) => {
                      setPreviewPath(art.path);
                      void handlePreviewFile(art.path);
                    }}
                  />
                </>
              )}
            </div>
          </aside>
        )}
      </div>
    </div>
  );
};
