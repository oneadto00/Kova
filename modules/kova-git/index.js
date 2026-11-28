// Kova Official Git Module
// Defines Git topology (centered mainline + file +n/-n stats) & full Git command execution.

function gitRead(args) {
  return kova.exec("git", args, { recordActivity: false });
}

function gitRun(args, title, stream = false) {
  const opts = { title, recordActivity: true, stream };
  return stream ? kova.execStream("git", args, opts) : kova.exec("git", args, opts);
}

function isGitRepository() {
  const res = gitRead(["rev-parse", "--is-inside-work-tree"]);
  return res.ok && res.stdout.trim() === "true";
}

function parseNumstatMap(args) {
  const res = gitRead(args);
  const map = {};
  if (!res.ok) return map;
  for (const line of res.stdout.split(/\r?\n/)) {
    if (!line.trim()) continue;
    const parts = line.split("\t");
    if (parts.length < 3) continue;
    const addRaw = parts[0].trim();
    const delRaw = parts[1].trim();
    const filePath = parts.slice(2).join("\t").trim();
    const binary = addRaw === "-" || delRaw === "-";
    map[filePath] = {
      additions: binary ? 0 : parseInt(addRaw, 10) || 0,
      deletions: binary ? 0 : parseInt(delRaw, 10) || 0,
      binary,
    };
  }
  return map;
}

function countUntrackedLines(path) {
  try {
    const content = kova.fs.readText(path, 256 * 1024);
    if (!content) return 0;
    return content.split(/\r?\n/).length;
  } catch {
    return 0;
  }
}

function parseStatusV2(raw) {
  let headBranch = null;
  let headOid = null;
  let upstream = null;
  let ahead = 0;
  let behind = 0;
  let detached = false;

  const staged = [];
  const unstaged = [];
  const untracked = [];
  const conflicted = [];

  const stagedStats = parseNumstatMap(["diff", "--cached", "--numstat"]);
  const unstagedStats = parseNumstatMap(["diff", "--numstat"]);

  const lines = raw.split(/\r?\n/);
  for (const line of lines) {
    if (!line) continue;
    if (line.startsWith("# branch.oid ")) {
      const val = line.slice("# branch.oid ".length).trim();
      headOid = val === "(initial)" ? null : val;
    } else if (line.startsWith("# branch.head ")) {
      const val = line.slice("# branch.head ".length).trim();
      if (val === "(detached)") {
        detached = true;
        headBranch = null;
      } else {
        headBranch = val;
      }
    } else if (line.startsWith("# branch.upstream ")) {
      upstream = line.slice("# branch.upstream ".length).trim();
    } else if (line.startsWith("# branch.ab ")) {
      const m = line.match(/\+(\d+)\s+-(\d+)/);
      if (m) {
        ahead = parseInt(m[1], 10);
        behind = parseInt(m[2], 10);
      }
    } else if (line.startsWith("? ")) {
      const path = line.slice(2);
      untracked.push({
        path,
        status: "?",
        kind: "untracked",
        additions: countUntrackedLines(path),
        deletions: 0,
        binary: false,
      });
    } else if (line.startsWith("1 ")) {
      const parts = line.split(" ");
      const xy = parts[1] || "..";
      const path = parts.slice(8).join(" ");
      const x = xy[0];
      const y = xy[1];
      if (x && x !== ".") {
        const st = stagedStats[path] || { additions: 0, deletions: 0, binary: false };
        staged.push({ path, status: x, kind: "staged", ...st });
      }
      if (y && y !== ".") {
        const st = unstagedStats[path] || { additions: 0, deletions: 0, binary: false };
        unstaged.push({ path, status: y, kind: "unstaged", ...st });
      }
    } else if (line.startsWith("2 ")) {
      const tabIdx = line.indexOf("\t");
      const left = tabIdx >= 0 ? line.slice(0, tabIdx) : line;
      const origPath = tabIdx >= 0 ? line.slice(tabIdx + 1) : null;
      const parts = left.split(" ");
      const xy = parts[1] || "..";
      const path = parts.slice(9).join(" ");
      const x = xy[0];
      const y = xy[1];
      if (x && x !== ".") {
        const st = stagedStats[path] || { additions: 0, deletions: 0, binary: false };
        staged.push({ path, origPath, status: x, kind: "staged", ...st });
      }
      if (y && y !== ".") {
        const st = unstagedStats[path] || { additions: 0, deletions: 0, binary: false };
        unstaged.push({ path, origPath, status: y, kind: "unstaged", ...st });
      }
    } else if (line.startsWith("u ")) {
      const parts = line.split(" ");
      const xy = parts[1] || "UU";
      const path = parts.slice(10).join(" ");
      conflicted.push({ path, status: xy, kind: "conflicted", additions: 0, deletions: 0, binary: false });
    }
  }

  let totalAdditions = 0;
  let totalDeletions = 0;
  for (const item of [...staged, ...unstaged, ...untracked]) {
    totalAdditions += item.additions || 0;
    totalDeletions += item.deletions || 0;
  }

  return {
    headBranch,
    headOid,
    detached,
    upstream,
    ahead,
    behind,
    changes: {
      staged,
      unstaged,
      untracked,
      conflicted,
      totalCount: staged.length + unstaged.length + untracked.length + conflicted.length,
      totalAdditions,
      totalDeletions,
    },
  };
}

