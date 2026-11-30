// Kova Git, Worktree & Zero-Pollution Polymorphic Change Review (L2 QuickJS Module)
// Never touches ~/.gitconfig, ~/.ssh/config, or runs `git checkout` for historic document diffs.

"use strict";

function safeJson(raw, fallback) {
  try {
    return JSON.parse(raw);
  } catch (_) {
    return fallback;
  }
}

function runGit(args) {
  const res = safeJson(KovaHost.exec("git", JSON.stringify(args)), {
    ok: false,
    error: "git exec failed",
  });
  return res;
}

function requireGitOk(args, context) {
  const res = runGit(args);
  if (!res.ok) {
    throw new Error(
      (context || "git command") +
        " failed: " +
        (res.error || res.stderr || "exitCode=" + res.exitCode)
    );
  }
  return res.stdout || "";
}

function fileExtension(path) {
  if (!path) return "";
  const base = path.split("/").pop() || "";
  const idx = base.lastIndexOf(".");
  return idx > 0 ? base.slice(idx + 1).toLowerCase() : "";
}

const DELEGATED_DOC_EXTS = {
  docx: true,
  odt: true,
  xlsx: true,
  xls: true,
  ods: true,
  pptx: true,
  pdf: true,
  json: true,
  yaml: true,
  yml: true,
  toml: true,
  csv: true,
  tsv: true,
};

function parsePorcelainV2(stdout) {
  const lines = stdout.split(/\r?\n/);
  const status = {
    headOid: null,
    branch: null,
    detached: false,
    upstream: null,
    ahead: 0,
    behind: 0,
    staged: [],
    unstaged: [],
    untracked: [],
    conflicts: [],
    clean: true,
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (!line) continue;
    if (line.startsWith("# branch.oid ")) {
      const oid = line.slice("# branch.oid ".length).trim();
      status.headOid = oid === "(initial)" ? null : oid;
    } else if (line.startsWith("# branch.head ")) {
      const head = line.slice("# branch.head ".length).trim();
      if (head === "(detached)") {
        status.detached = true;
        status.branch = null;
      } else {
        status.branch = head;
      }
    } else if (line.startsWith("# branch.upstream ")) {
      status.upstream = line.slice("# branch.upstream ".length).trim();
    } else if (line.startsWith("# branch.ab ")) {
      const m = line.match(/\+(\d+)\s+-(\d+)/);
      if (m) {
        status.ahead = parseInt(m[1], 10);
        status.behind = parseInt(m[2], 10);
      }
    } else if (line.startsWith("1 ")) {
      // Ordinary changed entry: `1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>`
      const parts = line.split(" ");
      const xy = parts[1] || "..";
      const filePath = parts.slice(8).join(" ");
      if (xy[0] !== ".") status.staged.push({ path: filePath, code: xy[0] });
      if (xy[1] !== ".") status.unstaged.push({ path: filePath, code: xy[1] });
    } else if (line.startsWith("2 ")) {
      // Renamed/copied entry: `2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <Xscore> <path>\t<origPath>`
      const tabIdx = line.indexOf("\t");
      const leftPart = tabIdx >= 0 ? line.slice(0, tabIdx) : line;
      const origPath = tabIdx >= 0 ? line.slice(tabIdx + 1) : null;
      const parts = leftPart.split(" ");
      const xy = parts[1] || "..";
      const filePath = parts.slice(9).join(" ");
      if (xy[0] !== ".") status.staged.push({ path: filePath, origPath: origPath, code: xy[0] });
      if (xy[1] !== ".") status.unstaged.push({ path: filePath, origPath: origPath, code: xy[1] });
    } else if (line.startsWith("u ")) {
      // Unmerged entry: `u <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>`
      const parts = line.split(" ");
      const xy = parts[1] || "UU";
      const filePath = parts.slice(10).join(" ");
      status.conflicts.push({ path: filePath, code: xy });
    } else if (line.startsWith("? ")) {
      status.untracked.push(line.slice(2));
    }
  }

  status.clean =
    status.staged.length === 0 &&
    status.unstaged.length === 0 &&
    status.untracked.length === 0 &&
    status.conflicts.length === 0;

  return status;
}

