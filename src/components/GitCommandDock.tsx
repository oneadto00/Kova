import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  Loader2,
  Play,
  Search,
  Terminal,
  X,
} from "lucide-react";
import type { ActionResult, GitCommitNode, GitTopologyData } from "../types/kova";

interface CommandField {
  name: string;
  label: string;
  placeholder?: string;
  defaultValue?: string;
  type?: "text" | "checkbox" | "select";
  options?: Array<{ label: string; value: string }>;
  /** Automatically prefill from selected topology node hash or branch */
  prefillFromNode?: "hash" | "shortHash";
}

interface GitCommandSpec {
  id: string;
  actionId: string;
  title: string;
  cli: string;
  hint: string;
  group: string;
  danger?: boolean;
  confirmText?: string;
  fixedInputs?: Record<string, unknown>;
  fields?: CommandField[];
  showOutput?: boolean;
}

const COMMAND_GROUPS = [
  "变更与提交",
  "分支管理",
  "云端同步",
  "节点与标签",
  "储藏与冲突",
  "历史与维护",
] as const;

const GIT_COMMANDS: GitCommandSpec[] = [
  // ---- 变更与提交 ----
  {
    id: "commit",
    actionId: "commit",
    group: "变更与提交",
    title: "提交更改",
    cli: "git commit",
    hint: "将当前改动保存为拓扑上的一个新提交节点",
    fields: [
      { name: "message", label: "提交说明", placeholder: "描述本次修改内容..." },
      { name: "stageAllFirst", label: "若无暂存则自动暂存全部", type: "checkbox", defaultValue: "true" },
    ],
  },
  {
    id: "stageAll",
    actionId: "stageAll",
    group: "变更与提交",
    title: "暂存全部改动",
    cli: "git add -A",
    hint: "把工作区所有新增、修改与删除加入暂存区",
  },
  {
    id: "unstageAll",
    actionId: "unstageAll",
    group: "变更与提交",
    title: "取消全部暂存",
    cli: "git reset HEAD",
    hint: "将暂存区文件退回工作区，不丢失代码修改",
  },
  {
    id: "amend",
    actionId: "commit",
    group: "变更与提交",
    title: "追加到上次提交",
    cli: "git commit --amend",
    hint: "把当前改动合并进最近一次提交并可修改说明",
    fixedInputs: { amend: true },
    fields: [
      { name: "message", label: "新提交说明（留空沿用原说明）", placeholder: "可选" },
      { name: "stageAllFirst", label: "同时纳入未暂存文件", type: "checkbox", defaultValue: "true" },
    ],
  },
  {
    id: "discardAll",
    actionId: "discardAll",
    group: "变更与提交",
    title: "丢弃未暂存修改",
    cli: "git checkout -- .",
    hint: "将所有已跟踪文件的未暂存修改还原为 HEAD 状态",
    danger: true,
    confirmText: "确定丢弃工作区全部未暂存修改吗？此操作无法撤销。",
  },
  {
    id: "cleanUntracked",
    actionId: "cleanUntracked",
    group: "变更与提交",
    title: "清理未跟踪文件",
    cli: "git clean -fd",
    hint: "永久删除工作区尚未纳入 Git 的新文件与空目录",
    danger: true,
    confirmText: "确定删除所有未跟踪文件与目录吗？此操作无法撤销。",
  },

  // ---- 分支管理 ----
  {
    id: "createBranch",
    actionId: "createBranch",
    group: "分支管理",
    title: "新建分支",
    cli: "git checkout -b",
    hint: "从当前或已选节点向外延伸出一条新分支并切换",
    fields: [
      { name: "name", label: "新分支名", placeholder: "feat/my-branch" },
      { name: "startPoint", label: "起始节点（可选）", placeholder: "留空为当前 HEAD", prefillFromNode: "shortHash" },
    ],
  },
  {
    id: "checkout",
    actionId: "checkout",
    group: "分支管理",
    title: "切换分支 / 节点",
    cli: "git checkout",
    hint: "切换工作区到指定本地分支、远端分支或提交节点",
    fields: [
      { name: "target", label: "分支名或提交编号", placeholder: "main / 提交哈希", prefillFromNode: "shortHash" },
    ],
  },
  {
    id: "merge",
    actionId: "merge",
    group: "分支管理",
    title: "合并分支",
    cli: "git merge",
    hint: "将目标分支或提交的改动合并进当前所在分支",
    fields: [
      { name: "target", label: "要合并的分支或提交", placeholder: "feat/xxx", prefillFromNode: "shortHash" },
      { name: "noFf", label: "保留合并节点 (--no-ff)", type: "checkbox" },
    ],
  },
  {
    id: "rebase",
    actionId: "rebase",
    group: "分支管理",
    title: "变基整理历史",
    cli: "git rebase",
    hint: "将当前分支的提交重新嫁接到目标分支顶端",
    fields: [
      { name: "target", label: "目标分支或提交", placeholder: "main", prefillFromNode: "shortHash" },
    ],
  },
  {
    id: "renameBranch",
    actionId: "renameBranch",
    group: "分支管理",
    title: "重命名当前分支",
    cli: "git branch -m",
    hint: "修改当前所在分支的名称",
    fields: [{ name: "newName", label: "新分支名", placeholder: "输入新名称" }],
  },
  {
    id: "deleteBranch",
    actionId: "deleteBranch",
    group: "分支管理",
    title: "删除本地分支",
    cli: "git branch -d",
    hint: "移除不再需要的本地分支引用",
    danger: true,
    confirmText: "确定删除该本地分支吗？",
    fields: [
      { name: "name", label: "分支名", placeholder: "feat/old" },
      { name: "force", label: "强制删除未合并分支 (-D)", type: "checkbox" },
    ],
  },
  {
    id: "deleteRemoteBranch",
    actionId: "deleteRemoteBranch",
    group: "分支管理",
    title: "删除云端分支",
    cli: "git push --delete",
    hint: "从远端云仓库删除指定分支",
    danger: true,
    confirmText: "确定从云端删除此分支吗？",
    fields: [
      { name: "remote", label: "远端名", defaultValue: "origin", placeholder: "origin" },
      { name: "branch", label: "云端分支名", placeholder: "feat/old" },
    ],
  },

  // ---- 云端同步 ----
  {
    id: "addRemote",
    actionId: "addRemote",
    group: "云端同步",
    title: "链接云端仓库",
    cli: "git remote add",
    hint: "添加或更新云端仓库地址（GitHub / GitLab / Gitee）",
    fields: [
      { name: "name", label: "远端名称", defaultValue: "origin", placeholder: "origin" },
      { name: "url", label: "仓库地址 (HTTPS / SSH)", placeholder: "https://github.com/user/repo.git" },
    ],
  },
  {
    id: "fetch",
    actionId: "fetch",
    group: "云端同步",
    title: "获取远端更新",
    cli: "git fetch --all",
    hint: "同步云端最新分支与标签信息，不改动本地代码",
  },
  {
    id: "pull",
    actionId: "pull",
    group: "云端同步",
    title: "拉取并合并",
    cli: "git pull",
    hint: "从云端拉取当前分支最新提交并合并到本地",
  },
  {
    id: "pullRebase",
    actionId: "pull",
    group: "云端同步",
    title: "变基拉取",
    cli: "git pull --rebase",
    hint: "拉取云端更新并将本地未推送提交线性重放其上",
    fixedInputs: { rebase: true },
  },
  {
    id: "push",
    actionId: "push",
    group: "云端同步",
    title: "推送到云端",
    cli: "git push",
    hint: "将当前分支的新提交上传至云端（首次自动关联上游）",
  },
  {
    id: "pushForce",
    actionId: "push",
    group: "云端同步",
    title: "安全强推",
    cli: "git push --force-with-lease",
    hint: "变基或修改历史后安全覆盖云端分支，避免误覆他人提交",
    danger: true,
    confirmText: "确定使用 --force-with-lease 覆盖云端分支吗？",
    fixedInputs: { forceWithLease: true },
  },
  {
    id: "testRemote",
    actionId: "testRemote",
    group: "云端同步",
    title: "测试云端连接",
    cli: "git ls-remote",
    hint: "检测当前配置的云端仓库网络与鉴权是否连通",
    showOutput: true,
  },
  {
    id: "removeRemote",
    actionId: "removeRemote",
    group: "云端同步",
    title: "断开云端链接",
    cli: "git remote remove",
    hint: "取消本地仓库与指定云端别名的关联",
    danger: true,
    confirmText: "确定移除该云端仓库链接吗？",
    fields: [{ name: "name", label: "远端名称", defaultValue: "origin" }],
  },

  // ---- 节点与标签 ----
  {
    id: "cherryPick",
    actionId: "cherryPick",
    group: "节点与标签",
    title: "拣选提交",
    cli: "git cherry-pick",
    hint: "将某个其他分支的单个提交复制到当前分支",
    fields: [{ name: "hash", label: "提交编号", placeholder: "点击左侧节点自动填入", prefillFromNode: "hash" }],
  },
  {
    id: "revertCommit",
    actionId: "revertCommit",
    group: "节点与标签",
    title: "反向撤销提交",
    cli: "git revert",
    hint: "安全生成一个新提交来抵消历史提交的改动",
    fields: [{ name: "hash", label: "提交编号", placeholder: "点击左侧节点自动填入", prefillFromNode: "hash" }],
  },
  {
    id: "resetSoft",
    actionId: "resetTo",
    group: "节点与标签",
    title: "软重置 (保留暂存)",
    cli: "git reset --soft",
    hint: "移动分支指针到目标节点，所有改动留在暂存区",
    fixedInputs: { mode: "soft" },
    fields: [{ name: "hash", label: "目标节点", placeholder: "HEAD~1 或节点编号", prefillFromNode: "hash" }],
  },
  {
    id: "resetMixed",
    actionId: "resetTo",
    group: "节点与标签",
    title: "混合重置 (保留文件)",
    cli: "git reset --mixed",
    hint: "回退指针并清空暂存区，工作区文件修改完整保留",
    fixedInputs: { mode: "mixed" },
    fields: [{ name: "hash", label: "目标节点", placeholder: "HEAD~1 或节点编号", prefillFromNode: "hash" }],
  },
  {
    id: "resetHard",
    actionId: "resetTo",
    group: "节点与标签",
    title: "硬重置 (清空改动)",
    cli: "git reset --hard",
    hint: "将分支与工作区彻底还原到目标节点，丢弃之后改动",
    danger: true,
    confirmText: "警告：git reset --hard 将永久丢弃当前工作区及暂存区修改，确认继续？",
    fixedInputs: { mode: "hard" },
    fields: [{ name: "hash", label: "目标节点", placeholder: "点击左侧节点自动填入", prefillFromNode: "hash" }],
  },
  {
    id: "createTag",
    actionId: "createTag",
    group: "节点与标签",
    title: "创建版本标签",
    cli: "git tag",
    hint: "在目标提交上打里程碑标签（如 v1.0.0）",
    fields: [
      { name: "name", label: "标签名", placeholder: "v1.0.0" },
      { name: "target", label: "目标节点（可选）", placeholder: "留空为当前 HEAD", prefillFromNode: "shortHash" },
      { name: "message", label: "附注说明（可选）", placeholder: "版本说明" },
    ],
  },
  {
    id: "deleteTag",
    actionId: "deleteTag",
    group: "节点与标签",
    title: "删除本地标签",
    cli: "git tag -d",
    hint: "移除本地指定的版本标签",
    fields: [{ name: "name", label: "标签名", placeholder: "v1.0.0" }],
  },
  {
    id: "pushTags",
    actionId: "pushTags",
    group: "节点与标签",
    title: "推送全部标签",
    cli: "git push --tags",
    hint: "把本地创建的所有标签同步上传至云端仓库",
  },

  // ---- 储藏与冲突 ----
  {
    id: "stashSave",
    actionId: "stashSave",
    group: "储藏与冲突",
    title: "储藏当前更改",
    cli: "git stash push -u",
    hint: "临时收起未提交的修改（含新文件）以便切换分支",
    fields: [{ name: "message", label: "储藏备注（可选）", placeholder: "临时保存进度" }],
  },
  {
    id: "stashPop",
    actionId: "stashPop",
    group: "储藏与冲突",
    title: "弹出最新储藏",
    cli: "git stash pop",
    hint: "恢复最近一次储藏的改动并从储藏列表移除",
  },
  {
    id: "stashApply",
    actionId: "stashApply",
    group: "储藏与冲突",
    title: "应用储藏 (保留记录)",
    cli: "git stash apply",
    hint: "将储藏内容应用到工作区但不删除储藏条目",
    fields: [{ name: "ref", label: "储藏编号", defaultValue: "stash@{0}", placeholder: "stash@{0}" }],
  },
  {
    id: "stashDrop",
    actionId: "stashDrop",
    group: "储藏与冲突",
    title: "删除储藏条目",
    cli: "git stash drop",
    hint: "丢弃指定的储藏记录",
    danger: true,
    confirmText: "确定删除该储藏条目吗？",
    fields: [{ name: "ref", label: "储藏编号", defaultValue: "stash@{0}", placeholder: "stash@{0}" }],
  },
  {
    id: "mergeContinue",
    actionId: "mergeContinue",
    group: "储藏与冲突",
    title: "继续合并",
    cli: "git merge --continue",
    hint: "解决冲突并暂存后，完成正在进行的合并",
  },
  {
    id: "mergeAbort",
    actionId: "mergeAbort",
    group: "储藏与冲突",
    title: "中止合并",
    cli: "git merge --abort",
    hint: "放弃当前冲突合并，恢复到合并前状态",
  },
  {
    id: "rebaseContinue",
    actionId: "rebaseContinue",
    group: "储藏与冲突",
    title: "继续变基",
    cli: "git rebase --continue",
    hint: "解决冲突后继续执行剩余变基提交",
  },
  {
    id: "rebaseAbort",
    actionId: "rebaseAbort",
    group: "储藏与冲突",
    title: "中止变基",
    cli: "git rebase --abort",
    hint: "退出当前变基并还原分支到变基前状态",
  },

  // ---- 历史与维护 ----
  {
    id: "reflog",
    actionId: "reflog",
    group: "历史与维护",
    title: "操作历史 (防误删找回)",
    cli: "git reflog",
    hint: "查看 HEAD 移动轨迹，找回被 reset 或误删的提交",
    showOutput: true,
  },
  {
    id: "blame",
    actionId: "blame",
    group: "历史与维护",
    title: "逐行作者追溯",
    cli: "git blame",
    hint: "查看指定文件每一行最后是谁在何时修改的",
    showOutput: true,
    fields: [{ name: "path", label: "文件相对路径", placeholder: "例如 src/App.tsx" }],
  },
  {
    id: "gc",
    actionId: "gc",
    group: "历史与维护",
    title: "压缩优化仓库",
    cli: "git gc --auto",
    hint: "清理松散对象并压缩仓库体积，提升 Git 速度",
  },
  {
    id: "setIdentity",
    actionId: "setIdentity",
    group: "历史与维护",
    title: "配置本仓提交身份",
    cli: "git config user",
    hint: "为当前项目设置独立的提交者姓名与邮箱",
    fields: [
      { name: "name", label: "姓名 (user.name)", placeholder: "Your Name" },
      { name: "email", label: "邮箱 (user.email)", placeholder: "you@example.com" },
    ],
  },
  {
    id: "runCustomGit",
    actionId: "runCustomGit",
    group: "历史与维护",
    title: "自定义 Git 指令",
    cli: "git <args>",
    hint: "直接执行任意 Git 子命令并在下方查看完整输出",
    showOutput: true,
    fields: [{ name: "command", label: "子命令参数", placeholder: "例如 status -s 或 log --stat -n 3" }],
  },
];