function detectInProgressOp() {
  if (kova.fs.exists(".git/MERGE_HEAD")) return "merge";
  if (kova.fs.exists(".git/rebase-merge") || kova.fs.exists(".git/rebase-apply")) return "rebase";
  if (kova.fs.exists(".git/CHERRY_PICK_HEAD")) return "cherry-pick";
  return null;
}

function parseRemotes() {
  const res = gitRead(["remote", "-v"]);
  if (!res.ok) return [];
  const map = {};
  for (const line of res.stdout.split(/\r?\n/)) {
    const m = line.match(/^(\S+)\s+(\S+)\s+\((fetch|push)\)$/);
    if (!m) continue;
    const [, name, url, kind] = m;
    if (!map[name]) map[name] = { name, fetchUrl: "", pushUrl: "" };
    if (kind === "fetch") map[name].fetchUrl = url;
    if (kind === "push") map[name].pushUrl = url;
  }
  return Object.values(map);
}

function parseBranches() {
  const fmt = "%(refname:short)%1f%(refname)%1f%(HEAD)%1f%(objectname)%1f%(upstream:short)%1f%(upstream:track,nobracket)%1f%(contents:subject)";
  const res = gitRead(["for-each-ref", "--sort=-committerdate", `--format=${fmt}`, "refs/heads", "refs/remotes"]);
  if (!res.ok) return [];
  const branches = [];
  for (const line of res.stdout.split(/\r?\n/)) {
    if (!line.trim()) continue;
    const [name, fullName, headMark, oid, upstream, track, subject] = line.split("\x1f");
    if (!name || name.endsWith("/HEAD")) continue;
    const isRemote = fullName.startsWith("refs/remotes/");
    let ahead = 0;
    let behind = 0;
    if (track) {
      const am = track.match(/ahead (\d+)/);
      const bm = track.match(/behind (\d+)/);
      if (am) ahead = parseInt(am[1], 10);
      if (bm) behind = parseInt(bm[1], 10);
    }
    branches.push({
      name,
      fullName,
      isRemote,
      isHead: headMark === "*",
      oid,
      upstream: upstream || null,
      ahead,
      behind,
      subject: subject || "",
    });
  }
  return branches;
}

function parseTags() {
  const res = gitRead(["for-each-ref", "--sort=-creatordate", "--format=%(refname:short)%1f%(objectname)", "refs/tags"]);
  if (!res.ok) return [];
  const tags = [];
  for (const line of res.stdout.split(/\r?\n/)) {
    if (!line.trim()) continue;
    const [name, oid] = line.split("\x1f");
    if (name) tags.push({ name, oid });
  }
  return tags;
}

function parseStashes() {
  const res = gitRead(["stash", "list", "--format=%gd%x1f%gs%x1f%cr"]);
  if (!res.ok) return [];
  const stashes = [];
  let idx = 0;
  for (const line of res.stdout.split(/\r?\n/)) {
    if (!line.trim()) continue;
    const [ref, message, relativeTime] = line.split("\x1f");
    stashes.push({ index: idx++, ref, message: message || "", relativeTime: relativeTime || "" });
  }
  return stashes;
}

