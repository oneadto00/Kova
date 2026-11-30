import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Clock,
  Code2,
  Database,
  Download,
  FileSearch,
  History,
  Lock,
  Play,
  PlugZap,
  Plus,
  RefreshCw,
  Search,
  Sparkles,
  Square,
  Table2,
  Trash2,
  Unlock,
} from "lucide-react";
import { kovaApi, KovaRpcError } from "../api/daemon";
import { useI18n } from "../i18n";
import { ArtifactListView } from "../render-ir/ArtifactListView";
import { DataTableView } from "../render-ir/DataTableView";
import { RenderIrView } from "../render-ir/RenderIrView";
import { TreeJsonView } from "../render-ir/TreeJsonView";
import { useKovaStore } from "../state/store";
import type {
  ArtifactRecord,
  ConnectionRecord,
  DataTablePage,
  ExportFormat,
  JsonValue,
  LocalDbCandidate,
  QuerySessionInfo,
  RenderIr,
  SchemaNode,
} from "../types/protocol";

const SQL_KEYWORDS = [
  "SELECT",
  "FROM",
  "WHERE",
  "JOIN",
  "LEFT JOIN",
  "INNER JOIN",
  "GROUP BY",
  "ORDER BY",
  "LIMIT",
  "OFFSET",
  "INSERT INTO",
  "UPDATE",
  "DELETE FROM",
  "CREATE TABLE",
  "EXPLAIN",
  "COUNT(*)",
  "DISTINCT",
];

const REDIS_COMMANDS = [
  "GET",
  "SET",
  "HGETALL",
  "LRANGE",
  "SMEMBERS",
  "ZRANGE",
  "TTL",
  "TYPE",
  "SCAN 0 COUNT 50",
  "INFO",
  "DBSIZE",
  "SELECT",
];

function extractAutocompleteSymbols(raw: JsonValue): string[] {
  const out = new Set<string>();
  const walk = (val: JsonValue) => {
    if (!val) return;
    if (Array.isArray(val)) {
      val.forEach(walk);
    } else if (typeof val === "object") {
      if (typeof val.name === "string" && val.name) out.add(val.name);
      if (typeof val.table === "string" && val.table) out.add(val.table);
      if (Array.isArray(val.tables)) {
        val.tables.forEach((tb) => {
          if (typeof tb === "string") out.add(tb);
          else walk(tb);
        });
      }
      if (Array.isArray(val.columns)) {
        val.columns.forEach((c) => {
          if (typeof c === "string") out.add(c);
          else walk(c);
        });
      }
      if (Array.isArray(val.nodes)) {
        val.nodes.forEach(walk);
      }
    }
  };
  walk(raw);
  return Array.from(out).sort();
}

/** Extracts the `;`-delimited SQL statement surrounding `cursorPos`. */
function extractStatementAtCursor(sql: string, cursorPos: number): string {
  const clamped = Math.max(0, Math.min(sql.length, cursorPos));
  let start = 0;
  let end = sql.length;
  let inSingle = false;
  let inDouble = false;

  for (let i = 0; i < sql.length; i += 1) {
    const ch = sql[i];
    if (ch === "'" && !inDouble) inSingle = !inSingle;
    else if (ch === '"' && !inSingle) inDouble = !inDouble;
    else if (ch === ";" && !inSingle && !inDouble) {
      if (i < clamped) {
        start = i + 1;
      } else {
        end = i + 1;
        break;
      }
    }
  }
  const slice = sql.slice(start, end).trim();
  return slice || sql.trim();
}