function parseWorktreePorcelain(stdout) {
  const blocks = stdout.trim().split(/\r?\n\r?\n/);
  const list = [];
  for (let i = 0; i < blocks.length; i++) {
    const block = blocks[i].trim();
    if (!block) continue;
    const wt = {
      path: null,
      head: null,
      branch: null,
      detached: false,
      bare: false,
      locked: false,
      prunable: false,
    };
    const lines = block.split(/\r?\n/);
    for (let j = 0; j < lines.length; j++) {
      const l = lines[j];
      if (l.startsWith("worktree ")) wt.path = l.slice("worktree ".length).trim();
      else if (l.startsWith("HEAD ")) wt.head = l.slice("HEAD ".length).trim();
      else if (l.startsWith("branch ")) {
        wt.branch = l.slice("branch ".length).trim().replace(/^refs\/heads\//, "");
      } else if (l === "detached") wt.detached = true;
      else if (l === "bare") wt.bare = true;
      else if (l.startsWith("locked")) wt.locked = true;
      else if (l.startsWith("prunable")) wt.prunable = true;
    }
    if (wt.path) list.push(wt);
  }
  return list;
}

function parseUnifiedDiffHunks(diffText) {
  const lines = diffText.split(/\r?\n/);
  const hunks = [];
  let current = null;
  let currentFile = null;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.startsWith("+++ b/")) {
      currentFile = line.slice(6);
      continue;
    }
    const hm = line.match(/^@@\s+-(\d+)(?:,(\d+))?\s+\+(\d+)(?:,(\d+))?\s+@@(.*)$/);
    if (hm) {
      current = {
        oldStart: parseInt(hm[1], 10),
        oldLines: hm[2] !== undefined ? parseInt(hm[2], 10) : 1,
        newStart: parseInt(hm[3], 10),
        newLines: hm[4] !== undefined ? parseInt(hm[4], 10) : 1,
        lines: currentFile ? ["@@ " + currentFile + " " + line] : [line],
      };
      hunks.push(current);
      continue;
    }
    if (current && (line.startsWith("+") || line.startsWith("-") || line.startsWith(" ") || line.startsWith("\\"))) {
      if (!line.startsWith("+++") && !line.startsWith("---")) {
        current.lines.push(line);
      }
    }
  }
  return hunks;
}

function parseNumstat(stdout) {
  const stats = [];
  let totalAdded = 0;
  let totalDeleted = 0;
  const lines = stdout.trim().split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (!line) continue;
    const parts = line.split("\t");
    if (parts.length < 3) continue;
    const binary = parts[0] === "-" && parts[1] === "-";
    const added = binary ? 0 : parseInt(parts[0], 10) || 0;
    const deleted = binary ? 0 : parseInt(parts[1], 10) || 0;
    totalAdded += added;
    totalDeleted += deleted;
    stats.push({
      path: parts.slice(2).join("\t"),
      added: added,
      deleted: deleted,
      binary: binary,
    });
  }
  return { files: stats, totalAdded: totalAdded, totalDeleted: totalDeleted };
}

globalThis.gitStatus = function () {
  const out = requireGitOk(["status", "--porcelain=v2", "-b", "-uall"], "git status");
  return parsePorcelainV2(out);
};

