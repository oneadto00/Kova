import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import "@xterm/xterm/css/xterm.css";
import {
  CheckCircle2,
  Columns2,
  Copy,
  ListChecks,
  Plus,
  Search,
  Sparkles,
  TerminalSquare,
  X,
  XCircle,
} from "lucide-react";
import { kovaApi, nativeBridge } from "../api/daemon";
import { useI18n } from "../i18n";
import { getXtermTheme } from "../state/preferences";
import { useKovaStore } from "../state/store";
import type { PtyCommandBlock, PtyGridSnapshot, PtySessionInfo } from "../types/protocol";

function base64ToUint8Array(b64: string): Uint8Array {
  const binary = atob(b64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

function buildTerminalFontFamily(userPref: string): string {
  const stack = [
    userPref.trim(),
    '"MesloLGS NF"',
    '"JetBrainsMono Nerd Font"',
    '"JetBrainsMono Nerd Font Mono"',
    '"FiraCode Nerd Font"',
    '"SymbolsNerdFontMono"',
    "ui-monospace",
    "SFMono-Regular",
    "Menlo",
    "Monaco",
    "Consolas",
    "monospace",
  ].filter(Boolean);
  return stack.join(", ");
}

/**
 * Restores authoritative `kovad` VT grid snapshot (scrollback + visible grid + cursor)
 * before streaming incremental `seq`-ordered PTY bytes so OMZ / Powerlevel10k prompts
 * never corrupt across desktop window close/reopen.
 */
function replayGridSnapshot(term: Terminal, snap: PtyGridSnapshot): void {
  term.reset();
  const scrollback = snap.scrollbackLines ?? [];
  const visible = snap.lines ?? [];

  let lastNonEmpty = Math.max(snap.cursorY, 0);
  for (let i = visible.length - 1; i >= 0; i -= 1) {
    if (visible[i].length > 0) {
      lastNonEmpty = Math.max(lastNonEmpty, i);
      break;
    }
  }

  for (const line of scrollback) {
    term.write(`${line}\r\n`);
  }
  for (let r = 0; r <= lastNonEmpty && r < visible.length; r += 1) {
    term.write(visible[r]);
    if (r < lastNonEmpty) term.write("\r\n");
  }
  if (snap.cursorY >= 0 && snap.cursorX >= 0 && scrollback.length === 0) {
    const row = Math.min(snap.rows, snap.cursorY + 1);
    const col = Math.min(snap.cols, snap.cursorX + 1);
    term.write(`\x1b[${row};${col}H`);
  }
}

interface TerminalPaneProps {
  session: PtySessionInfo;
  isFocused: boolean;
  onFocus: () => void;
  searchQuery: string;
  searchNonce: number;
}

const FILE_LOC_REGEX = /([A-Za-z0-9_./~-]+\.[A-Za-z0-9]{1,8}):(\d+)(?::(\d+))?/g;

const TerminalPane: React.FC<TerminalPaneProps> = ({
  session,
  isFocused,
  onFocus,
  searchQuery,
  searchNonce,
}) => {
  const {
    theme,
    preferences,
    activeWorkspace,
    subscribePtyOutput,
    previewFileAtLocation,
  } = useKovaStore();
  const { t } = useI18n();

  const hostRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const searchRef = useRef<SearchAddon | null>(null);
  const linkActionRef = useRef(preferences.terminalLinkAction);
  linkActionRef.current = preferences.terminalLinkAction;
  const preferredIdeRef = useRef(preferences.preferredIde);
  preferredIdeRef.current = preferences.preferredIde;
  const copyOnSelectRef = useRef(preferences.terminalCopyOnSelect);
  copyOnSelectRef.current = preferences.terminalCopyOnSelect;
  const [rendererKind, setRendererKind] = useState<"webgl" | "canvas-dom">("canvas-dom");

  useEffect(() => {
    if (!searchQuery || !searchRef.current) return;
    searchRef.current.findNext(searchQuery);
  }, [searchQuery, searchNonce]);

  // Apply live terminal personalization updates without tearing down PTY sessions
  useEffect(() => {
    const term = termRef.current;
    if (!term) return;
    term.options.theme = getXtermTheme(preferences.terminalTheme, theme);
    term.options.fontFamily = buildTerminalFontFamily(preferences.terminalFont);
    term.options.fontSize = preferences.terminalFontSize;
    term.options.lineHeight = preferences.terminalLineHeight;
    term.options.cursorStyle = preferences.terminalCursorStyle;
    term.options.cursorBlink = preferences.terminalCursorBlink;
    term.options.macOptionIsMeta = preferences.terminalMacOptionIsMeta;
    fitRef.current?.fit();
    void kovaApi.ptyResize(session.sessionId, term.cols, term.rows).catch(() => {});
  }, [
    theme,
    preferences.terminalTheme,
    preferences.terminalFont,
    preferences.terminalFontSize,
    preferences.terminalLineHeight,
    preferences.terminalCursorStyle,
    preferences.terminalCursorBlink,
    preferences.terminalMacOptionIsMeta,
    session.sessionId,
  ]);

  useEffect(() => {
    const container = hostRef.current;
    if (!container) return;

    const term = new Terminal({
      allowProposedApi: true,
      cursorBlink: preferences.terminalCursorBlink,
      cursorStyle: preferences.terminalCursorStyle,
      macOptionIsMeta: preferences.terminalMacOptionIsMeta,
      fontSize: preferences.terminalFontSize,
      lineHeight: preferences.terminalLineHeight,
      scrollback: 10_000,
      fontFamily: buildTerminalFontFamily(preferences.terminalFont),
      theme: getXtermTheme(preferences.terminalTheme, theme),
      allowTransparency: false,
    });

    const fitAddon = new FitAddon();
    const unicode11 = new Unicode11Addon();
    const searchAddon = new SearchAddon();
    const webLinksAddon = new WebLinksAddon();

    term.loadAddon(fitAddon);
    term.loadAddon(unicode11);
    term.loadAddon(searchAddon);
    term.loadAddon(webLinksAddon);

    term.open(container);
    term.unicode.activeVersion = "11";

    let webglAddon: WebglAddon | null = null;
    if (preferences.terminalRenderer !== "dom") {
      try {
        webglAddon = new WebglAddon();
        webglAddon.onContextLoss(() => {
          webglAddon?.dispose();
          webglAddon = null;
          setRendererKind("canvas-dom");
        });
        term.loadAddon(webglAddon);
        setRendererKind("webgl");
      } catch {
        setRendererKind("canvas-dom");
      }
    } else {
      setRendererKind("canvas-dom");
    }

    const selectionDisp = term.onSelectionChange(() => {
      if (!copyOnSelectRef.current) return;
      const sel = term.getSelection();
      if (sel) {
        void navigator.clipboard?.writeText(sel).catch(() => {});
      }
    });

    // Custom engineering file:line(:col) LinkProvider honoring user click preference
    const linkDisp = term.registerLinkProvider({
      provideLinks(lineNumber, callback) {
        const line = term.buffer.active.getLine(lineNumber - 1);
        if (!line) {
          callback(undefined);
          return;
        }
        const text = line.translateToString(true);
        const links: Array<{
          range: { start: { x: number; y: number }; end: { x: number; y: number } };
          text: string;
          activate: (event: MouseEvent, matchedText: string) => void;
        }> = [];
        FILE_LOC_REGEX.lastIndex = 0;
        let m: RegExpExecArray | null;
        while ((m = FILE_LOC_REGEX.exec(text)) !== null) {
          const rawFile = m[1];
          const ln = Number(m[2]);
          const col = m[3] ? Number(m[3]) : undefined;
          const startX = m.index + 1;
          const endX = m.index + m[0].length;
          const resolvedPath =
            rawFile.startsWith("/") || !activeWorkspace
              ? rawFile
              : `${activeWorkspace.rootPath}/${rawFile.replace(/^\.\//, "")}`;

          links.push({
            range: {
              start: { x: startX, y: lineNumber },
              end: { x: endX, y: lineNumber },
            },
            text: m[0],
            activate(ev) {
              const preferIde = linkActionRef.current === "ide";
              const openIde = preferIde ? !ev.altKey : ev.altKey;
              if (openIde) {
                void nativeBridge.openInIde(
                  resolvedPath,
                  ln,
                  col,
                  preferredIdeRef.current || undefined,
                );
              } else {
                void previewFileAtLocation(resolvedPath, ln);
              }
            },
          });
        }
        callback(links.length > 0 ? links : undefined);
      },
    });

    termRef.current = term;
    fitRef.current = fitAddon;
    searchRef.current = searchAddon;

    let snapshotSeq: number | null = null;
    const queued: Array<{ seq: number; dataBase64: string }> = [];

    const unsubOutput = subscribePtyOutput(session.sessionId, (dataBase64, seq) => {
      if (snapshotSeq === null) {
        queued.push({ seq, dataBase64 });
        return;
      }
      if (seq > snapshotSeq) {
        try {
          term.write(base64ToUint8Array(dataBase64));
        } catch {
          // ignore malformed chunk
        }
      }
    });

    let disposed = false;
    void kovaApi
      .ptySnapshot(session.sessionId)
      .then((snap) => {
        if (disposed) return;
        replayGridSnapshot(term, snap);
        snapshotSeq = snap.seq;
        for (const item of queued) {
          if (item.seq > snap.seq) {
            try {
              term.write(base64ToUint8Array(item.dataBase64));
            } catch {
              // ignore
            }
          }
        }
        queued.length = 0;
        fitAddon.fit();
        void kovaApi.ptyResize(session.sessionId, term.cols, term.rows).catch(() => {});
      })
      .catch(() => {
        snapshotSeq = 0;
      });

    const dataDisp = term.onData((data) => {
      void kovaApi.ptyWrite(session.sessionId, data).catch(() => {});
    });

    let resizeTimer: number | null = null;
    const observer = new ResizeObserver(() => {
      if (resizeTimer !== null) window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(() => {
        if (disposed) return;
        try {
          fitAddon.fit();
          void kovaApi.ptyResize(session.sessionId, term.cols, term.rows).catch(() => {});
        } catch {
          // ignore fit errors when hidden
        }
      }, 30);
    });
    observer.observe(container);

    return () => {
      disposed = true;
      if (resizeTimer !== null) window.clearTimeout(resizeTimer);
      observer.disconnect();
      unsubOutput();
      dataDisp.dispose();
      selectionDisp.dispose();
      linkDisp.dispose();
      webglAddon?.dispose();
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
      searchRef.current = null;
    };
    // Recreate xterm view only when session or renderer mode switches
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session.sessionId, preferences.terminalRenderer]);

  useEffect(() => {
    if (isFocused) {
      termRef.current?.focus();
    }
  }, [isFocused]);

  return (
    <div
      onClick={onFocus}
      style={{
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        display: "flex",
        flexDirection: "column",
        border: isFocused ? "1px solid var(--accent-border)" : "1px solid var(--border-subtle)",
        borderRadius: 6,
        overflow: "hidden",
        background: "var(--bg-inset)",
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "4px 8px",
          background: "var(--bg-elevated)",
          borderBottom: "1px solid var(--border-subtle)",
          fontSize: 11,
        }}
      >
        <div className="ir-toolbar-group">
          <span className={`status-dot ${session.running ? "ok" : "muted"}`} />
          <strong className="mono">{session.title}</strong>
          <span className="badge mono">{session.shell.split(/[\\/]/).pop()}</span>
          {session.rawPty && <span className="badge badge-warn">{t("term.rawPtyBadge")}</span>}
          {session.pid && <span className="badge mono">PID {session.pid}</span>}
        </div>
        <span style={{ color: "var(--text-muted)" }}>
          {rendererKind === "webgl" ? "WebGL · Unicode11" : "DOM · Unicode11"} ·{" "}
          {preferences.terminalLinkAction === "ide"
            ? t("term.linkHintIde")
            : t("term.linkHintPreview")}
        </span>
      </div>
      <div ref={hostRef} style={{ flex: 1, minHeight: 0, padding: "4px 6px" }} />
    </div>
  );
};

export const TerminalWorkspace: React.FC = () => {
  const {
    activeScope,
    activeWorkspace,
    activeWorktree,
    ptys,
    ptyBlocksBySession,
    preferences,
    syncSnapshot,
    setActiveTab,
    pushToast,
  } = useKovaStore();
  const { t } = useI18n();

  const [activeSessionId, setActiveSessionId] = useState<string | null>(null);
  const [splitSessionId, setSplitSessionId] = useState<string | null>(null);
  const [focusedPane, setFocusedPane] = useState<"primary" | "split">("primary");
  const [rawPtyMode, setRawPtyMode] = useState(preferences.terminalDefaultRawPty);
  const [customShell, setCustomShell] = useState(preferences.terminalDefaultShell);
  const [showBlocks, setShowBlocks] = useState(preferences.terminalShowBlocksDefault);
  const [blocks, setBlocks] = useState<PtyCommandBlock[]>([]);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [searchNonce, setSearchNonce] = useState(0);
  const [creating, setCreating] = useState(false);

  // Sync defaults when user updates terminal preferences
  useEffect(() => {
    setRawPtyMode(preferences.terminalDefaultRawPty);
  }, [preferences.terminalDefaultRawPty]);

  useEffect(() => {
    setCustomShell(preferences.terminalDefaultShell);
  }, [preferences.terminalDefaultShell]);

  useEffect(() => {
    setShowBlocks(preferences.terminalShowBlocksDefault);
  }, [preferences.terminalShowBlocksDefault]);

  const primarySession = useMemo(
    () => ptys.find((p) => p.sessionId === activeSessionId) ?? ptys[0] ?? null,
    [ptys, activeSessionId],
  );
  const splitSession = useMemo(
    () => (splitSessionId ? ptys.find((p) => p.sessionId === splitSessionId) ?? null : null),
    [ptys, splitSessionId],
  );

  useEffect(() => {
    if (!activeSessionId && ptys.length > 0) {
      setActiveSessionId(ptys[0].sessionId);
    }
  }, [activeSessionId, ptys]);

  const focusedSessionId =
    focusedPane === "split" && splitSession ? splitSession.sessionId : primarySession?.sessionId ?? null;

  useEffect(() => {
    if (!focusedSessionId) {
      setBlocks([]);
      return;
    }
    void kovaApi
      .ptyBlocks(focusedSessionId, 30)
      .then((res) => setBlocks(res.blocks))
      .catch(() => {});
  }, [focusedSessionId, ptyBlocksBySession]);

  const createTerminal = useCallback(
    async (openAsSplit = false) => {
      setCreating(true);
      try {
        const cwd = activeWorktree?.path ?? activeWorkspace?.rootPath;
        const created = await kovaApi.ptyCreate({
          scope: activeScope,
          title: customShell
            ? customShell.split(/[\\/]/).pop()
            : activeWorkspace
              ? `${activeWorkspace.name} shell`
              : "Login Shell",
          shell: customShell.trim() || undefined,
          cwd,
          cols: 120,
          rows: 34,
          rawPty: rawPtyMode,
        });
        await syncSnapshot();
        if (openAsSplit && primarySession) {
          setSplitSessionId(created.sessionId);
          setFocusedPane("split");
        } else {
          setActiveSessionId(created.sessionId);
          setFocusedPane("primary");
        }
      } catch (err) {
        pushToast(
          "err",
          t("term.toastSpawnFail"),
          err instanceof Error ? err.message : String(err),
        );
      } finally {
        setCreating(false);
      }
    },
    [
      activeScope,
      activeWorkspace,
      activeWorktree,
      customShell,
      primarySession,
      pushToast,
      rawPtyMode,
      syncSnapshot,
      t,
    ],
  );

  const closeTerminal = async (sessionId: string) => {
    try {
      await kovaApi.ptyClose(sessionId);
      if (splitSessionId === sessionId) setSplitSessionId(null);
      if (activeSessionId === sessionId) {
        const next = ptys.find((p) => p.sessionId !== sessionId);
        setActiveSessionId(next?.sessionId ?? null);
      }
      await syncSnapshot();
    } catch (err) {
      pushToast(
        "err",
        t("term.toastCloseFail"),
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  const diagnoseFailedBlock = async (block: PtyCommandBlock) => {
    try {
      await kovaApi.moduleRunTask({
        moduleId: "kova-fullstack",
        taskId: "diagnose_output",
        scope: activeScope,
        input: {
          text: `$ ${block.command}\n${block.cleanOutput}`,
          source: `pty:${block.sessionId}`,
        },
      });
      await syncSnapshot();
      pushToast("ok", t("term.toastDiagnosed"), t("term.toastDiagnosedDetail"));
      setActiveTab("cockpit");
    } catch (err) {
      pushToast(
        "err",
        t("term.toastDiagnoseFail"),
        err instanceof Error ? err.message : String(err),
      );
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
          padding: "6px 10px",
          background: "var(--bg-surface)",
          borderBottom: "1px solid var(--border-subtle)",
        }}
      >
        <div className="tab-strip" style={{ overflowX: "auto", maxWidth: "52%" }}>
          {ptys.map((p) => {
            const isPrimary = primarySession?.sessionId === p.sessionId;
            const isSplit = splitSession?.sessionId === p.sessionId;
            return (
              <div
                key={p.sessionId}
                className={`tab-btn${isPrimary || isSplit ? " active" : ""}`}
                style={{ display: "inline-flex", alignItems: "center", gap: 6, cursor: "pointer" }}
                onClick={() => {
                  setActiveSessionId(p.sessionId);
                  setFocusedPane("primary");
                }}
              >
                <span className={`status-dot ${p.running ? "ok" : "muted"}`} />
                <span className="mono">{p.title}</span>
                {isSplit && <span className="badge" style={{ fontSize: 9 }}>R</span>}
                <button
                  type="button"
                  className="btn btn-ghost btn-xs"
                  style={{ padding: 0, width: 14, height: 14 }}
                  title={t("term.closePtyTitle")}
                  onClick={(e) => {
                    e.stopPropagation();
                    void closeTerminal(p.sessionId);
                  }}
                >
                  <X size={11} />
                </button>
              </div>
            );
          })}
          <button
            type="button"
            className="btn btn-xs btn-primary"
            disabled={creating}
            onClick={() => void createTerminal(false)}
          >
            <Plus size={12} />
            {t("term.newTerminal")}
          </button>
        </div>

        <div className="ir-toolbar-group">
          <select
            className="select select-sm"
            style={{ width: 128, padding: "2px 6px" }}
            value={customShell}
            onChange={(e) => setCustomShell(e.target.value)}
            title={t("term.shellSelectTitle")}
          >
            <option value="">{t("term.defaultShell")}</option>
            <option value="/bin/zsh">zsh (OMZ/p10k)</option>
            <option value="/bin/bash">bash</option>
            <option value="/bin/sh">sh</option>
          </select>

          <label
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 4,
              fontSize: 11.5,
              color: rawPtyMode ? "var(--warn)" : "var(--text-secondary)",
            }}
            title={t("term.rawPtyTitle")}
          >
            <input
              type="checkbox"
              checked={rawPtyMode}
              onChange={(e) => setRawPtyMode(e.target.checked)}
            />
            {t("term.rawPty")}
          </label>

          <button
            type="button"
            className={`btn btn-xs${splitSession ? " btn-primary" : ""}`}
            disabled={creating}
            onClick={() => {
              if (splitSession) {
                setSplitSessionId(null);
              } else {
                const other = ptys.find((p) => p.sessionId !== primarySession?.sessionId);
                if (other) {
                  setSplitSessionId(other.sessionId);
                  setFocusedPane("split");
                } else {
                  void createTerminal(true);
                }
              }
            }}
            title={t("term.splitTitle")}
          >
            <Columns2 size={12} />
            {t("term.split")}
          </button>

          <button
            type="button"
            className={`btn btn-xs${searchOpen ? " btn-primary" : ""}`}
            onClick={() => setSearchOpen((o) => !o)}
            title={t("term.searchTitle")}
          >
            <Search size={12} />
          </button>

          <button
            type="button"
            className={`btn btn-xs${showBlocks ? " btn-primary" : ""}`}
            onClick={() => setShowBlocks((o) => !o)}
            title={t("term.blocksTitle")}
          >
            <ListChecks size={12} />
            {t("term.blocks", { count: blocks.length })}
          </button>
        </div>
      </div>

      {searchOpen && (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 6,
            padding: "5px 10px",
            background: "var(--bg-elevated)",
            borderBottom: "1px solid var(--border-subtle)",
          }}
        >
          <input
            type="text"
            className="input input-sm"
            style={{ maxWidth: 260 }}
            placeholder={t("term.findPlaceholder")}
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && setSearchNonce((n) => n + 1)}
            autoFocus
          />
          <button
            type="button"
            className="btn btn-xs"
            onClick={() => setSearchNonce((n) => n + 1)}
          >
            {t("term.findNext")}
          </button>
          <button type="button" className="btn btn-ghost btn-xs" onClick={() => setSearchOpen(false)}>
            <X size={12} />
          </button>
        </div>
      )}

      <div style={{ flex: 1, minHeight: 0, display: "flex", overflow: "hidden", padding: 8, gap: 8 }}>
        {!primarySession ? (
          <div className="panel" style={{ flex: 1, display: "flex", alignItems: "center", justifyContent: "center" }}>
            <div className="empty-state">
              <TerminalSquare size={32} style={{ color: "var(--accent)" }} />
              <strong>{t("term.emptyTitle")}</strong>
              <span style={{ fontSize: 12, maxWidth: 440 }}>{t("term.emptyDesc")}</span>
              <button
                type="button"
                className="btn btn-primary"
                disabled={creating}
                onClick={() => void createTerminal(false)}
              >
                <Plus size={14} />
                {t("term.openLoginShell")}
              </button>
            </div>
          </div>
        ) : (
          <div style={{ flex: 1, minWidth: 0, minHeight: 0, display: "flex", gap: 8 }}>
            <TerminalPane
              session={primarySession}
              isFocused={focusedPane === "primary"}
              onFocus={() => setFocusedPane("primary")}
              searchQuery={focusedPane === "primary" ? searchQuery : ""}
              searchNonce={searchNonce}
            />
            {splitSession && (
              <TerminalPane
                session={splitSession}
                isFocused={focusedPane === "split"}
                onFocus={() => setFocusedPane("split")}
                searchQuery={focusedPane === "split" ? searchQuery : ""}
                searchNonce={searchNonce}
              />
            )}
          </div>
        )}

        {showBlocks && primarySession && (
          <aside
            className="panel"
            style={{
              width: 268,
              minWidth: 230,
              display: "flex",
              flexDirection: "column",
              overflow: "hidden",
            }}
          >
            <div className="panel-header" style={{ padding: "7px 10px" }}>
              <span className="panel-title" style={{ fontSize: 12 }}>
                {t("term.blocksHeader")}
              </span>
              <span className="badge">{blocks.length}</span>
            </div>
            <div style={{ flex: 1, overflow: "auto", padding: 8, display: "flex", flexDirection: "column", gap: 6 }}>
              {blocks.length === 0 ? (
                <div style={{ fontSize: 11.5, color: "var(--text-muted)", padding: 6 }}>
                  {t("term.blocksEmpty")}
                </div>
              ) : (
                blocks.map((b) => {
                  const failed = b.exitCode !== undefined && b.exitCode !== 0;
                  return (
                    <div
                      key={b.id}
                      style={{
                        padding: "7px 8px",
                        borderRadius: 6,
                        background: "var(--bg-elevated)",
                        border: `1px solid ${failed ? "var(--err-border)" : "var(--border-subtle)"}`,
                        fontSize: 11.5,
                        display: "flex",
                        flexDirection: "column",
                        gap: 4,
                      }}
                    >
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 4 }}>
                        <span style={{ display: "inline-flex", alignItems: "center", gap: 5, minWidth: 0 }}>
                          {failed ? (
                            <XCircle size={12} style={{ color: "var(--err)", flexShrink: 0 }} />
                          ) : (
                            <CheckCircle2 size={12} style={{ color: "var(--ok)", flexShrink: 0 }} />
                          )}
                          <strong
                            className="mono"
                            style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
                            title={b.command}
                          >
                            {b.command || "(command)"}
                          </strong>
                        </span>
                        {b.exitCode !== undefined && (
                          <span className={`badge mono ${failed ? "badge-err" : "badge-ok"}`}>
                            {b.exitCode}
                          </span>
                        )}
                      </div>

                      {b.cleanOutput && (
                        <pre
                          className="mono"
                          style={{
                            margin: 0,
                            padding: 5,
                            borderRadius: 4,
                            background: "var(--bg-inset)",
                            fontSize: 10.5,
                            maxHeight: 68,
                            overflow: "hidden",
                            color: "var(--text-secondary)",
                            whiteSpace: "pre-wrap",
                          }}
                        >
                          {b.cleanOutput.slice(0, 240)}
                        </pre>
                      )}

                      <div style={{ display: "flex", gap: 4 }}>
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => {
                            void navigator.clipboard
                              ?.writeText(`$ ${b.command}\n${b.cleanOutput}`)
                              .catch(() => {});
                            pushToast("ok", t("term.toastCopiedClean"));
                          }}
                        >
                          <Copy size={10} />
                          {t("term.copyClean")}
                        </button>
                        {failed && (
                          <button
                            type="button"
                            className="btn btn-xs btn-warn"
                            onClick={() => void diagnoseFailedBlock(b)}
                          >
                            <Sparkles size={10} />
                            {t("term.diagnose")}
                          </button>
                        )}
                      </div>
                    </div>
                  );
                })
              )}
            </div>
          </aside>
        )}
      </div>
    </div>
  );
};