export const DatabaseWorkspace: React.FC = () => {
  const {
    activeScope,
    connections,
    preferences,
    openConnectionModal,
    syncSnapshot,
    waitForApprovalDecision,
    setQuickPreview,
    pushToast,
  } = useKovaStore();
  const { t, envLabel, envBannerTag } = useI18n();

  const [activeConnId, setActiveConnId] = useState<string | null>(null);
  const [session, setSession] = useState<QuerySessionInfo | null>(null);
  const [openingSession, setOpeningSession] = useState(false);

  const [candidates, setCandidates] = useState<LocalDbCandidate[]>([]);
  const [discovering, setDiscovering] = useState(false);

  const [rootNodes, setRootNodes] = useState<SchemaNode[]>([]);
  const [childrenByNode, setChildrenByNode] = useState<Record<string, SchemaNode[]>>({});
  const [expandedNodes, setExpandedNodes] = useState<Record<string, boolean>>({});
  const [loadingNode, setLoadingNode] = useState<string | null>(null);
  const [redisDb, setRedisDb] = useState(0);

  const [statement, setStatement] = useState("SELECT 1 AS ok;");
  const [maxRows, setMaxRows] = useState<number>(preferences.dbDefaultPageSize);
  const [symbols, setSymbols] = useState<string[]>([]);
  const [suggestions, setSuggestions] = useState<string[]>([]);
  const [history, setHistory] = useState<string[]>([]);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [topHeightPct, setTopHeightPct] = useState(38);
  const editorRef = useRef<HTMLTextAreaElement | null>(null);
  const splitContainerRef = useRef<HTMLDivElement | null>(null);

  const [running, setRunning] = useState(false);
  const [activeExecId, setActiveExecId] = useState<string | null>(null);
  const [resultPage, setResultPage] = useState<DataTablePage | null>(null);
  const [resultMeta, setResultMeta] = useState<{
    durationMs: number;
    affectedRows?: number;
  } | null>(null);
  const [explainIr, setExplainIr] = useState<RenderIr | null>(null);
  const [ddlIr, setDdlIr] = useState<RenderIr | null>(null);
  const [execError, setExecError] = useState<{ message: string; isReadOnlyLocked: boolean } | null>(
    null,
  );
  const [loadingMore, setLoadingMore] = useState(false);
  const [exportedArtifacts, setExportedArtifacts] = useState<ArtifactRecord[]>([]);
  const [nowTick, setNowTick] = useState(Date.now());

  useEffect(() => {
    setMaxRows(preferences.dbDefaultPageSize);
  }, [preferences.dbDefaultPageSize]);

  const activeConn = useMemo(
    () => connections.find((c) => c.id === activeConnId) ?? null,
    [connections, activeConnId],
  );

  useEffect(() => {
    if (!session?.unlockExpiresAt) return;
    const id = window.setInterval(() => setNowTick(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [session?.unlockExpiresAt]);

  const unlockRemainingSecs = session?.unlockExpiresAt
    ? Math.max(0, Math.ceil((session.unlockExpiresAt - nowTick) / 1000))
    : 0;
  const isProtectedTier = activeConn?.envTier === "staging" || activeConn?.envTier === "prod";
  const isSessionUnlocked =
    session !== null &&
    session.mode === "readWrite" &&
    (!isProtectedTier || unlockRemainingSecs > 0);
  const unlockMins = Math.round(preferences.dbUnlockDurationSecs / 60);

  const selectConnection = useCallback(
    async (conn: ConnectionRecord) => {
      setActiveConnId(conn.id);
      setOpeningSession(true);
      setRootNodes([]);
      setChildrenByNode({});
      setExpandedNodes({});
      setResultPage(null);
      setResultMeta(null);
      setExplainIr(null);
      setDdlIr(null);
      setExecError(null);

      try {
        if (session) {
          void kovaApi.querySessionClose(session.sessionId).catch(() => {});
        }
        const initialMode =
          conn.envTier === "staging" || conn.envTier === "prod" ? "readOnly" : "readWrite";
        const opened = await kovaApi.querySessionOpen(conn.id, initialMode);
        setSession(opened);

        if (conn.driver === "redis") {
          setStatement("SCAN 0 COUNT 50");
        } else {
          setStatement("SELECT 1 AS ok;");
        }

        const tree = await kovaApi.querySchemaTree(opened.sessionId);
        setRootNodes(tree.nodes);

        void kovaApi
          .moduleRunTask<JsonValue>({
            moduleId: "kova-db",
            taskId: "schema_symbols",
            scope: activeScope,
            input: { connectionId: conn.id },
          })
          .then((res) => setSymbols(extractAutocompleteSymbols(res)))
          .catch(() => setSymbols([]));
      } catch (err) {
        setSession(null);
        pushToast(
          "err",
          t("db.toastSessionFail", { name: conn.name }),
          err instanceof Error ? err.message : String(err),
        );
      } finally {
        setOpeningSession(false);
      }
    },
    [activeScope, pushToast, session, t],
  );

  useEffect(() => {
    if (!activeConnId && connections.length > 0) {
      void selectConnection(connections[0]);
    }
  }, [activeConnId, connections, selectConnection]);

  const handleDiscoverLocal = async () => {
    setDiscovering(true);
    try {
      const res = await kovaApi.moduleRunTask<{ candidates?: LocalDbCandidate[] }>({
        moduleId: "kova-db",
        taskId: "discover_local",
        scope: activeScope,
        input: {},
      });
      const list = res.candidates ?? [];
      setCandidates(list);
      pushToast("ok", t("db.toastDiscovered", { count: list.length }));
    } catch (err) {
      pushToast(
        "err",
        t("db.toastDiscoverFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setDiscovering(false);
    }
  };

  const toggleTreeNode = async (node: SchemaNode) => {
    if (!session) return;
    const isOpen = Boolean(expandedNodes[node.id]);
    if (isOpen) {
      setExpandedNodes((prev) => ({ ...prev, [node.id]: false }));
      return;
    }
    setExpandedNodes((prev) => ({ ...prev, [node.id]: true }));
    if (node.hasChildren && !childrenByNode[node.id]) {
      setLoadingNode(node.id);
      try {
        const res = await kovaApi.querySchemaTree(session.sessionId, node.id);
        setChildrenByNode((prev) => ({ ...prev, [node.id]: res.nodes }));
      } catch (err) {
        pushToast(
          "err",
          t("db.toastExpandFail", { name: node.name }),
          err instanceof Error ? err.message : String(err),
        );
      } finally {
        setLoadingNode(null);
      }
    }
  };

  const getActiveStatement = (): string => {
    const el = editorRef.current;
    if (el && el.selectionStart !== el.selectionEnd) {
      return statement.slice(el.selectionStart, el.selectionEnd).trim();
    }
    if (
      el &&
      preferences.dbEnterExecMode === "currentStatement" &&
      activeConn?.driver !== "redis"
    ) {
      return extractStatementAtCursor(statement, el.selectionStart);
    }
    return statement.trim();
  };

  const executeStatement = async (
    explicitSql?: string,
    approvalId?: string,
    overrideUnlocked = false,
  ) => {
    if (!session || !activeConn) return;
    const sql = (explicitSql ?? getActiveStatement()).trim();
    if (!sql) return;

    setRunning(true);
    setExecError(null);
    setExplainIr(null);
    setDdlIr(null);

    try {
      const readOnlyGuard = overrideUnlocked ? false : !isSessionUnlocked;
      const handle = await kovaApi.queryExecute({
        sessionId: session.sessionId,
        statement: sql,
        opts: {
          maxRows,
          timeoutMs: preferences.dbQueryTimeoutSecs * 1000,
          readOnlyGuard,
        },
        approvalId,
      });

      setActiveExecId(handle.executionId);
      setResultPage(handle.initialPage ?? null);
      setResultMeta({
        durationMs: handle.durationMs,
        affectedRows: handle.affectedRows,
      });
      setHistory((prev) => [sql, ...prev.filter((h) => h !== sql)].slice(0, 25));
    } catch (err) {
      if (err instanceof KovaRpcError && err.isApprovalRequired && err.approvalId) {
        const decision = await waitForApprovalDecision(err.approvalId);
        if (decision === "approved") {
          await executeStatement(sql, err.approvalId, overrideUnlocked);
          return;
        }
        setExecError({
          message: t("db.approvalDeniedError"),
          isReadOnlyLocked: false,
        });
      } else if (err instanceof KovaRpcError && err.isReadOnlyLocked) {
        setExecError({ message: err.message, isReadOnlyLocked: true });
      } else {
        setExecError({
          message: err instanceof Error ? err.message : String(err),
          isReadOnlyLocked: false,
        });
      }
    } finally {
      setRunning(false);
    }
  };

  const handleUnlockSession = async (retryLast = false) => {
    if (!session) return;
    try {
      const updated = await kovaApi.querySessionUnlock(
        session.sessionId,
        preferences.dbUnlockDurationSecs,
      );
      setSession(updated);
      setExecError(null);
      pushToast(
        "warn",
        t("db.toastUnlocked", { env: envBannerTag(updated.envTier), mins: unlockMins }),
        t("db.toastUnlockedDetail"),
      );
      if (retryLast) {
        await executeStatement(undefined, undefined, true);
      }
    } catch (err) {
      pushToast("err", t("db.toastUnlockFail"), err instanceof Error ? err.message : String(err));
    }
  };

  const handleRelockReadOnly = async () => {
    if (!activeConn || !session) return;
    try {
      await kovaApi.querySessionClose(session.sessionId);
      const reopened = await kovaApi.querySessionOpen(activeConn.id, "readOnly");
      setSession(reopened);
      pushToast("ok", t("db.toastRelocked"));
    } catch (err) {
      pushToast("err", t("db.toastRelockFail"), err instanceof Error ? err.message : String(err));
    }
  };

  const handleExplain = async () => {
    if (!session) return;
    const sql = getActiveStatement();
    if (!sql) return;
    setRunning(true);
    setExecError(null);
    try {
      const ir = await kovaApi.queryExplain(session.sessionId, sql);
      setExplainIr(ir);
    } catch (err) {
      setExecError({
        message: err instanceof Error ? err.message : String(err),
        isReadOnlyLocked: false,
      });
    } finally {
      setRunning(false);
    }
  };

  const handleCancel = async () => {
    if (!activeExecId) return;
    try {
      await kovaApi.queryCancel(activeExecId);
      pushToast("warn", t("db.toastCancelSent"));
    } catch {
      // ignore
    }
  };

  const handleTx = async (op: "begin" | "commit" | "rollback") => {
    if (!session) return;
    try {
      const res = await kovaApi.queryTx(session.sessionId, op);
      setSession((prev) => (prev ? { ...prev, txState: res.txState } : prev));
      pushToast(
        "info",
        t("db.toastTxOk", { op: op.toUpperCase() }),
        t("db.toastTxState", { state: res.txState }),
      );
    } catch (err) {
      pushToast(
        "err",
        t("db.toastTxFail", { op }),
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  const handleFetchNextPage = async (cursor: string) => {
    if (!activeExecId) return;
    setLoadingMore(true);
    try {
      const nextPage = await kovaApi.queryFetchPage(activeExecId, cursor, maxRows);
      setResultPage((prev) =>
        prev
          ? {
              ...nextPage,
              rows: [...prev.rows, ...nextPage.rows],
            }
          : nextPage,
      );
    } catch (err) {
      pushToast(
        "err",
        t("db.toastNextPageFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setLoadingMore(false);
    }
  };

  const handleExport = async (format: ExportFormat) => {
    if (!activeExecId) return;
    try {
      const art = await kovaApi.queryExportArtifact(activeExecId, format);
      setExportedArtifacts((prev) => [art, ...prev]);
      await syncSnapshot();
      pushToast("ok", t("db.toastExportOk", { format: format.toUpperCase() }), art.path);
    } catch (err) {
      pushToast("err", t("db.toastExportFail"), err instanceof Error ? err.message : String(err));
    }
  };

  const handlePreviewTableRows = (tableName: string) => {
    const quoted = tableName.includes(".") ? tableName : `"${tableName}"`;
    const sql = `SELECT * FROM ${quoted} LIMIT ${maxRows};`;
    setStatement(sql);
    void executeStatement(sql);
  };

  const handleInspectTableDdl = async (tableName: string) => {
    if (!activeConn) return;
    try {
      const res = await kovaApi.moduleRunTask<{ ddl?: string; sql?: string }>({
        moduleId: "kova-db",
        taskId: "table_ddl",
        scope: activeScope,
        input: { connectionId: activeConn.id, table: tableName },
      });
      const ddlText = res.ddl || res.sql || JSON.stringify(res, null, 2);
      setDdlIr({
        kind: "codeText",
        content: ddlText,
        language: "sql",
        filePath: `${activeConn.name}/${tableName}.sql`,
        startLine: 1,
        totalLines: ddlText.split("\n").length,
        truncated: false,
      });
    } catch (err) {
      if (activeConn.driver === "mysql") {
        const sql = `SHOW CREATE TABLE \`${tableName}\`;`;
        setStatement(sql);
        void executeStatement(sql);
      } else {
        pushToast("warn", t("db.toastDdlNote"), err instanceof Error ? err.message : String(err));
      }
    }
  };

  const handleInspectRedisKey = (node: SchemaNode) => {
    const meta = (node.metadata && typeof node.metadata === "object" && !Array.isArray(node.metadata)
      ? node.metadata
      : {}) as Record<string, JsonValue>;
    const keyType = String(meta.type ?? "string").toLowerCase();
    const keyName = String(meta.key ?? node.name);
    let cmd = `GET ${keyName}`;
    if (keyType === "hash") cmd = `HGETALL ${keyName}`;
    else if (keyType === "list") cmd = `LRANGE ${keyName} 0 100`;
    else if (keyType === "set") cmd = `SMEMBERS ${keyName}`;
    else if (keyType === "zset") cmd = `ZRANGE ${keyName} 0 100 WITHSCORES`;
    setStatement(cmd);
    void executeStatement(cmd);
  };

  const updateAutocomplete = (text: string, cursorPos: number) => {
    const before = text.slice(0, cursorPos);
    const match = /([A-Za-z_][A-Za-z0-9_]*)$/.exec(before);
    if (!match || match[1].length < 2) {
      setSuggestions([]);
      return;
    }
    const token = match[1].toLowerCase();
    const pool = activeConn?.driver === "redis" ? [...REDIS_COMMANDS, ...symbols] : [...symbols, ...SQL_KEYWORDS];
    const matches = pool
      .filter((s) => s.toLowerCase().startsWith(token) && s.toLowerCase() !== token)
      .slice(0, 7);
    setSuggestions(matches);
  };

  const acceptSuggestion = (word: string) => {
    const el = editorRef.current;
    if (!el) return;
    const pos = el.selectionStart;
    const before = statement.slice(0, pos).replace(/[A-Za-z_][A-Za-z0-9_]*$/, word);
    const after = statement.slice(pos);
    setStatement(before + after);
    setSuggestions([]);
    window.setTimeout(() => {
      el.focus();
      el.setSelectionRange(before.length, before.length);
    }, 0);
  };

  const startVerticalResize = (e: React.MouseEvent) => {
    e.preventDefault();
    const container = splitContainerRef.current;
    if (!container) return;
    document.body.classList.add("is-resizing");
    const rect = container.getBoundingClientRect();

    const onMove = (ev: MouseEvent) => {
      const pct = ((ev.clientY - rect.top) / rect.height) * 100;
      setTopHeightPct(Math.max(20, Math.min(72, pct)));
    };
    const onUp = () => {
      document.body.classList.remove("is-resizing");
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const renderSchemaNode = (node: SchemaNode, depth: number) => {
    const isOpen = Boolean(expandedNodes[node.id]);
    const children = childrenByNode[node.id] ?? [];
    const isTableLike = ["table", "view", "materializedview"].includes(node.kind.toLowerCase());
    const isRedisKey = node.kind.toLowerCase() === "key";
    const meta = (node.metadata && typeof node.metadata === "object" && !Array.isArray(node.metadata)
      ? node.metadata
      : {}) as Record<string, JsonValue>;

    return (
      <div key={node.id}>
        <div
          className="ir-tree-row"
          style={{ paddingLeft: depth * 12 + 4, cursor: "pointer" }}
          onClick={() => (isRedisKey ? handleInspectRedisKey(node) : void toggleTreeNode(node))}
        >
          {node.hasChildren ? (
            isOpen ? <ChevronDown size={12} /> : <ChevronRight size={12} />
          ) : (
            <span style={{ width: 12 }} />
          )}
          <span
            className="mono"
            style={{
              flex: 1,
              fontSize: 11.5,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
            title={`${node.name} (${node.kind})`}
          >
            {node.name}
          </span>
          {meta.type && <span className="badge" style={{ fontSize: 9.5 }}>{String(meta.type)}</span>}
          {meta.ttl !== undefined && Number(meta.ttl) >= 0 && (
            <span className="badge badge-warn" style={{ fontSize: 9.5 }}>
              TTL {String(meta.ttl)}s
            </span>
          )}
          {isTableLike && (
            <>
              <button
                type="button"
                className="btn btn-ghost btn-xs"
                style={{ padding: "1px 4px" }}
                title={t("db.previewTopRowsTitle", { n: maxRows })}
                onClick={(e) => {
                  e.stopPropagation();
                  handlePreviewTableRows(node.name);
                }}
              >
                <Table2 size={11} />
              </button>
              <button
                type="button"
                className="btn btn-ghost btn-xs"
                style={{ padding: "1px 4px" }}
                title={t("db.inspectDdlTitle")}
                onClick={(e) => {
                  e.stopPropagation();
                  void handleInspectTableDdl(node.name);
                }}
              >
                <Code2 size={11} />
              </button>
            </>
          )}
        </div>
        {loadingNode === node.id && (
          <div style={{ paddingLeft: (depth + 1) * 12 + 16, fontSize: 11, color: "var(--text-muted)" }}>
            {t("common.loading")}
          </div>
        )}
        {isOpen && children.map((child) => renderSchemaNode(child, depth + 1))}
      </div>
    );
  };

  return (
    <div style={{ flex: 1, minHeight: 0, display: "flex", overflow: "hidden" }}>
      <aside
        style={{
          width: 288,
          minWidth: 250,
          borderRight: "1px solid var(--border-subtle)",
          background: "var(--bg-surface)",
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
        }}
      >
        <div className="panel-header">
          <span className="panel-title">
            <Database size={14} style={{ color: "var(--accent)" }} />
            {t("db.connectionsTitle")}
          </span>
          <div className="ir-toolbar-group">
            <button
              type="button"
              className="btn btn-xs"
              disabled={discovering}
              onClick={() => void handleDiscoverLocal()}
              title={t("db.discoverTitle")}
            >
              <Sparkles size={11} />
              {t("db.discoverBtn")}
            </button>
            <button
              type="button"
              className="btn btn-xs btn-primary"
              onClick={() => openConnectionModal()}
            >
              <Plus size={11} />
              {t("common.new")}
            </button>
          </div>
        </div>

        <div style={{ padding: 8, overflow: "auto", maxHeight: "42%", borderBottom: "1px solid var(--border-subtle)" }}>
          {connections.length === 0 ? (
            <div className="empty-state" style={{ padding: 14 }}>
              <span style={{ fontSize: 12 }}>{t("db.noConnections")}</span>
              <button
                type="button"
                className="btn btn-xs btn-primary"
                onClick={() => openConnectionModal()}
              >
                {t("db.newConnectionBtn")}
              </button>
            </div>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
              {connections.map((conn) => {
                const active = conn.id === activeConnId;
                return (
                  <div
                    key={conn.id}
                    onClick={() => void selectConnection(conn)}
                    style={{
                      padding: "7px 8px",
                      borderRadius: 6,
                      cursor: "pointer",
                      background: active ? "var(--accent-soft)" : "var(--bg-elevated)",
                      border: `1px solid ${
                        active
                          ? "var(--accent-border)"
                          : conn.envTier === "prod"
                            ? "var(--env-prod-border)"
                            : "var(--border-subtle)"
                      }`,
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 4 }}>
                      <span style={{ display: "inline-flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                        <span
                          className={`status-dot ${
                            conn.health === "healthy"
                              ? "ok"
                              : conn.health === "unreachable"
                                ? "err"
                                : "muted"
                          }`}
                        />
                        <strong
                          style={{
                            fontSize: 12,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {conn.name}
                        </strong>
                      </span>
                      <span className={`badge badge-env-${conn.envTier}`} style={{ fontSize: 10 }}>
                        {envLabel(conn.envTier)}
                      </span>
                    </div>

                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        marginTop: 4,
                        fontSize: 11,
                        color: "var(--text-muted)",
                      }}
                    >
                      <span className="mono">{conn.driver}</span>
                      <div className="ir-toolbar-group">
                        <button
                          type="button"
                          className="btn btn-ghost btn-xs"
                          style={{ padding: "1px 4px" }}
                          title={t("db.testConnTitle")}
                          onClick={(e) => {
                            e.stopPropagation();
                            void kovaApi
                              .connectionTest(conn.id)
                              .then((res) => {
                                pushToast(
                                  res.healthy ? "ok" : "err",
                                  res.healthy
                                    ? t("db.toastHealthy", { name: conn.name })
                                    : t("db.toastUnreachable", { name: conn.name }),
                                  res.details.latencyMs ? `${res.details.latencyMs} ms` : undefined,
                                );
                                return syncSnapshot();
                              })
                              .catch((err) =>
                                pushToast(
                                  "err",
                                  t("db.toastTestFail"),
                                  err instanceof Error ? err.message : String(err),
                                ),
                              );
                          }}
                        >
                          <PlugZap size={11} />
                        </button>
                        <button
                          type="button"
                          className="btn btn-ghost btn-xs"
                          style={{ padding: "1px 4px", color: "var(--err)" }}
                          title={t("db.removeConnTitle")}
                          onClick={(e) => {
                            e.stopPropagation();
                            void kovaApi.connectionRemove(conn.id).then(() => {
                              if (activeConnId === conn.id) {
                                setActiveConnId(null);
                                setSession(null);
                              }
                              return syncSnapshot();
                            });
                          }}
                        >
                          <Trash2 size={11} />
                        </button>
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          )}

          {candidates.length > 0 && (
            <div style={{ marginTop: 10 }}>
              <div style={{ fontSize: 11, fontWeight: 600, color: "var(--text-muted)", marginBottom: 4 }}>
                {t("db.discoveredCandidates", { count: candidates.length })}
              </div>
              {candidates.map((cand, idx) => (
                <div
                  key={`${cand.name}-${idx}`}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 6,
                    padding: "5px 7px",
                    marginBottom: 4,
                    borderRadius: 5,
                    background: "var(--bg-inset)",
                    border: "1px dashed var(--border-default)",
                    fontSize: 11.5,
                  }}
                >
                  <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                    <strong>{cand.name}</strong> ({cand.driver})
                  </span>
                  <button
                    type="button"
                    className="btn btn-xs btn-primary"
                    onClick={() => openConnectionModal(cand)}
                  >
                    {t("db.promote")}
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>

        <div className="panel-header" style={{ padding: "7px 10px" }}>
          <span className="panel-title" style={{ fontSize: 12 }}>
            {activeConn?.driver === "redis" ? t("db.redisKeyTree") : t("db.schemaExplorer")}
          </span>
          <div className="ir-toolbar-group">
            {activeConn?.driver === "redis" && (
              <select
                className="select select-sm"
                style={{ width: 68, padding: "2px 4px" }}
                value={redisDb}
                onChange={(e) => {
                  const nextDb = Number(e.target.value);
                  setRedisDb(nextDb);
                  void executeStatement(`SELECT ${nextDb}`);
                }}
              >
                {Array.from({ length: 16 }, (_, i) => (
                  <option key={i} value={i}>
                    DB {i}
                  </option>
                ))}
              </select>
            )}
            <button
              type="button"
              className="btn btn-ghost btn-xs"
              disabled={!session}
              onClick={() =>
                session &&
                void kovaApi.querySchemaTree(session.sessionId).then((r) => {
                  setRootNodes(r.nodes);
                  setChildrenByNode({});
                  setExpandedNodes({});
                })
              }
              title={t("db.refreshSchemaTitle")}
            >
              <RefreshCw size={11} />
            </button>
          </div>
        </div>

        <div style={{ flex: 1, minHeight: 0, overflow: "auto", padding: 6 }}>
          {openingSession ? (
            <div style={{ padding: 12, fontSize: 12, color: "var(--text-muted)" }}>
              {t("db.openingSession")}
            </div>
          ) : !session ? (
            <div style={{ padding: 12, fontSize: 12, color: "var(--text-muted)" }}>
              {t("db.selectConnectionHint")}
            </div>
          ) : rootNodes.length === 0 ? (
            <div style={{ padding: 12, fontSize: 12, color: "var(--text-muted)" }}>
              {t("db.noSchemaObjects")}
            </div>
          ) : (
            rootNodes.map((node) => renderSchemaNode(node, 0))
          )}
        </div>
      </aside>

      <div
        ref={splitContainerRef}
        style={{ flex: 1, minWidth: 0, minHeight: 0, display: "flex", flexDirection: "column" }}
      >
        {activeConn && isProtectedTier && (
          <div className={`env-guard-banner ${activeConn.envTier}`} data-testid="db-env-guard-banner">
            <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
              {isSessionUnlocked ? <Unlock size={14} /> : <Lock size={14} />}
              <strong>
                {envBannerTag(activeConn.envTier)} · {activeConn.name}
              </strong>
              <span>
                {isSessionUnlocked
                  ? t("db.guardUnlocked", { secs: unlockRemainingSecs })
                  : t("db.guardLocked")}
              </span>
            </div>
            <div className="ir-toolbar-group">
              {!isSessionUnlocked ? (
                <button
                  type="button"
                  className="btn btn-xs btn-warn"
                  onClick={() => void handleUnlockSession(false)}
                >
                  <Unlock size={11} />
                  {t("db.unlockWrite", { mins: unlockMins })}
                </button>
              ) : (
                <button
                  type="button"
                  className="btn btn-xs"
                  onClick={() => void handleRelockReadOnly()}
                >
                  <Lock size={11} />
                  {t("db.relockReadOnly")}
                </button>
              )}
            </div>
          </div>
        )}

        <div
          style={{
            height: `${topHeightPct}%`,
            minHeight: 140,
            display: "flex",
            flexDirection: "column",
            background: "var(--bg-surface)",
          }}
        >
          <div className="ir-toolbar">
            <div className="ir-toolbar-group">
              <button
                type="button"
                className="btn btn-xs btn-primary"
                disabled={!session || running}
                onClick={() => void executeStatement()}
                title={t("db.runTitle")}
              >
                <Play size={12} />
                {t("db.runBtn")}
              </button>
              <button
                type="button"
                className="btn btn-xs"
                disabled={!session || running}
                onClick={() => void handleExplain()}
              >
                <FileSearch size={12} />
                EXPLAIN
              </button>
              {running && activeExecId && (
                <button
                  type="button"
                  className="btn btn-xs btn-danger"
                  onClick={() => void handleCancel()}
                >
                  <Square size={11} />
                  {t("common.cancel")}
                </button>
              )}

              {activeConn && activeConn.driver !== "redis" && session && (
                <>
                  <span style={{ width: 1, height: 16, background: "var(--border-default)" }} />
                  {session.txState !== "active" ? (
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => void handleTx("begin")}
                    >
                      {t("db.beginTx")}
                    </button>
                  ) : (
                    <>
                      <span className="badge badge-warn">{t("db.txActive")}</span>
                      <button
                        type="button"
                        className="btn btn-xs btn-primary"
                        onClick={() => void handleTx("commit")}
                      >
                        {t("db.commitTx")}
                      </button>
                      <button
                        type="button"
                        className="btn btn-xs btn-danger"
                        onClick={() => void handleTx("rollback")}
                      >
                        {t("db.rollbackTx")}
                      </button>
                    </>
                  )}
                </>
              )}
            </div>

            <div className="ir-toolbar-group">
              <select
                className="select select-sm"
                style={{ width: 102, padding: "2px 6px" }}
                value={maxRows}
                onChange={(e) => setMaxRows(Number(e.target.value))}
                title={t("db.pageSizeTitle")}
              >
                {[50, 100, 200, 500, 1000].map((n) => (
                  <option key={n} value={n}>
                    {t("settings.db.rowsOption", { n })}
                  </option>
                ))}
              </select>

              <div style={{ position: "relative" }}>
                <button
                  type="button"
                  className="btn btn-xs"
                  onClick={() => setHistoryOpen((o) => !o)}
                >
                  <History size={12} />
                  {t("db.historyBtn", { count: history.length })}
                </button>
                {historyOpen && (
                  <div
                    className="panel"
                    style={{
                      position: "absolute",
                      right: 0,
                      top: "100%",
                      marginTop: 4,
                      width: 340,
                      maxHeight: 240,
                      overflow: "auto",
                      zIndex: 50,
                      boxShadow: "var(--shadow-modal)",
                      padding: 6,
                    }}
                  >
                    {history.length === 0 ? (
                      <div style={{ padding: 8, fontSize: 12, color: "var(--text-muted)" }}>
                        {t("db.noHistory")}
                      </div>
                    ) : (
                      history.map((item, i) => (
                        <button
                          key={i}
                          type="button"
                          className="nav-item mono"
                          style={{ fontSize: 11.5 }}
                          onClick={() => {
                            setStatement(item);
                            setHistoryOpen(false);
                          }}
                        >
                          <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                            {item}
                          </span>
                        </button>
                      ))
                    )}
                  </div>
                )}
              </div>

              {activeExecId && resultPage && (
                <button
                  type="button"
                  className="btn btn-xs"
                  onClick={() => void handleExport("csv")}
                  title={t("db.exportCsvTitle")}
                >
                  <Download size={11} />
                  {t("common.export")}
                </button>
              )}
            </div>
          </div>

          <div style={{ flex: 1, minHeight: 0, position: "relative", display: "flex" }}>
            <textarea
              ref={editorRef}
              className="mono"
              spellCheck={false}
              value={statement}
              placeholder={
                activeConn?.driver === "redis"
                  ? t("db.redisPlaceholder")
                  : t("db.sqlPlaceholder")
              }
              onChange={(e) => {
                setStatement(e.target.value);
                updateAutocomplete(e.target.value, e.target.selectionStart);
              }}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                  e.preventDefault();
                  void executeStatement();
                } else if (e.key === "Tab" && suggestions.length > 0) {
                  e.preventDefault();
                  acceptSuggestion(suggestions[0]);
                } else if (e.key === "Escape") {
                  setSuggestions([]);
                }
              }}
              style={{
                flex: 1,
                width: "100%",
                resize: "none",
                border: "none",
                outline: "none",
                padding: "10px 12px",
                background: "var(--bg-inset)",
                color: "var(--text-primary)",
                fontSize: 12.5,
                lineHeight: 1.55,
              }}
            />

            {suggestions.length > 0 && (
              <div
                className="panel"
                style={{
                  position: "absolute",
                  left: 14,
                  bottom: 10,
                  display: "flex",
                  alignItems: "center",
                  gap: 4,
                  padding: "4px 6px",
                  boxShadow: "var(--shadow-modal)",
                  zIndex: 20,
                }}
              >
                <Search size={11} style={{ color: "var(--text-muted)" }} />
                {suggestions.map((word) => (
                  <button
                    key={word}
                    type="button"
                    className="btn btn-xs mono"
                    onClick={() => acceptSuggestion(word)}
                  >
                    {word}
                  </button>
                ))}
              </div>
            )}
          </div>
        </div>

        <div className="split-handle-h" onMouseDown={startVerticalResize} />

        <div
          style={{
            flex: 1,
            minHeight: 0,
            overflow: "auto",
            padding: 12,
            display: "flex",
            flexDirection: "column",
            gap: 10,
          }}
        >
          {execError && (
            <div
              className="panel"
              style={{
                padding: "10px 12px",
                borderColor: execError.isReadOnlyLocked ? "var(--warn-border)" : "var(--err-border)",
                background: execError.isReadOnlyLocked ? "var(--warn-soft)" : "var(--err-soft)",
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 10,
              }}
            >
              <span style={{ color: execError.isReadOnlyLocked ? "var(--warn)" : "var(--err)", fontSize: 12.5 }}>
                {execError.message}
              </span>
              {execError.isReadOnlyLocked && session && (
                <button
                  type="button"
                  className="btn btn-xs btn-warn"
                  onClick={() => void handleUnlockSession(true)}
                >
                  <Unlock size={11} />
                  {t("db.unlockAndRetry", { mins: unlockMins })}
                </button>
              )}
            </div>
          )}

          {resultMeta && (
            <div style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 11.5 }}>
              <span className="badge badge-ok">
                <Clock size={11} />
                {resultMeta.durationMs} ms
              </span>
              {resultMeta.affectedRows !== undefined && (
                <span className="badge">{t("db.rowsAffected", { count: resultMeta.affectedRows })}</span>
              )}
              {activeConn && (
                <span className={`badge badge-env-${activeConn.envTier}`}>
                  {activeConn.name} ({activeConn.driver})
                </span>
              )}
            </div>
          )}

          {explainIr && <RenderIrView ir={explainIr} />}
          {ddlIr && <RenderIrView ir={ddlIr} />}

          {resultPage ? (
            activeConn?.driver === "redis" &&
            resultPage.columns.length === 1 &&
            resultPage.rows.length === 1 &&
            typeof resultPage.rows[0][0] === "object" ? (
              <TreeJsonView title={t("db.redisResultTitle")} root={resultPage.rows[0][0]} />
            ) : (
              <DataTableView
                title={t("db.queryResultTitle", { name: activeConn?.name ?? "SQL" })}
                page={resultPage}
                sortable
                filterable
                loadingMore={loadingMore}
                nullDisplay={preferences.dbNullDisplay}
                maxCellPreviewChars={preferences.dbMaxCellPreviewChars}
                onFetchPage={(cursor) => void handleFetchNextPage(cursor)}
                onExport={(fmt) => void handleExport(fmt)}
              />
            )
          ) : (
            !explainIr &&
            !ddlIr &&
            !execError && (
              <div className="empty-state">
                <Database size={26} />
                <span>{t("db.emptyResultHint")}</span>
              </div>
            )
          )}

          {exportedArtifacts.length > 0 && (
            <ArtifactListView
              title={t("db.exportedArtifactsTitle")}
              artifacts={exportedArtifacts}
              onPreviewArtifact={(art) =>
                void kovaApi
                  .modulePreview(art.path, activeScope, art.mime)
                  .then((ir) => setQuickPreview({ title: art.path.split(/[\\/]/).pop() || art.id, ir }))
              }
            />
          )}
        </div>
      </div>
    </div>
  );
};