globalThis.gitTopology = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const limit = Math.max(1, Math.min(200, Number(params.limit || 30)));
  const statusOut = runGit(["status", "--porcelain=v2", "-b"]);
  const status = statusOut.ok ? parsePorcelainV2(statusOut.stdout || "") : null;

  const logRes = runGit([
    "log",
    "--all",
    "--date-order",
    "--max-count=" + limit,
    "--format=%H%x1f%h%x1f%P%x1f%D%x1f%an%x1f%at%x1f%s",
  ]);
  const commits = [];
  const nodes = [];
  const edges = [];
  const nodeIds = {};

  if (logRes.ok && logRes.stdout) {
    const lines = logRes.stdout.trim().split(/\r?\n/);
    for (let i = 0; i < lines.length; i++) {
      if (!lines[i]) continue;
      const f = lines[i].split("\x1f");
      const hash = f[0];
      const shortHash = f[1];
      const parents = (f[2] || "").trim() ? f[2].trim().split(" ") : [];
      const refs = (f[3] || "")
        .split(",")
        .map((r) => r.trim())
        .filter(Boolean);
      const author = f[4] || "";
      const timestamp = parseInt(f[5] || "0", 10) || 0;
      const subject = f[6] || "";
      const isHead = status && status.headOid === hash;

      commits.push({
        hash: hash,
        shortHash: shortHash,
        parents: parents,
        refs: refs,
        author: author,
        timestamp: timestamp,
        subject: subject,
      });

      const nodeId = "commit:" + shortHash;
      nodeIds[hash] = nodeId;
      nodes.push({
        id: nodeId,
        label: shortHash + " " + subject.slice(0, 48),
        kind: isHead ? "head-commit" : "commit",
        status: isHead ? "head" : refs.length > 0 ? "ref" : "commit",
      });
    }

    for (let i = 0; i < commits.length; i++) {
      const c = commits[i];
      const fromId = nodeIds[c.hash];
      for (let p = 0; p < c.parents.length; p++) {
        const parentNode = nodeIds[c.parents[p]];
        if (parentNode) {
          edges.push({
            from: fromId,
            to: parentNode,
            label: p === 0 ? "parent" : "merge-parent",
            status: "commit",
          });
        }
      }
    }
  }

  // Branches
  const branchRes = runGit(["branch", "--format=%(refname:short)%09%(objectname:short)%09%(HEAD)"]);
  const branches = [];
  if (branchRes.ok && branchRes.stdout) {
    const lines = branchRes.stdout.trim().split(/\r?\n/);
    for (let i = 0; i < lines.length; i++) {
      if (!lines[i]) continue;
      const p = lines[i].split("\t");
      const b = { name: p[0], targetShort: p[1], current: p[2] === "*" };
      branches.push(b);
      const bId = "branch:" + b.name;
      nodes.push({
        id: bId,
        label: b.name,
        kind: "branch",
        status: b.current ? "active" : "branch",
      });
      if (b.targetShort) {
        edges.push({
          from: bId,
          to: "commit:" + b.targetShort,
          label: "points-to",
          status: b.current ? "active" : "branch",
        });
      }
    }
  }

  // Worktrees
  const wtRes = runGit(["worktree", "list", "--porcelain"]);
  const worktrees = wtRes.ok ? parseWorktreePorcelain(wtRes.stdout || "") : [];
  for (let i = 0; i < worktrees.length; i++) {
    const wt = worktrees[i];
    const wtId = "worktree:" + i;
    nodes.push({
      id: wtId,
      label: (wt.branch || "detached") + " @ " + wt.path.split("/").pop(),
      kind: "worktree",
      status: i === 0 ? "primary" : "linked",
    });
    if (wt.head && nodeIds[wt.head]) {
      edges.push({
        from: wtId,
        to: nodeIds[wt.head],
        label: "worktree",
        status: "worktree",
      });
    }
  }

  return {
    status: status,
    branches: branches,
    worktrees: worktrees,
    commits: commits,
    topology: {
      kind: "topologyGraph",
      title: "Git Branch, Commit & Worktree Topology",
      nodes: nodes,
      edges: edges,
    },
  };
};

globalThis.gitStage = function (ctx) {
  const paths = (ctx && ctx.params && ctx.params.paths) || [];
  if (!Array.isArray(paths) || paths.length === 0) {
    throw new Error("paths must be a non-empty array");
  }
  requireGitOk(["add", "--"].concat(paths.map(String)), "git stage");
  return { ok: true, staged: paths, status: globalThis.gitStatus() };
};

globalThis.gitUnstage = function (ctx) {
  const paths = (ctx && ctx.params && ctx.params.paths) || [];
  if (!Array.isArray(paths) || paths.length === 0) {
    throw new Error("paths must be a non-empty array");
  }
  const strPaths = paths.map(String);
  let res = runGit(["restore", "--staged", "--"].concat(strPaths));
  if (!res.ok) {
    res = runGit(["rm", "--cached", "--"].concat(strPaths));
  }
  if (!res.ok) {
    throw new Error("git unstage failed: " + (res.stderr || res.error));
  }
  return { ok: true, unstaged: paths, status: globalThis.gitStatus() };
};