function parseRefDecorations(raw) {
  if (!raw || !raw.trim()) return [];
  const refs = [];
  for (const token of raw.split(",").map((s) => s.trim()).filter(Boolean)) {
    if (token.startsWith("HEAD -> ")) {
      refs.push({ kind: "head", name: token.slice("HEAD -> ".length).trim(), isHead: true });
    } else if (token === "HEAD") {
      refs.push({ kind: "detached", name: "HEAD", isHead: true });
    } else if (token.startsWith("tag: ")) {
      refs.push({ kind: "tag", name: token.slice(5).trim(), isHead: false });
    } else if (token.includes("/")) {
      if (token.endsWith("/HEAD")) continue;
      refs.push({ kind: "remote", name: token, isHead: false });
    } else {
      refs.push({ kind: "local", name: token, isHead: false });
    }
  }
  return refs;
}

function parseTopologyCommits(limit, branchFilter) {
  const args = ["log", "--topo-order"];
  if (branchFilter && branchFilter !== "__all__") {
    args.push(branchFilter);
  } else {
    args.push("--all");
  }
  args.push(`--max-count=${limit || 180}`);
  args.push("--format=%x1e%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%ar%x1f%at%x1f%s%x1f%D");

  const res = gitRead(args);
  if (!res.ok) return [];

  const commits = [];
  for (const rec of res.stdout.split("\x1e")) {
    if (!rec.trim()) continue;
    const fields = rec.replace(/\r?\n$/, "").split("\x1f");
    if (fields.length < 8) continue;
    const [hash, shortHash, parentsRaw, authorName, authorEmail, relativeTime, timestampRaw, subject, decorRaw] = fields;
    const parents = parentsRaw ? parentsRaw.trim().split(/\s+/).filter(Boolean) : [];
    commits.push({
      hash,
      shortHash,
      parents,
      authorName,
      authorEmail,
      relativeTime,
      timestamp: parseInt(timestampRaw, 10) || 0,
      subject,
      refs: parseRefDecorations(decorRaw || ""),
    });
  }
  return commits;
}

/**
 * Finds the mainline branch belonging to the earliest root commit (the first-created branch spine)
 * so the 3D topology renders it cleanly along the center vertical spine, with side branches
 * extending left & right from their exact fork points.
 */
function computeMainlineHashes(commits, branches, headOid) {
  if (commits.length === 0) return { mainlineBranch: null, mainlineHashes: [] };
  const byHash = {};
  for (const c of commits) byHash[c.hash] = c;

  // Locate earliest root commit (parents.length === 0 with smallest timestamp)
  const roots = commits.filter((c) => c.parents.length === 0);
  roots.sort((a, b) => a.timestamp - b.timestamp);
  const firstRootHash = roots[0] ? roots[0].hash : commits[commits.length - 1].hash;

  const traceFirstParent = (startOid) => {
    const chain = [];
    const seen = new Set();
    let cur = startOid;
    while (cur && byHash[cur] && !seen.has(cur)) {
      seen.add(cur);
      chain.push(cur);
      cur = byHash[cur].parents[0] || null;
    }
    return chain;
  };

  const localBranches = branches.filter((b) => !b.isRemote);
  // Candidate priority: main / master -> branch reaching earliest root -> HEAD -> first commit
  const rankedTips = [];
  const mainBranch = localBranches.find((b) => b.name === "main" || b.name === "master");
  if (mainBranch) rankedTips.push({ name: mainBranch.name, oid: mainBranch.oid });
  for (const b of localBranches) {
    if (!mainBranch || b.name !== mainBranch.name) {
      rankedTips.push({ name: b.name, oid: b.oid });
    }
  }
  if (headOid) rankedTips.push({ name: null, oid: headOid });
  rankedTips.push({ name: null, oid: commits[0].hash });

  for (const cand of rankedTips) {
    const chain = traceFirstParent(cand.oid);
    if (chain.length > 0 && chain[chain.length - 1] === firstRootHash) {
      return { mainlineBranch: cand.name, mainlineHashes: chain };
    }
  }

  const fallback = traceFirstParent(rankedTips[0].oid);
  return { mainlineBranch: rankedTips[0].name, mainlineHashes: fallback };
}

function readGitUserConfig() {
  const name = gitRead(["config", "user.name"]).stdout.trim();
  const email = gitRead(["config", "user.email"]).stdout.trim();
  return { name, email };
}