interface GitCommandDockProps {
  topology: GitTopologyData;
  selectedCommit: GitCommitNode | null;
  busyAction: string | null;
  onExecute: (
    actionId: string,
    inputs?: Record<string, unknown>,
    confirmText?: string
  ) => Promise<ActionResult | null>;
  onClearSelectedNode: () => void;
}

export const GitCommandDock: React.FC<GitCommandDockProps> = ({
  topology,
  selectedCommit,
  busyAction,
  onExecute,
  onClearSelectedNode,
}) => {
  const [search, setSearch] = useState("");
  const [openGroups, setOpenGroups] = useState<Record<string, boolean>>({
    变更与提交: true,
    分支管理: true,
    云端同步: true,
    节点与标签: false,
    储藏与冲突: false,
    历史与维护: false,
  });
  const [expandedCmd, setExpandedCmd] = useState<string | null>(null);
  const [fieldDrafts, setFieldDrafts] = useState<Record<string, Record<string, unknown>>>({});
  const [inlineOutput, setInlineOutput] = useState<{ cmdId: string; text: string; ok: boolean } | null>(null);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return GIT_COMMANDS;
    return GIT_COMMANDS.filter(
      (c) =>
        c.title.toLowerCase().includes(q) ||
        c.cli.toLowerCase().includes(q) ||
        c.hint.toLowerCase().includes(q) ||
        c.group.toLowerCase().includes(q)
    );
  }, [search]);

  const toggleGroup = (g: string) => {
    setOpenGroups((prev) => ({ ...prev, [g]: !prev[g] }));
  };

  const getFieldVal = (spec: GitCommandSpec, field: CommandField): unknown => {
    const map = fieldDrafts[spec.id];
    if (map && field.name in map) return map[field.name];
    if (field.prefillFromNode && selectedCommit) {
      return field.prefillFromNode === "hash" ? selectedCommit.hash : selectedCommit.shortHash;
    }
    if (spec.id === "addRemote" && field.name === "url" && topology.remotes[0]) {
      return topology.remotes[0].fetchUrl;
    }
    if (spec.id === "setIdentity" && field.name === "name") return topology.userConfig.name;
    if (spec.id === "setIdentity" && field.name === "email") return topology.userConfig.email;
    if (field.type === "checkbox") return field.defaultValue === "true";
    return field.defaultValue ?? "";
  };

  const setFieldVal = (cmdId: string, name: string, value: unknown) => {
    setFieldDrafts((prev) => ({
      ...prev,
      [cmdId]: { ...(prev[cmdId] ?? {}), [name]: value },
    }));
  };

  const runSpec = async (spec: GitCommandSpec) => {
    const inputs: Record<string, unknown> = { ...(spec.fixedInputs ?? {}) };
    if (spec.fields) {
      for (const f of spec.fields) {
        inputs[f.name] = getFieldVal(spec, f);
      }
    }
    const res = await onExecute(spec.actionId, inputs, spec.confirmText);
    if (res && (spec.showOutput || !res.ok)) {
      const text = [res.stdout, res.stderr].filter(Boolean).join("\n").trim() || res.summary || "";
      if (text) setInlineOutput({ cmdId: spec.id, text, ok: res.ok });
    }
    if (res?.ok && spec.fields) {
      // Clear text inputs after clean execution
      setFieldDrafts((prev) => {
        const next = { ...prev };
        delete next[spec.id];
        return next;
      });
    }
  };

  const searching = search.trim().length > 0;

  return (
    <aside className="git-command-dock">
      <div className="dock-header">
        <div className="dock-title-row">
          <Terminal size={14} className="text-accent" />
          <span className="dock-title">Git 命令收纳</span>
          <span className="pill-code mono">{GIT_COMMANDS.length}</span>
        </div>

        <div className="dock-search">
          <Search size={13} className="text-muted" />
          <input
            type="text"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="搜索命令或作用..."
          />
          {search && (
            <button className="icon-btn xs" onClick={() => setSearch("")}>
              <X size={11} />
            </button>
          )}
        </div>

        {selectedCommit && (
          <div className="dock-context-pill">
            <span className="truncate">
              已选节点 <strong className="mono">{selectedCommit.shortHash}</strong>
            </span>
            <button className="icon-btn xs" onClick={onClearSelectedNode} title="取消选中">
              <X size={11} />
            </button>
          </div>
        )}

        {topology.inProgressOp && (
          <div className="dock-conflict-banner">
            <div className="btn-group">
              <AlertTriangle size={13} />
              <span>正在进行 {topology.inProgressOp}</span>
            </div>
            <div className="btn-group">
              <button
                className="btn-primary btn-xs"
                onClick={() =>
                  onExecute(
                    topology.inProgressOp === "merge"
                      ? "mergeContinue"
                      : topology.inProgressOp === "rebase"
                        ? "rebaseContinue"
                        : "cherryPickContinue"
                  )
                }
              >
                继续
              </button>
              <button
                className="btn-ghost btn-xs danger"
                onClick={() =>
                  onExecute(
                    topology.inProgressOp === "merge"
                      ? "mergeAbort"
                      : topology.inProgressOp === "rebase"
                        ? "rebaseAbort"
                        : "cherryPickAbort"
                  )
                }
              >
                中止
              </button>
            </div>
          </div>
        )}
      </div>

      <div className="dock-scroll">
        {COMMAND_GROUPS.map((group) => {
          const items = filtered.filter((c) => c.group === group);
          if (items.length === 0) return null;
          const isOpen = searching || openGroups[group];

          return (
            <div key={group} className="dock-group">
              <button className="dock-group-head" onClick={() => toggleGroup(group)}>
                {isOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                <span>{group}</span>
                <span className="dock-group-count">{items.length}</span>
              </button>

              {isOpen && (
                <div className="dock-group-items">
                  {items.map((spec) => {
                    const hasFields = Boolean(spec.fields && spec.fields.length > 0);
                    const isExpanded = expandedCmd === spec.id;
                    const isRunning = busyAction === spec.actionId;

                    return (
                      <div key={spec.id} className={`dock-cmd-card ${isExpanded ? "expanded" : ""}`}>
                        <div
                          className="dock-cmd-row"
                          onClick={() => {
                            if (hasFields) {
                              setExpandedCmd(isExpanded ? null : spec.id);
                            } else {
                              runSpec(spec);
                            }
                          }}
                        >
                          <div className="dock-cmd-info">
                            <div className="dock-cmd-top">
                              <span className={`dock-cmd-name ${spec.danger ? "text-danger" : ""}`}>
                                {spec.title}
                              </span>
                              <span className="dock-cmd-cli mono">{spec.cli}</span>
                            </div>
                            <div className="dock-cmd-hint">{spec.hint}</div>
                          </div>

                          <button
                            className={`dock-run-btn ${spec.danger ? "danger" : ""}`}
                            disabled={busyAction !== null}
                            onClick={(e) => {
                              e.stopPropagation();
                              if (hasFields && !isExpanded) {
                                setExpandedCmd(spec.id);
                              } else {
                                runSpec(spec);
                              }
                            }}
                            title={hasFields && !isExpanded ? "展开参数" : `执行 ${spec.cli}`}
                          >
                            {isRunning ? (
                              <Loader2 size={12} className="spin" />
                            ) : hasFields && !isExpanded ? (
                              <ChevronDown size={12} />
                            ) : (
                              <Play size={11} />
                            )}
                          </button>
                        </div>

                        {hasFields && isExpanded && (
                          <form
                            className="dock-cmd-form"
                            onSubmit={(e) => {
                              e.preventDefault();
                              runSpec(spec);
                            }}
                          >
                            {spec.fields!.map((field) => {
                              const val = getFieldVal(spec, field);
                              if (field.type === "checkbox") {
                                return (
                                  <label key={field.name} className="checkbox-row" style={{ fontSize: 12 }}>
                                    <input
                                      type="checkbox"
                                      checked={Boolean(val)}
                                      onChange={(e) => setFieldVal(spec.id, field.name, e.target.checked)}
                                    />
                                    <span>{field.label}</span>
                                  </label>
                                );
                              }
                              return (
                                <div key={field.name} className="field">
                                  <label>{field.label}</label>
                                  <input
                                    type="text"
                                    value={String(val ?? "")}
                                    placeholder={field.placeholder}
                                    onChange={(e) => setFieldVal(spec.id, field.name, e.target.value)}
                                  />
                                </div>
                              );
                            })}
                            <div className="dock-cmd-form-foot">
                              <button
                                type="button"
                                className="btn-ghost btn-xs"
                                onClick={() => setExpandedCmd(null)}
                              >
                                收起
                              </button>
                              <button
                                type="submit"
                                className={spec.danger ? "btn-danger btn-xs" : "btn-primary btn-xs"}
                                disabled={busyAction !== null}
                              >
                                {isRunning ? <Loader2 size={11} className="spin" /> : <Play size={11} />}
                                执行
                              </button>
                            </div>
                          </form>
                        )}

                        {inlineOutput && inlineOutput.cmdId === spec.id && (
                          <div className="dock-inline-output">
                            <div className="dock-inline-output-head">
                              <span>{inlineOutput.ok ? "输出" : "错误"}</span>
                              <button
                                className="icon-btn xs"
                                onClick={() => setInlineOutput(null)}
                              >
                                <X size={11} />
                              </button>
                            </div>
                            <pre className="mono">{inlineOutput.text}</pre>
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </aside>
  );
};