globalThis.gitCommit = function (ctx) {
  const msg = String((ctx && ctx.params && ctx.params.message) || "").trim();
  if (!msg) throw new Error("commit message must be non-empty");
  const out = requireGitOk(["commit", "-m", msg], "git commit");
  const oid = requireGitOk(["rev-parse", "HEAD"], "git rev-parse HEAD").trim();
  return { ok: true, commitOid: oid, output: out.trim() };
};

globalThis.gitFetch = function (ctx) {
  const remote = ctx && ctx.params && ctx.params.remote;
  const args = remote ? ["fetch", String(remote)] : ["fetch", "--all"];
  const out = requireGitOk(args, "git fetch");
  return { ok: true, output: out.trim() };
};

globalThis.gitPull = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const args = ["pull"];
  if (params.remote) args.push(String(params.remote));
  if (params.branch) args.push(String(params.branch));
  const out = requireGitOk(args, "git pull");
  return { ok: true, output: out.trim() };
};

globalThis.gitPush = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const args = ["push"];
  if (params.remote) args.push(String(params.remote));
  if (params.branch) args.push(String(params.branch));
  const out = requireGitOk(args, "git push");
  return { ok: true, output: out.trim() };
};

globalThis.gitPushForce = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const withLease = params.withLease !== false;
  const args = ["push", withLease ? "--force-with-lease" : "--force"];
  if (params.remote) args.push(String(params.remote));
  if (params.branch) args.push(String(params.branch));
  const out = requireGitOk(args, "git force push");
  return { ok: true, force: true, withLease: withLease, output: out.trim() };
};

globalThis.gitDiscardChanges = function (ctx) {
  const params = (ctx && ctx.params) || {};
  if (params.hardResetRev) {
    const out = requireGitOk(["reset", "--hard", String(params.hardResetRev)], "git reset --hard");
    return { ok: true, output: out.trim() };
  }
  const paths = Array.isArray(params.paths) ? params.paths.map(String) : [];
  if (paths.length === 0) throw new Error("provide either `paths` or `hardResetRev`");
  const out = requireGitOk(["checkout", "--"].concat(paths), "git discard changes");
  return { ok: true, discarded: paths, output: out.trim() };
};

globalThis.gitBranchSwitch = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const branch = String(params.branch || "").trim();
  if (!branch) throw new Error("branch name required");
  const args = params.create ? ["switch", "-c", branch] : ["switch", branch];
  if (params.create && params.startPoint) args.push(String(params.startPoint));
  const out = requireGitOk(args, "git switch");
  return { ok: true, branch: branch, output: out.trim() };
};

globalThis.worktreeList = function () {
  const out = requireGitOk(["worktree", "list", "--porcelain"], "git worktree list");
  const gitWorktrees = parseWorktreePorcelain(out);
  const hubRes = safeJson(KovaHost.worktreeHub("list", "{}"), {});
  return {
    worktrees: gitWorktrees,
    hubWorktrees: hubRes.worktrees || [],
  };
};

globalThis.worktreeCreate = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const branch = String(params.branch || "").trim();
  const targetPath = String(params.path || "").trim();
  if (!branch || !targetPath) throw new Error("`branch` and `path` are required");

  // Check if branch already exists so we know whether `-b` is needed
  const branchExists = runGit(["show-ref", "--verify", "--quiet", "refs/heads/" + branch]).ok;
  const createBranch = params.createBranch !== false && !branchExists;

  const args = ["worktree", "add"];
  if (createBranch) {
    args.push("-b", branch, targetPath);
    if (params.startPoint) args.push(String(params.startPoint));
  } else {
    args.push(targetPath, branch);
  }
  const out = requireGitOk(args, "git worktree add");

  const wtName = params.name || branch.replace(/[^a-zA-Z0-9._-]+/g, "-");
  const hubSync = safeJson(
    KovaHost.worktreeHub(
      "add",
      JSON.stringify({ name: wtName, branch: branch, path: targetPath })
    ),
    {}
  );

  return {
    ok: true,
    branch: branch,
    path: targetPath,
    output: out.trim(),
    hubWorktree: hubSync.worktree || null,
    hubSyncNote: hubSync.skipped || hubSync.error || null,
  };
};