function queryTopology(params) {
  if (!isGitRepository()) {
    return {
      isRepo: false,
      hasCommits: false,
      headBranch: null,
      headOid: null,
      detached: false,
      upstream: null,
      ahead: 0,
      behind: 0,
      inProgressOp: null,
      mainlineBranch: null,
      mainlineHashes: [],
      remotes: [],
      branches: [],
      tags: [],
      stashes: [],
      changes: {
        staged: [],
        unstaged: [],
        untracked: [],
        conflicted: [],
        totalCount: 0,
        totalAdditions: 0,
        totalDeletions: 0,
      },
      commits: [],
      userConfig: readGitUserConfig(),
    };
  }

  const statusRes = gitRead(["status", "--porcelain=v2", "--branch", "-uall"]);
  const status = parseStatusV2(statusRes.ok ? statusRes.stdout : "");
  const remotes = parseRemotes();
  const branches = parseBranches();
  const tags = parseTags();
  const stashes = parseStashes();
  const commits = parseTopologyCommits(params.limit || 180, params.branchFilter || "__all__");
  const { mainlineBranch, mainlineHashes } = computeMainlineHashes(commits, branches, status.headOid);

  return {
    isRepo: true,
    hasCommits: commits.length > 0,
    headBranch: status.headBranch,
    headOid: status.headOid,
    detached: status.detached,
    upstream: status.upstream,
    ahead: status.ahead,
    behind: status.behind,
    inProgressOp: detectInProgressOp(),
    mainlineBranch,
    mainlineHashes,
    remotes,
    branches,
    tags,
    stashes,
    changes: status.changes,
    commits,
    userConfig: readGitUserConfig(),
  };
}

function queryFileDiff(params) {
  const path = params.path;
  if (!path) return { path: "", diff: "", isUntracked: false };

  if (params.kind === "untracked") {
    let content = "";
    try {
      content = kova.fs.readText(path, 256 * 1024);
    } catch (e) {
      return { path, diff: `无法读取文件：${e}`, isUntracked: true };
    }
    const lines = content.split(/\r?\n/);
    const pseudo = [
      `diff --git a/${path} b/${path}`,
      "new file mode 100644",
      "--- /dev/null",
      `+++ b/${path}`,
      `@@ -0,0 +1,${lines.length} @@`,
      ...lines.map((l) => `+${l}`),
    ].join("\n");
    return { path, diff: pseudo, isUntracked: true };
  }

  const args = ["diff"];
  if (params.staged) args.push("--cached");
  args.push("--", path);
  const res = gitRead(args);
  return {
    path,
    diff: res.stdout || "(无文本差异或二进制文件)",
    isUntracked: false,
  };
}

function queryCommitDetail(params) {
  const hash = params.hash;
  if (!hash) return null;

  const metaRes = gitRead([
    "show",
    "--no-patch",
    "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%ai%x1f%ar%x1f%s%x1f%b",
    hash,
  ]);
  if (!metaRes.ok) return null;

  const [fullHash, shortHash, parentsRaw, authorName, authorEmail, dateIso, relativeTime, subject, body] =
    metaRes.stdout.split("\x1f");

  const statusRes = gitRead(["diff-tree", "--no-commit-id", "--name-status", "-r", "--root", hash]);
  const numstatMap = parseNumstatMap(["diff-tree", "--no-commit-id", "--numstat", "-r", "--root", hash]);

  const files = [];
  let totalAdditions = 0;
  let totalDeletions = 0;

  if (statusRes.ok) {
    for (const line of statusRes.stdout.split(/\r?\n/)) {
      if (!line.trim()) continue;
      const parts = line.split("\t");
      if (parts.length >= 2) {
        const path = parts[parts.length - 1];
        const origPath = parts.length >= 3 ? parts[1] : null;
        const stat = numstatMap[path] || { additions: 0, deletions: 0, binary: false };
        totalAdditions += stat.additions;
        totalDeletions += stat.deletions;
        files.push({
          status: parts[0],
          path,
          origPath,
          additions: stat.additions,
          deletions: stat.deletions,
          binary: stat.binary,
        });
      }
    }
  }

  let diff = "";
  const selectedFile = params.filePath || (files[0] ? files[0].path : null);
  if (selectedFile) {
    const d = gitRead(["show", "--format=", hash, "--", selectedFile]);
    diff = d.stdout || "";
  }

  return {
    hash: fullHash,
    shortHash,
    parents: parentsRaw ? parentsRaw.trim().split(/\s+/).filter(Boolean) : [],
    authorName,
    authorEmail,
    dateIso,
    relativeTime,
    subject,
    body: (body || "").trim(),
    files,
    totalAdditions,
    totalDeletions,
    selectedFile,
    diff,
  };
}

