import React, { useState } from "react";
import { Folder, Loader2, X } from "lucide-react";
import * as api from "../api/kova";
import type { WorkspaceContext } from "../types/kova";

interface CloneProjectModalProps {
  defaultParentDir: string;
  cloneProgress: string[];
  onClose: () => void;
  onCloned: (ctx: WorkspaceContext) => void;
  onStartClone: () => void;
}

function inferRepoName(url: string): string {
  const trimmed = url.trim().replace(/\/+$/, "");
  const last = trimmed.split(/[/:]/).pop() ?? "";
  return last.replace(/\.git$/i, "");
}

export const CloneProjectModal: React.FC<CloneProjectModalProps> = ({
  defaultParentDir,
  cloneProgress,
  onClose,
  onCloned,
  onStartClone,
}) => {
  const [url, setUrl] = useState("");
  const [parentDir, setParentDir] = useState(defaultParentDir);
  const [folderName, setFolderName] = useState("");
  const [branch, setBranch] = useState("");
  const [shallow, setShallow] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const effectiveFolder = folderName.trim() || inferRepoName(url);

  const handleBrowse = async () => {
    const picked = await api.pickDirectory("选择克隆保存目录", parentDir);
    if (picked) setParentDir(picked);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!url.trim()) {
      setError("请输入 Git 仓库地址");
      return;
    }
    if (!parentDir.trim()) {
      setError("请选择保存目录");
      return;
    }
    setSubmitting(true);
    setError(null);
    onStartClone();
    try {
      const ctx = await api.cloneProject({
        url: url.trim(),
        parentDir: parentDir.trim(),
        folderName: folderName.trim() || undefined,
        branch: branch.trim() || undefined,
        depth: shallow ? 1 : undefined,
      });
      onCloned(ctx);
    } catch (err) {
      setError(api.parseError(err));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={submitting ? undefined : onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2>克隆项目</h2>
          <button
            className="icon-btn"
            onClick={onClose}
            disabled={submitting}
            aria-label="关闭"
          >
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="modal-body">
          <div className="field">
            <label>仓库地址（HTTPS / SSH）</label>
            <input
              autoFocus
              type="text"
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              placeholder="https://github.com/org/repo.git 或 git@github.com:org/repo.git"
              className="mono"
              disabled={submitting}
            />
          </div>

          <div className="field">
            <label>保存位置</label>
            <div className="input-row">
              <input
                type="text"
                value={parentDir}
                onChange={(e) => setParentDir(e.target.value)}
                placeholder="/Users/you/Projects"
                className="mono"
                disabled={submitting}
              />
              <button
                type="button"
                className="btn-secondary"
                onClick={handleBrowse}
                disabled={submitting}
              >
                <Folder size={14} /> 选择
              </button>
            </div>
            {effectiveFolder && parentDir.trim() && (
              <div className="field-hint mono">
                目标目录：{parentDir.replace(/\/$/, "")}/{effectiveFolder}
              </div>
            )}
          </div>

          <div className="two-col">
            <div className="field">
              <label>目录名（可选）</label>
              <input
                type="text"
                value={folderName}
                onChange={(e) => setFolderName(e.target.value)}
                placeholder={inferRepoName(url) || "自动识别"}
                disabled={submitting}
              />
            </div>
            <div className="field">
              <label>指定分支（可选）</label>
              <input
                type="text"
                value={branch}
                onChange={(e) => setBranch(e.target.value)}
                placeholder="默认远端主分支"
                disabled={submitting}
              />
            </div>
          </div>

          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={shallow}
              onChange={(e) => setShallow(e.target.checked)}
              disabled={submitting}
            />
            <span>浅克隆（仅拉取最近 1 次提交，速度更快）</span>
          </label>

          {submitting && (
            <div className="clone-progress mono">
              <div className="clone-progress-head">
                <Loader2 size={13} className="spin" /> 正在克隆仓库...
              </div>
              {cloneProgress.length > 0 && (
                <pre className="clone-progress-log">
                  {cloneProgress.slice(-6).join("\n")}
                </pre>
              )}
            </div>
          )}

          {error && <div className="alert error">{error}</div>}

          <div className="modal-foot">
            <button
              type="button"
              className="btn-secondary"
              onClick={onClose}
              disabled={submitting}
            >
              取消
            </button>
            <button type="submit" className="btn-primary" disabled={submitting}>
              {submitting && <Loader2 size={14} className="spin" />}
              {submitting ? "克隆中..." : "开始克隆"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