globalThis.worktreeRemove = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const targetPath = String(params.path || "").trim();
  if (!targetPath) throw new Error("`path` is required");

  const args = ["worktree", "remove"];
  if (params.force) args.push("--force");
  args.push(targetPath);
  const out = requireGitOk(args, "git worktree remove");

  const hubSync = safeJson(
    KovaHost.worktreeHub("remove", JSON.stringify({ path: targetPath })),
    {}
  );

  return {
    ok: true,
    removedPath: targetPath,
    output: out.trim(),
    hubRemoved: !!hubSync.removed,
  };
};

globalThis.worktreePrune = function () {
  const out = requireGitOk(["worktree", "prune", "-v"], "git worktree prune");
  return { ok: true, output: out.trim() };
};

globalThis.gitExtractRev = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const rev = String(params.rev || "").trim();
  const relPath = String(params.path || "").trim();
  if (!rev || !relPath) throw new Error("`rev` and `path` are required");
  const ext = fileExtension(relPath);
  const res = safeJson(
    KovaHost.execToTempFile("git", JSON.stringify(["show", rev + ":" + relPath]), ext),
    {}
  );
  if (!res.ok) {
    throw new Error("git show failed: " + (res.stderr || res.error || "unknown error"));
  }
  return {
    ok: true,
    rev: rev,
    path: relPath,
    stagedTempPath: res.path,
    sizeBytes: res.sizeBytes,
  };
};

function delegatePolymorphicDocDiff(relPath, leftRev, rightRev, staged, mode) {
  const ext = fileExtension(relPath);
  const wsInfo = safeJson(KovaHost.workspaceInfo(), {});
  const rootPath = wsInfo.rootPath || "";

  let leftPayload;
  let rightPayload;

  if (leftRev && rightRev) {
    const leftTmp = safeJson(
      KovaHost.execToTempFile("git", JSON.stringify(["show", leftRev + ":" + relPath]), ext),
      {}
    );
    const rightTmp = safeJson(
      KovaHost.execToTempFile("git", JSON.stringify(["show", rightRev + ":" + relPath]), ext),
      {}
    );
    if (!leftTmp.ok || !rightTmp.ok) {
      return null;
    }
    leftPayload = { path: leftTmp.path, label: leftRev + ":" + relPath };
    rightPayload = { path: rightTmp.path, label: rightRev + ":" + relPath };
  } else {
    const baseRev = leftRev || "HEAD";
    const leftTmp = safeJson(
      KovaHost.execToTempFile("git", JSON.stringify(["show", baseRev + ":" + relPath]), ext),
      {}
    );
    if (!leftTmp.ok) return null;
    leftPayload = { path: leftTmp.path, label: baseRev + ":" + relPath };
    if (staged) {
      const rightTmp = safeJson(
        KovaHost.execToTempFile("git", JSON.stringify(["show", ":" + relPath]), ext),
        {}
      );
      if (!rightTmp.ok) return null;
      rightPayload = { path: rightTmp.path, label: "index:" + relPath };
    } else {
      rightPayload = {
        path: rootPath ? rootPath + "/" + relPath : relPath,
        label: "worktree:" + relPath,
      };
    }
  }

  const delegated = safeJson(
    KovaHost.invokeDiffer(
      JSON.stringify(leftPayload),
      JSON.stringify(rightPayload),
      "",
      ext
    ),
    {}
  );
  if (delegated.ok && delegated.result) {
    return delegated.result;
  }
  return null;
}