exports.query = function (name, params = {}) {
  switch (name) {
    case "topology":
      return queryTopology(params);
    case "diff":
      return queryFileDiff(params);
    case "commitDetail":
      return queryCommitDetail(params);
    default:
      throw new Error(`Unknown git query: ${name}`);
  }
};

function wrapResult(out, successMsg) {
  return {
    ok: out.ok,
    summary: out.ok ? successMsg : (out.stderr.trim() || out.stdout.trim() || "Git 命令执行失败"),
    stdout: out.stdout,
    stderr: out.stderr,
    runId: out.runId,
  };
}

exports.actions = {
  initRepo({ input = {} }) {
    const branch = (input.defaultBranch || "main").trim() || "main";
    let init = gitRun(["init", "-b", branch], `初始化 Git 仓库 (${branch})`);
    if (!init.ok) init = gitRun(["init"], "初始化 Git 仓库");
    if (!init.ok) return wrapResult(init, "");

    const remoteUrl = (input.remoteUrl || "").trim();
    const remoteName = (input.remoteName || "origin").trim() || "origin";
    if (remoteUrl) {
      const add = gitRun(["remote", "add", remoteName, remoteUrl], `关联云端仓库 ${remoteName}`);
      if (!add.ok) return wrapResult(add, "");
    }

    if (input.initialCommit) {
      const addAll = gitRun(["add", "-A"], "暂存项目全部文件");
      if (!addAll.ok) return wrapResult(addAll, "");
      const msg = (input.commitMessage || "Initial commit").trim() || "Initial commit";
      const commit = gitRun(["commit", "-m", msg], "创建首次提交");
      if (!commit.ok) return wrapResult(commit, "");
    }

    return {
      ok: true,
      summary: remoteUrl
        ? `已初始化仓库 (${branch}) 并链接云端 ${remoteName}`
        : `已初始化 Git 仓库 (${branch})`,
      stdout: init.stdout,
      stderr: init.stderr,
      runId: init.runId,
    };
  },

  stage({ input = {} }) {
    const paths = input.paths || [];
    if (paths.length === 0) return { ok: true, summary: "无文件需要暂存", stdout: "", stderr: "" };
    return wrapResult(gitRun(["add", "--", ...paths], `暂存 ${paths.length} 个文件`), `已暂存 ${paths.length} 个文件`);
  },

  stageAll() {
    return wrapResult(gitRun(["add", "-A"], "暂存全部更改"), "已暂存全部更改");
  },

  unstage({ input = {} }) {
    const paths = input.paths || [];
    if (paths.length === 0) return { ok: true, summary: "无文件需要取消暂存", stdout: "", stderr: "" };
    const hasHead = gitRead(["rev-parse", "--verify", "HEAD"]).ok;
    const args = hasHead ? ["reset", "HEAD", "--", ...paths] : ["rm", "--cached", "--", ...paths];
    return wrapResult(gitRun(args, `取消暂存 ${paths.length} 个文件`), `已取消暂存 ${paths.length} 个文件`);
  },

  unstageAll() {
    const hasHead = gitRead(["rev-parse", "--verify", "HEAD"]).ok;
    const args = hasHead ? ["reset", "HEAD"] : ["rm", "-r", "--cached", "."];
    return wrapResult(gitRun(args, "取消全部暂存"), "已取消全部暂存");
  },

  discard({ input = {} }) {
    const path = input.path;
    if (!path) return { ok: false, summary: "缺少文件路径", stdout: "", stderr: "" };
    if (input.kind === "untracked") {
      kova.fs.remove(path);
      return { ok: true, summary: `已删除未跟踪文件 ${path}`, stdout: "", stderr: "" };
    }
    return wrapResult(gitRun(["checkout", "--", path], `丢弃 ${path} 的修改`), `已丢弃 ${path} 的修改`);
  },

  discardAll() {
    return wrapResult(gitRun(["checkout", "--", "."], "丢弃全部未暂存修改"), "已丢弃全部未暂存修改");
  },

  cleanUntracked() {
    return wrapResult(gitRun(["clean", "-fd"], "清理全部未跟踪文件与目录"), "已清理全部未跟踪文件");
  },

  commit({ input = {} }) {
    const message = (input.message || "").trim();
    if (!message && !input.amend) {
      return { ok: false, summary: "提交说明不能为空", stdout: "", stderr: "提交说明不能为空" };
    }
    if (input.stageAllFirst) {
      const add = gitRun(["add", "-A"], "暂存全部更改");
      if (!add.ok) return wrapResult(add, "");
    }
    const args = ["commit"];
    if (input.amend) args.push("--amend");
    if (message) {
      args.push("-m", message);
      if (input.description && input.description.trim()) {
        args.push("-m", input.description.trim());
      }
    } else if (input.amend) {
      args.push("--no-edit");
    }
    return wrapResult(gitRun(args, input.amend ? "追加修改上次提交 (Amend)" : `提交: ${message.slice(0, 48)}`), "提交成功");
  },

  createBranch({ input = {} }) {
    const name = (input.name || "").trim();
    if (!name) return { ok: false, summary: "请输入分支名称", stdout: "", stderr: "" };
    const startPoint = (input.startPoint || "").trim();
    const shouldCheckout = input.checkout !== false;
    const args = shouldCheckout ? ["checkout", "-b", name] : ["branch", name];
    if (startPoint) args.push(startPoint);
    return wrapResult(
      gitRun(args, shouldCheckout ? `新建并切换到分支 ${name}` : `新建分支 ${name}`),
      shouldCheckout ? `已创建并切换到 ${name}` : `已创建分支 ${name}`
    );
  },

  checkout({ input = {} }) {
    const target = (input.target || "").trim();
    if (!target) return { ok: false, summary: "缺少检出目标", stdout: "", stderr: "" };
    if (input.isRemote && target.includes("/")) {
      const localName = target.slice(target.indexOf("/") + 1);
      const out = gitRun(["checkout", "-t", target], `检出远端分支 ${localName}`);
      if (out.ok) return wrapResult(out, `已切换并跟踪分支 ${localName}`);
    }
    return wrapResult(gitRun(["checkout", target], `切换到 ${target}`), `已切换到 ${target}`);
  },

  renameBranch({ input = {} }) {
    const newName = (input.newName || "").trim();
    const oldName = (input.oldName || "").trim();
    if (!newName) return { ok: false, summary: "请输入新的分支名", stdout: "", stderr: "" };
    const args = oldName ? ["branch", "-m", oldName, newName] : ["branch", "-m", newName];
    return wrapResult(gitRun(args, `重命名分支为 ${newName}`), `已重命名分支为 ${newName}`);
  },

  deleteBranch({ input = {} }) {
    const name = (input.name || "").trim();
    if (!name) return { ok: false, summary: "缺少分支名", stdout: "", stderr: "" };
    const flag = input.force ? "-D" : "-d";
    return wrapResult(gitRun(["branch", flag, name], `删除分支 ${name}`), `已删除分支 ${name}`);
  },

  deleteRemoteBranch({ input = {} }) {
    const remote = (input.remote || "origin").trim() || "origin";
    const branch = (input.branch || "").trim();
    if (!branch) return { ok: false, summary: "请输入云端分支名", stdout: "", stderr: "" };
    return wrapResult(
      gitRun(["push", remote, "--delete", branch], `删除云端分支 ${remote}/${branch}`, true),
      `已删除云端分支 ${remote}/${branch}`
    );
  },

  merge({ input = {} }) {
    const target = (input.target || "").trim();
    if (!target) return { ok: false, summary: "缺少合并目标", stdout: "", stderr: "" };
    const args = ["merge"];
    if (input.noFf) args.push("--no-ff");
    args.push(target);
    return wrapResult(gitRun(args, `合并 ${target} 到当前分支`), `已合并 ${target}`);
  },

  mergeContinue() {
    return wrapResult(gitRun(["merge", "--continue"], "继续合并"), "合并已完成");
  },

  mergeAbort() {
    return wrapResult(gitRun(["merge", "--abort"], "中止合并"), "已中止合并");
  },

  rebase({ input = {} }) {
    const target = (input.target || "").trim();
    if (!target) return { ok: false, summary: "缺少变基目标", stdout: "", stderr: "" };
    return wrapResult(gitRun(["rebase", target], `变基当前分支到 ${target}`), `已变基到 ${target}`);
  },

  rebaseContinue() {
    return wrapResult(gitRun(["rebase", "--continue"], "继续变基"), "变基已继续");
  },

  rebaseAbort() {
    return wrapResult(gitRun(["rebase", "--abort"], "中止变基"), "已中止变基");
  },

  rebaseSkip() {
    return wrapResult(gitRun(["rebase", "--skip"], "跳过当前变基提交"), "已跳过当前提交");
  },

  cherryPick({ input = {} }) {
    const hash = (input.hash || "").trim();
    if (!hash) return { ok: false, summary: "缺少提交哈希", stdout: "", stderr: "" };
    return wrapResult(gitRun(["cherry-pick", hash], `拣选提交 ${hash.slice(0, 7)}`), `已拣选提交 ${hash.slice(0, 7)}`);
  },

  cherryPickContinue() {
    return wrapResult(gitRun(["cherry-pick", "--continue"], "继续拣选"), "拣选已完成");
  },

  cherryPickAbort() {
    return wrapResult(gitRun(["cherry-pick", "--abort"], "中止拣选"), "已中止拣选");
  },

  revertCommit({ input = {} }) {
    const hash = (input.hash || "").trim();
    if (!hash) return { ok: false, summary: "缺少提交哈希", stdout: "", stderr: "" };
    return wrapResult(gitRun(["revert", "--no-edit", hash], `撤销提交 ${hash.slice(0, 7)}`), `已生成撤销提交 (${hash.slice(0, 7)})`);
  },

  resetTo({ input = {} }) {
    const hash = (input.hash || "HEAD").trim();
    const mode = ["soft", "mixed", "hard"].includes(input.mode) ? input.mode : "mixed";
    return wrapResult(gitRun(["reset", `--${mode}`, hash], `Reset (--${mode}) -> ${hash.slice(0, 7)}`), `已重置 (--${mode}) 至 ${hash.slice(0, 7)}`);
  },

  createTag({ input = {} }) {
    const name = (input.name || "").trim();
    const target = (input.target || "").trim();
    const message = (input.message || "").trim();
    if (!name) return { ok: false, summary: "请输入标签名称", stdout: "", stderr: "" };
    const args = message ? ["tag", "-a", name, "-m", message] : ["tag", name];
    if (target) args.push(target);
    return wrapResult(gitRun(args, `创建标签 ${name}`), `已创建标签 ${name}`);
  },

  deleteTag({ input = {} }) {
    const name = (input.name || "").trim();
    if (!name) return { ok: false, summary: "请输入要删除的标签名", stdout: "", stderr: "" };
    return wrapResult(gitRun(["tag", "-d", name], `删除标签 ${name}`), `已删除标签 ${name}`);
  },

  pushTags({ input = {} }) {
    const remote = (input.remote || "origin").trim() || "origin";
    return wrapResult(gitRun(["push", remote, "--tags", "--progress"], `推送标签到 ${remote}`, true), "已推送全部标签");
  },

  addRemote({ input = {} }) {
    const name = (input.name || "origin").trim() || "origin";
    const url = (input.url || "").trim();
    if (!url) return { ok: false, summary: "请输入云端仓库地址", stdout: "", stderr: "" };
    const existing = parseRemotes().find((r) => r.name === name);
    const args = existing ? ["remote", "set-url", name, url] : ["remote", "add", name, url];
    return wrapResult(gitRun(args, existing ? `更新远端仓库 ${name}` : `链接云端仓库 ${name}`), existing ? `已更新远端 ${name}` : `已链接云端仓库 ${name}`);
  },

  removeRemote({ input = {} }) {
    const name = (input.name || "").trim();
    if (!name) return { ok: false, summary: "缺少远端名称", stdout: "", stderr: "" };
    return wrapResult(gitRun(["remote", "remove", name], `移除远端仓库 ${name}`), `已移除远端 ${name}`);
  },

  testRemote({ input = {} }) {
    const name = (input.name || "origin").trim();
    return wrapResult(gitRun(["ls-remote", "--heads", name], `测试云端连通性 (${name})`, true), `云端仓库 ${name} 连接正常`);
  },

  fetch({ input = {} }) {
    const args = ["fetch", "--all", "--prune", "--progress"];
    if (input.remote) args.splice(1, 1, input.remote);
    return wrapResult(gitRun(args, "获取远端更新 (Fetch)", true), "已同步云端最新引用");
  },

  pull({ input = {} }) {
    const args = ["pull", "--progress"];
    if (input.rebase) args.push("--rebase");
    if (input.remote) args.push(input.remote);
    if (input.branch) args.push(input.branch);
    return wrapResult(gitRun(args, input.rebase ? "变基拉取 (Pull --rebase)" : "拉取远端更新 (Pull)", true), "拉取完成");
  },

  push({ input = {} }) {
    const statusRes = gitRead(["status", "--porcelain=v2", "--branch"]);
    const status = parseStatusV2(statusRes.ok ? statusRes.stdout : "");
    const remotes = parseRemotes();
    const remote = (input.remote || (remotes[0] ? remotes[0].name : "origin")).trim();
    const branch = (input.branch || status.headBranch || "").trim();

    const args = ["push", "--progress"];
    if (input.forceWithLease) args.push("--force-with-lease");
    if (input.setUpstream || !status.upstream) {
      if (remote && branch) args.push("-u", remote, branch);
    } else if (remote) {
      args.push(remote);
      if (branch) args.push(branch);
    }
    return wrapResult(gitRun(args, `推送 ${branch || "当前分支"} 到 ${remote}`, true), `推送成功 (${remote}/${branch})`);
  },

  stashSave({ input = {} }) {
    const msg = (input.message || "").trim();
    const args = ["stash", "push", "-u"];
    if (msg) args.push("-m", msg);
    return wrapResult(gitRun(args, msg ? `储藏更改: ${msg}` : "储藏当前更改 (Stash)"), "已储藏工作区更改");
  },

  stashPop({ input = {} }) {
    const ref = (input.ref || "stash@{0}").trim();
    return wrapResult(gitRun(["stash", "pop", ref], `恢复并移除储藏 ${ref}`), `已恢复储藏 ${ref}`);
  },

  stashApply({ input = {} }) {
    const ref = (input.ref || "stash@{0}").trim();
    return wrapResult(gitRun(["stash", "apply", ref], `应用储藏 ${ref}`), `已应用储藏 ${ref}`);
  },

  stashDrop({ input = {} }) {
    const ref = (input.ref || "stash@{0}").trim();
    return wrapResult(gitRun(["stash", "drop", ref], `删除储藏 ${ref}`), `已删除储藏 ${ref}`);
  },

  reflog({ input = {} }) {
    const limit = Number(input.limit) || 20;
    return wrapResult(gitRun(["reflog", "-n", String(limit), "--date=relative"], `查看操作历史 (reflog -n ${limit})`), "已读取操作历史");
  },

  blame({ input = {} }) {
    const path = (input.path || "").trim();
    if (!path) return { ok: false, summary: "请输入项目内文件路径", stdout: "", stderr: "" };
    return wrapResult(gitRun(["blame", "--date=short", "--", path], `追溯文件作者 (${path})`), `已完成 ${path} 逐行追溯`);
  },

  gc() {
    return wrapResult(gitRun(["gc", "--auto"], "优化压缩仓库对象 (git gc)", true), "仓库维护优化完成");
  },

  setIdentity({ input = {} }) {
    const name = (input.name || "").trim();
    const email = (input.email || "").trim();
    if (!name && !email) return { ok: false, summary: "请至少填写姓名或邮箱", stdout: "", stderr: "" };
    let last = { ok: true, stdout: "", stderr: "", runId: undefined };
    if (name) {
      last = gitRun(["config", "user.name", name], `设置提交者姓名: ${name}`);
      if (!last.ok) return wrapResult(last, "");
    }
    if (email) {
      last = gitRun(["config", "user.email", email], `设置提交者邮箱: ${email}`);
      if (!last.ok) return wrapResult(last, "");
    }
    return wrapResult(last, "已更新当前仓库提交者身份");
  },

  runCustomGit({ input = {} }) {
    const raw = (input.command || "").trim();
    if (!raw) return { ok: false, summary: "请输入 Git 子命令", stdout: "", stderr: "" };
    const normalized = raw.startsWith("git ") ? raw.slice(4).trim() : raw;
    const args = splitArgs(normalized);
    if (args.length === 0) return { ok: false, summary: "请输入有效的 Git 参数", stdout: "", stderr: "" };
    return wrapResult(gitRun(args, `git ${normalized}`, true), `git ${normalized} 执行成功`);
  },
};

function splitArgs(input) {
  const args = [];
  let cur = "";
  let quote = null;
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (quote) {
      if (ch === quote) quote = null;
      else if (ch === "\\" && quote === '"' && i + 1 < input.length) cur += input[++i];
      else cur += ch;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (/\s/.test(ch)) {
      if (cur.length > 0) {
        args.push(cur);
        cur = "";
      }
    } else {
      cur += ch;
    }
  }
  if (cur.length > 0) args.push(cur);
  return args;
}