globalThis.gitDiff = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const leftRev = params.leftRev ? String(params.leftRev) : null;
  const rightRev = params.rightRev ? String(params.rightRev) : null;
  const staged = !!params.staged;
  const targetPath = params.path ? String(params.path) : null;
  const mode = params.mode === "split" ? "split" : "unified";

  // Zero-coupling polymorphic delegation to kernel `differs` (e.g. `kova-docs`) for documents!
  if (targetPath && DELEGATED_DOC_EXTS[fileExtension(targetPath)]) {
    const delegatedIr = delegatePolymorphicDocDiff(targetPath, leftRev, rightRev, staged, mode);
    if (delegatedIr) {
      return {
        delegated: true,
        stats: { files: [{ path: targetPath, added: 0, deleted: 0, binary: true }], totalAdded: 0, totalDeleted: 0 },
        diffView: delegatedIr,
      };
    }
  }

  const baseArgs = ["diff"];
  let leftLabel = "HEAD";
  let rightLabel = "worktree";
  if (leftRev && rightRev) {
    baseArgs.push(leftRev, rightRev);
    leftLabel = leftRev;
    rightLabel = rightRev;
  } else if (leftRev) {
    baseArgs.push(leftRev);
    leftLabel = leftRev;
  } else if (staged) {
    baseArgs.push("--cached");
    leftLabel = "HEAD";
    rightLabel = "index";
  } else {
    leftLabel = "index";
    rightLabel = "worktree";
  }

  const statArgs = baseArgs.concat(["--numstat"]);
  const patchArgs = baseArgs.concat(["--no-color", "--unified=3"]);
  if (targetPath) {
    statArgs.push("--", targetPath);
    patchArgs.push("--", targetPath);
  }

  const statOut = requireGitOk(statArgs, "git diff --numstat");
  const patchOut = requireGitOk(patchArgs, "git diff");
  const stats = parseNumstat(statOut);
  const hunks = parseUnifiedDiffHunks(patchOut);

  return {
    delegated: false,
    stats: stats,
    diffView: {
      kind: "diffView",
      title: targetPath ? "Git Diff: " + targetPath : "Git Diff (" + leftLabel + " -> " + rightLabel + ")",
      mode: mode,
      leftLabel: leftLabel,
      rightLabel: rightLabel,
      hunks: hunks,
      structuredChanges: [],
    },
  };
};

// Extension Point 6b Differ handler returning RenderIr::DiffView directly.
globalThis.diffGitHandler = function (ctx) {
  const params = (ctx && ctx.params) || {};
  const left = params.left || {};
  const right = params.right || {};
  if (left.gitRev || right.gitRev) {
    const res = globalThis.gitDiff({
      scope: ctx.scope,
      params: {
        leftRev: left.gitRev,
        rightRev: right.gitRev,
        path: left.relPath || right.relPath,
        mode: params.mode || "unified",
      },
    });
    return res.diffView;
  }

  // Fallback pure text line diff between two content payloads.
  const leftLines = String(left.content || "").split(/\r?\n/);
  const rightLines = String(right.content || "").split(/\r?\n/);
  const diffLines = [];
  const maxLen = Math.max(leftLines.length, rightLines.length);
  for (let i = 0; i < maxLen; i++) {
    const a = i < leftLines.length ? leftLines[i] : null;
    const b = i < rightLines.length ? rightLines[i] : null;
    if (a === b) {
      diffLines.push(" " + a);
    } else {
      if (a !== null) diffLines.push("-" + a);
      if (b !== null) diffLines.push("+" + b);
    }
  }
  return {
    kind: "diffView",
    title: "Code Diff",
    mode: "unified",
    leftLabel: left.label || "left",
    rightLabel: right.label || "right",
    hunks: [
      {
        oldStart: 1,
        oldLines: leftLines.length,
        newStart: 1,
        newLines: rightLines.length,
        lines: diffLines,
      },
    ],
    structuredChanges: [],
  };
};

globalThis.gitHealthCheck = function () {
  const status = globalThis.gitStatus();
  const wsInfo = safeJson(KovaHost.workspaceInfo(), {});
  const rootPath = wsInfo.rootPath || "";
  const issues = [];

  // 1. Detached HEAD check
  if (status.detached) {
    const rem = {
      id: "rem-git-detached-head",
      tier: "r1",
      risk: "read",
      title: "Attach HEAD to a named branch",
      description: "Repository is in Detached HEAD state at " + (status.headOid || "unknown") + ".",
      previewCommand: "git switch -c recovery-branch",
      affectedResources: ["git:HEAD"],
      action: {
        kind: "manualGuide",
        instructions: "Run `git switch -c <new-branch>` to preserve commits from Detached HEAD.",
      },
      verifyAction: { kind: "none" },
    };
    KovaHost.emitDiagnosticEx(
      JSON.stringify({
        severity: "warning",
        source: "kova-git:health",
        summary: "Repository is in Detached HEAD state",
        snippet: "HEAD detached at " + (status.headOid || "unknown"),
        remediations: [rem],
      })
    );
    issues.push({ kind: "detachedHead", headOid: status.headOid, remediation: rem });
  }

  // 2. Uninitialized submodules check
  const subRes = runGit(["submodule", "status"]);
  const uninitSubmodules = [];
  if (subRes.ok && subRes.stdout) {
    const lines = subRes.stdout.trim().split(/\r?\n/);
    for (let i = 0; i < lines.length; i++) {
      const l = lines[i];
      if (l.startsWith("-")) {
        const parts = l.slice(1).trim().split(/\s+/);
        const subPath = parts[1] || parts[0];
        uninitSubmodules.push({ oid: parts[0], path: subPath });
      }
    }
  }
  if (uninitSubmodules.length > 0) {
    const rem = {
      id: "rem-git-submodule-init",
      tier: "r1",
      risk: "mutate",
      title: "Initialize Git submodules",
      description: "Run `git submodule update --init --recursive` for " + uninitSubmodules.length + " uninitialized submodule(s).",
      previewCommand: "git submodule update --init --recursive",
      affectedResources: uninitSubmodules.map((s) => "submodule:" + s.path),
      action: {
        kind: "moduleInvoke",
        moduleId: "kova-git",
        action: "submodule_init",
        input: {},
      },
      verifyAction: { kind: "none" },
    };
    KovaHost.emitDiagnosticEx(
      JSON.stringify({
        severity: "warning",
        source: "kova-git:health",
        summary: uninitSubmodules.length + " uninitialized Git submodule(s) detected",
        snippet: uninitSubmodules.map((s) => s.path).join(", "),
        remediations: [rem],
      })
    );
    issues.push({ kind: "uninitializedSubmodules", submodules: uninitSubmodules, remediation: rem });
  }

  // 3. Merge conflicts with base/ours/theirs summaries (read-only via `git show :1/:2/:3`)
  const conflictDetails = [];
  for (let i = 0; i < status.conflicts.length; i++) {
    const c = status.conflicts[i];
    const baseOut = runGit(["show", ":1:" + c.path]);
    const oursOut = runGit(["show", ":2:" + c.path]);
    const theirsOut = runGit(["show", ":3:" + c.path]);
    const fullPath = rootPath ? rootPath + "/" + c.path : c.path;
    const rem = {
      id: "rem-git-conflict-" + i,
      tier: "r3",
      risk: "read",
      title: "Open conflicted file `" + c.path + "` in IDE / merge tool",
      description: "Resolve 3-way merge conflict in external IDE.",
      previewCommand: "open " + fullPath,
      affectedResources: ["file:" + c.path],
      action: { kind: "openInIde", filePath: fullPath, line: 1, col: 1 },
      verifyAction: { kind: "none" },
    };
    const detail = {
      path: c.path,
      code: c.code,
      baseLines: baseOut.ok ? (baseOut.stdout || "").split(/\r?\n/).length : 0,
      oursLines: oursOut.ok ? (oursOut.stdout || "").split(/\r?\n/).length : 0,
      theirsLines: theirsOut.ok ? (theirsOut.stdout || "").split(/\r?\n/).length : 0,
      basePreview: baseOut.ok ? (baseOut.stdout || "").slice(0, 200) : null,
      oursPreview: oursOut.ok ? (oursOut.stdout || "").slice(0, 200) : null,
      theirsPreview: theirsOut.ok ? (theirsOut.stdout || "").slice(0, 200) : null,
      remediation: rem,
    };
    KovaHost.emitDiagnosticEx(
      JSON.stringify({
        severity: "error",
        source: "kova-git:conflicts",
        summary: "Merge conflict in `" + c.path + "`",
        snippet:
          "base=" +
          detail.baseLines +
          "L, ours=" +
          detail.oursLines +
          "L, theirs=" +
          detail.theirsLines +
          "L",
        filePath: fullPath,
        line: 1,
        col: 1,
        remediations: [rem],
      })
    );
    conflictDetails.push(detail);
  }
  if (conflictDetails.length > 0) {
    issues.push({ kind: "mergeConflicts", conflicts: conflictDetails });
  }

  return {
    healthy: issues.length === 0,
    detachedHead: status.detached,
    uninitializedSubmodules: uninitSubmodules,
    conflicts: conflictDetails,
    issues: issues,
  };
};

globalThis.gitSubmoduleInit = function () {
  const out = requireGitOk(["submodule", "update", "--init", "--recursive"], "git submodule init");
  return { ok: true, output: out.trim() };
};
