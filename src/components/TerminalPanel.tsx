import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Terminal as XTerm, type ILink, type ILinkProvider, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import "@xterm/xterm/css/xterm.css";
import {
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Columns2,
  Copy,
  Eraser,
  Plus,
  Search,
  Terminal as TerminalIcon,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import * as api from "../api/kova";
import type { PtySessionInfo, ShellInfo } from "../types/kova";

interface CommandBlock {
  id: number;
  startLine: number;
  outputStartLine: number;
  endLine?: number;
  exitCode?: number;
}

interface TerminalPanelProps {
  visible: boolean;
  projectId?: string | null;
  cwd: string;
  onJumpToFile: (filePath: string, line?: number) => void;
  onNotify: (kind: "ok" | "error", text: string) => void;
}

const DARK_THEME: ITheme = {
  background: "#141518",
  foreground: "#e8e8ee",
  cursor: "#0a84ff",
  cursorAccent: "#141518",
  selectionBackground: "rgba(10, 132, 255, 0.34)",
  black: "#1e2024",
  red: "#ff5f56",
  green: "#30d158",
  yellow: "#ffd60a",
  blue: "#0a84ff",
  magenta: "#bf5af2",
  cyan: "#64d2ff",
  white: "#e5e5ea",
  brightBlack: "#636366",
  brightRed: "#ff6961",
  brightGreen: "#32d74b",
  brightYellow: "#ffe620",
  brightBlue: "#409cff",
  brightMagenta: "#da8fff",
  brightCyan: "#70d7ff",
  brightWhite: "#ffffff",
};

const LIGHT_THEME: ITheme = {
  background: "#fafafa",
  foreground: "#1d1d1f",
  cursor: "#007aff",
  cursorAccent: "#ffffff",
  selectionBackground: "rgba(0, 122, 255, 0.22)",
  black: "#1d1d1f",
  red: "#d70015",
  green: "#248a3d",
  yellow: "#b25000",
  blue: "#0066d6",
  magenta: "#8944ab",
  cyan: "#0071a4",
  white: "#d1d1d6",
  brightBlack: "#6e6e73",
  brightRed: "#ff3b30",
  brightGreen: "#28cd41",
  brightYellow: "#c96a00",
  brightBlue: "#007aff",
  brightMagenta: "#af52de",
  brightCyan: "#32ade6",
  brightWhite: "#ffffff",
};

function getSystemTheme(): ITheme {
  if (typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: dark)").matches) {
    return DARK_THEME;
  }
  return LIGHT_THEME;
}

/** Matches path/to/file.ext:line(:col) references in terminal lines (ignoring http/https URLs). */
const FILE_LINE_RE =
  /(?:^|[\s"'(\[])((?:[A-Za-z]:[\\/]|[./~]|[\w.-]+[\\/])?[\w./\\-]+\.(?:rs|ts|tsx|js|jsx|mts|cts|mjs|cjs|py|go|java|c|h|cc|cpp|hpp|cs|rb|php|swift|kt|vue|svelte|css|scss|html|json|yaml|yml|toml|md|sql|sh|ld|S|s)):(\d+)(?::(\d+))?/g;

interface SingleTerminalPaneProps {
  session: PtySessionInfo;
  visible: boolean;
  isFocused: boolean;
  onFocus: () => void;
  onJumpToFile: (filePath: string, line?: number) => void;
  onNotify: (kind: "ok" | "error", text: string) => void;
  onRegisterHandle: (
    sessionId: string,
    handle: {
      write: (data: string) => void;
      clear: () => void;
      fit: () => void;
      searchNext: (q: string) => boolean;
      searchPrev: (q: string) => boolean;
      copyLastCommandOutput: () => void;
      focus: () => void;
    } | null
  ) => void;
  onBlocksChange: (sessionId: string, blocks: CommandBlock[]) => void;
}

const SingleTerminalPane: React.FC<SingleTerminalPaneProps> = ({
  session,
  visible,
  isFocused,
  onFocus,
  onJumpToFile,
  onNotify,
  onRegisterHandle,
  onBlocksChange,
}) => {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<XTerm | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const searchRef = useRef<SearchAddon | null>(null);
  const blocksRef = useRef<CommandBlock[]>([]);
  const blockSeqRef = useRef(0);
  const jumpRef = useRef(onJumpToFile);
  jumpRef.current = onJumpToFile;
  const notifyRef = useRef(onNotify);
  notifyRef.current = onNotify;
  const blocksCbRef = useRef(onBlocksChange);
  blocksCbRef.current = onBlocksChange;

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;

    const term = new XTerm({
      allowProposedApi: true,
      cursorBlink: true,
      cursorStyle: "bar",
      fontFamily: '"SF Mono", ui-monospace, Menlo, Monaco, Consolas, monospace',
      fontSize: 12.5,
      lineHeight: 1.32,
      scrollback: 10000,
      theme: getSystemTheme(),
      convertEol: false,
    });

    const fitAddon = new FitAddon();
    const searchAddon = new SearchAddon();
    const webLinksAddon = new WebLinksAddon();
    const unicode11Addon = new Unicode11Addon();

    term.loadAddon(fitAddon);
    term.loadAddon(searchAddon);
    term.loadAddon(webLinksAddon);
    term.loadAddon(unicode11Addon);
    term.unicode.activeVersion = "11";

    term.open(el);

    // WebGL hardware acceleration with silent graceful fallback to default renderer
    try {
      const webgl = new WebglAddon();
      webgl.onContextLoss(() => {
        try {
          webgl.dispose();
        } catch {
          // ignore
        }
      });
      term.loadAddon(webgl);
    } catch {
      // Silently stay on default DOM/Canvas renderer
    }

    // Custom link provider for clickable file:line(:col) -> jump to central read-only preview
    const linkProvider: ILinkProvider = {
      provideLinks(bufferLineNumber: number, callback: (links: ILink[] | undefined) => void) {
        const bufLine = term.buffer.active.getLine(bufferLineNumber - 1);
        if (!bufLine) {
          callback(undefined);
          return;
        }
        const text = bufLine.translateToString(true);
        if (!text || text.length > 2048) {
          callback(undefined);
          return;
        }
        const links: ILink[] = [];
        FILE_LINE_RE.lastIndex = 0;
        let m: RegExpExecArray | null;
        while ((m = FILE_LINE_RE.exec(text)) !== null) {
          const filePath = m[1];
          const lineNum = parseInt(m[2], 10);
          if (!filePath || !Number.isFinite(lineNum)) continue;
          // Skip http:// or https:// fragments
          const before = text.slice(Math.max(0, m.index - 8), m.index + 2);
          if (before.includes("://")) continue;

          const matchOffset = m[0].indexOf(filePath);
          const startX = m.index + Math.max(0, matchOffset) + 1;
          const fullTokenLen = m[0].length - Math.max(0, matchOffset);
          const endX = startX + fullTokenLen - 1;
          links.push({
            range: {
              start: { x: startX, y: bufferLineNumber },
              end: { x: endX, y: bufferLineNumber },
            },
            text: `${filePath}:${lineNum}`,
            activate() {
              jumpRef.current(filePath, lineNum);
            },
          });
        }
        callback(links.length > 0 ? links : undefined);
      },
    };
    const linkDisp = term.registerLinkProvider(linkProvider);

    // OSC 133 command block parser (A=prompt start, B=cmd start, C=output start, D;code=cmd done)
    const oscDisp = term.parser.registerOscHandler(133, (data: string) => {
      const parts = data.split(";");
      const marker = parts[0];
      const curAbsLine = term.buffer.active.baseY + term.buffer.active.cursorY;

      if (marker === "A" || marker === "B") {
        // Prompt or command input start
        const blk: CommandBlock = {
          id: ++blockSeqRef.current,
          startLine: curAbsLine,
          outputStartLine: curAbsLine,
        };
        blocksRef.current = [...blocksRef.current.slice(-49), blk];
        blocksCbRef.current(session.sessionId, blocksRef.current);
      } else if (marker === "C") {
        const last = blocksRef.current[blocksRef.current.length - 1];
        if (last && last.endLine === undefined) {
          last.outputStartLine = curAbsLine;
        } else {
          blocksRef.current = [
            ...blocksRef.current.slice(-49),
            { id: ++blockSeqRef.current, startLine: curAbsLine, outputStartLine: curAbsLine },
          ];
        }
        blocksCbRef.current(session.sessionId, [...blocksRef.current]);
      } else if (marker === "D") {
        const code = parts[1] !== undefined && parts[1] !== "" ? parseInt(parts[1], 10) : 0;
        const last = blocksRef.current[blocksRef.current.length - 1];
        if (last) {
          last.endLine = curAbsLine;
          last.exitCode = Number.isFinite(code) ? code : 0;
          blocksCbRef.current(session.sessionId, [...blocksRef.current]);
        }
      }
      return true;
    });

    // Forward keystrokes to kernel PTY
    const dataDisp = term.onData((chunk) => {
      api.ptyWrite(session.sessionId, chunk).catch(() => {});
    });

    const syncFit = () => {
      if (!el.offsetWidth || !el.offsetHeight) return;
      try {
        fitAddon.fit();
        if (term.cols > 0 && term.rows > 0) {
          api.ptyResize(session.sessionId, term.cols, term.rows).catch(() => {});
        }
      } catch {
        // ignore layout race
      }
    };

    // Hydrate existing scrollback snapshot from persistent kernel PTY
    let alive = true;
    api
      .ptySnapshot(session.sessionId)
      .then((snap) => {
        if (!alive) return;
        if (snap.rawBuffer) {
          term.write(snap.rawBuffer);
        }
        syncFit();
      })
      .catch(() => {
        syncFit();
      });

    // Debounced 30ms ResizeObserver
    let resizeTimer: number | null = null;
    const ro = new ResizeObserver(() => {
      if (resizeTimer) window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(syncFit, 30);
    });
    ro.observe(el);

    // Sync system light/dark theme live
    const mq = window.matchMedia?.("(prefers-color-scheme: dark)");
    const onThemeChange = () => {
      term.options.theme = getSystemTheme();
    };
    mq?.addEventListener?.("change", onThemeChange);

    termRef.current = term;
    fitRef.current = fitAddon;
    searchRef.current = searchAddon;

    onRegisterHandle(session.sessionId, {
      write: (data: string) => term.write(data),
      clear: () => term.clear(),
      fit: syncFit,
      searchNext: (q: string) => (q ? searchAddon.findNext(q) : false),
      searchPrev: (q: string) => (q ? searchAddon.findPrevious(q) : false),
      copyLastCommandOutput: () => {
        const blocks = blocksRef.current;
        const lastDone = [...blocks].reverse().find((b) => b.endLine !== undefined);
        if (lastDone && lastDone.endLine !== undefined) {
          const lines: string[] = [];
          const start = Math.max(0, lastDone.outputStartLine);
          const end = Math.min(term.buffer.active.length - 1, lastDone.endLine);
          for (let i = start; i <= end; i++) {
            const bl = term.buffer.active.getLine(i);
            if (bl) lines.push(bl.translateToString(true));
          }
          const txt = lines.join("\n").trim();
          if (txt) {
            navigator.clipboard?.writeText(txt);
            notifyRef.current("ok", `已复制命令块输出 (${lines.length} 行)`);
            return;
          }
        }
        // Fallback: copy clean ANSI-stripped tail from kernel PTY
        api
          .ptyReadCleanTail(session.sessionId, 80)
          .then((clean) => {
            navigator.clipboard?.writeText(clean);
            notifyRef.current("ok", "已复制最近终端纯文本输出");
          })
          .catch((err) => notifyRef.current("error", api.parseError(err)));
      },
      focus: () => term.focus(),
    });

    return () => {
      alive = false;
      onRegisterHandle(session.sessionId, null);
      if (resizeTimer) window.clearTimeout(resizeTimer);
      ro.disconnect();
      mq?.removeEventListener?.("change", onThemeChange);
      linkDisp.dispose();
      oscDisp.dispose();
      dataDisp.dispose();
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
      searchRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session.sessionId]);

  useEffect(() => {
    if (visible && fitRef.current && termRef.current) {
      const id = window.setTimeout(() => {
        try {
          fitRef.current?.fit();
          if (termRef.current) {
            api
              .ptyResize(session.sessionId, termRef.current.cols, termRef.current.rows)
              .catch(() => {});
          }
        } catch {
          // ignore
        }
      }, 30);
      return () => window.clearTimeout(id);
    }
  }, [visible, session.sessionId]);

  return (
    <div
      className={`term-pane ${isFocused ? "focused" : ""}`}
      onMouseDown={onFocus}
    >
      <div ref={containerRef} className="term-xterm-host" />
      {!session.alive && (
        <div className="term-exit-banner mono">
          进程已退出 (exit {session.exitCode ?? 0})
        </div>
      )}
    </div>
  );
};

export const TerminalPanel: React.FC<TerminalPanelProps> = ({
  visible,
  projectId,
  cwd,
  onJumpToFile,
  onNotify,
}) => {
  const [shells, setShells] = useState<ShellInfo[]>([]);
  const [selectedShell, setSelectedShell] = useState<string>("");
  const [sessions, setSessions] = useState<PtySessionInfo[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [splitId, setSplitId] = useState<string | null>(null);
  const [focusedId, setFocusedId] = useState<string | null>(null);
  const [showSearch, setShowSearch] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [blocksBySession, setBlocksBySession] = useState<Record<string, CommandBlock[]>>({});

  const handlesRef = useRef<
    Map<
      string,
      {
        write: (data: string) => void;
        clear: () => void;
        fit: () => void;
        searchNext: (q: string) => boolean;
        searchPrev: (q: string) => boolean;
        copyLastCommandOutput: () => void;
        focus: () => void;
      }
    >
  >(new Map());
  const autoCreatedRef = useRef(false);
  const searchInputRef = useRef<HTMLInputElement | null>(null);

  const registerHandle = useCallback(
    (
      sessionId: string,
      handle: {
        write: (data: string) => void;
        clear: () => void;
        fit: () => void;
        searchNext: (q: string) => boolean;
        searchPrev: (q: string) => boolean;
        copyLastCommandOutput: () => void;
        focus: () => void;
      } | null
    ) => {
      if (handle) {
        handlesRef.current.set(sessionId, handle);
      } else {
        handlesRef.current.delete(sessionId);
      }
    },
    []
  );

  const createSession = useCallback(
    async (shellId?: string, asSplit = false) => {
      try {
        const info = await api.ptyCreate({
          projectId: projectId ?? null,
          cwd: cwd || null,
          shell: shellId || selectedShell || null,
          cols: 100,
          rows: 26,
        });
        setSessions((prev) => [...prev, info]);
        if (asSplit && activeId) {
          setSplitId(info.sessionId);
        } else {
          setActiveId(info.sessionId);
        }
        setFocusedId(info.sessionId);
      } catch (err) {
        onNotify("error", api.parseError(err));
      }
    },
    [projectId, cwd, selectedShell, activeId, onNotify]
  );

  // Load available OS shells & existing persistent PTY sessions once
  useEffect(() => {
    let active = true;
    Promise.all([api.listAvailableShells(), api.ptyList()])
      .then(([avail, existing]) => {
        if (!active) return;
        setShells(avail);
        const def = avail.find((s) => s.isDefault) ?? avail[0];
        if (def) setSelectedShell(def.id);
        setSessions(existing);
        if (existing.length > 0) {
          setActiveId((cur) => cur ?? existing[0].sessionId);
          setFocusedId((cur) => cur ?? existing[0].sessionId);
        }
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  // Lazily spawn the first shell when the terminal tab becomes visible with 0 sessions
  useEffect(() => {
    if (visible && sessions.length === 0 && !autoCreatedRef.current) {
      autoCreatedRef.current = true;
      createSession();
    }
  }, [visible, sessions.length, createSession]);

  // Direct high-throughput event listener for PtyOutput / PtyExit (bypasses React parent state!)
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    api
      .subscribeKernelEvents((ev) => {
        if (ev.type === "ptyOutput") {
          handlesRef.current.get(ev.sessionId)?.write(ev.data);
        } else if (ev.type === "ptyExit") {
          setSessions((prev) =>
            prev.map((s) =>
              s.sessionId === ev.sessionId
                ? { ...s, alive: false, exitCode: ev.exitCode ?? null }
                : s
            )
          );
        }
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      unlisten?.();
    };
  }, []);

  // Keyboard shortcut Cmd/Ctrl+F when terminal is visible & focused
  useEffect(() => {
    if (!visible) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f") {
        const activeEl = document.activeElement;
        if (activeEl && activeEl.closest(".term-panel")) {
          e.preventDefault();
          setShowSearch(true);
          window.setTimeout(() => searchInputRef.current?.focus(), 20);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [visible]);

  const handleCloseSession = async (sessionId: string) => {
    try {
      await api.ptyClose(sessionId);
    } catch {
      // ignore
    }
    setSessions((prev) => {
      const next = prev.filter((s) => s.sessionId !== sessionId);
      if (activeId === sessionId) {
        const replacement = next.find((s) => s.sessionId !== splitId) ?? next[0] ?? null;
        setActiveId(replacement?.sessionId ?? null);
      }
      if (splitId === sessionId) {
        setSplitId(null);
      }
      if (focusedId === sessionId) {
        setFocusedId(next[0]?.sessionId ?? null);
      }
      return next;
    });
  };

  const targetSessionId = focusedId || activeId;
  const activeSession = useMemo(
    () => sessions.find((s) => s.sessionId === activeId) ?? sessions[0] ?? null,
    [sessions, activeId]
  );
  const splitSession = useMemo(
    () => (splitId && splitId !== activeSession?.sessionId ? sessions.find((s) => s.sessionId === splitId) ?? null : null),
    [sessions, splitId, activeSession?.sessionId]
  );

  const activeBlocks = targetSessionId ? blocksBySession[targetSessionId] ?? [] : [];
  const lastDoneBlock = [...activeBlocks].reverse().find((b) => b.endLine !== undefined);

  const handleBlocksChange = useCallback((sid: string, blocks: CommandBlock[]) => {
    setBlocksBySession((prev) => ({ ...prev, [sid]: blocks }));
  }, []);

  return (
    <div className="term-panel">
      <div className="term-toolbar">
        <div className="term-tabs-strip">
          {sessions.map((s, idx) => {
            const isPrimary = s.sessionId === activeSession?.sessionId;
            const isSplit = s.sessionId === splitSession?.sessionId;
            return (
              <div
                key={s.sessionId}
                className={`term-tab ${isPrimary ? "active" : ""} ${isSplit ? "split-active" : ""}`}
                onClick={() => {
                  setActiveId(s.sessionId);
                  setFocusedId(s.sessionId);
                }}
              >
                <span className={`term-dot ${s.alive ? "alive" : "dead"}`} />
                <TerminalIcon size={11} />
                <span className="truncate">
                  {s.title} #{idx + 1}
                </span>
                <button
                  className="term-tab-close"
                  title="关闭终端会话"
                  onClick={(e) => {
                    e.stopPropagation();
                    handleCloseSession(s.sessionId);
                  }}
                >
                  <X size={10} />
                </button>
              </div>
            );
          })}
        </div>

        <div className="term-toolbar-actions">
          {shells.length > 0 && (
            <select
              className="term-shell-select"
              value={selectedShell}
              onChange={(e) => setSelectedShell(e.target.value)}
              title="选择新建终端的 Shell"
            >
              {shells.map((sh) => (
                <option key={sh.id} value={sh.id}>
                  {sh.name}
                </option>
              ))}
            </select>
          )}

          <button
            className="btn-ghost btn-xs"
            onClick={() => createSession(selectedShell, false)}
            title="新建终端标签"
          >
            <Plus size={12} /> 新建
          </button>

          <button
            className={`icon-btn xs ${splitSession ? "active-toggle" : ""}`}
            onClick={() => {
              if (splitSession) {
                setSplitId(null);
              } else {
                const other = sessions.find((s) => s.sessionId !== activeSession?.sessionId);
                if (other) {
                  setSplitId(other.sessionId);
                } else {
                  createSession(selectedShell, true);
                }
              }
            }}
            title={splitSession ? "关闭终端分屏" : "左右分屏终端"}
          >
            <Columns2 size={12} />
          </button>

          <button
            className={`icon-btn xs ${showSearch ? "active-toggle" : ""}`}
            onClick={() => {
              setShowSearch((v) => !v);
              window.setTimeout(() => searchInputRef.current?.focus(), 20);
            }}
            title="终端内搜索 (⌘/Ctrl+F)"
          >
            <Search size={12} />
          </button>

          <button
            className="icon-btn xs"
            disabled={!targetSessionId}
            onClick={() => targetSessionId && handlesRef.current.get(targetSessionId)?.clear()}
            title="清屏"
          >
            <Eraser size={12} />
          </button>

          <button
            className="btn-ghost btn-xs"
            disabled={!targetSessionId}
            onClick={() =>
              targetSessionId &&
              handlesRef.current.get(targetSessionId)?.copyLastCommandOutput()
            }
            title="复制最近一次命令块或纯文本输出（自动去除 ANSI 转义符）"
          >
            <Copy size={11} /> 复制输出
          </button>

          {targetSessionId && (
            <button
              className="icon-btn xs"
              onClick={() => handleCloseSession(targetSessionId)}
              title="终止并关闭当前终端"
            >
              <Trash2 size={12} />
            </button>
          )}
        </div>
      </div>

      {showSearch && (
        <div className="term-searchbar">
          <Search size={12} className="text-muted" />
          <input
            ref={searchInputRef}
            type="text"
            value={searchQuery}
            onChange={(e) => {
              setSearchQuery(e.target.value);
              if (targetSessionId && e.target.value) {
                handlesRef.current.get(targetSessionId)?.searchNext(e.target.value);
              }
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && targetSessionId && searchQuery) {
                if (e.shiftKey) {
                  handlesRef.current.get(targetSessionId)?.searchPrev(searchQuery);
                } else {
                  handlesRef.current.get(targetSessionId)?.searchNext(searchQuery);
                }
              } else if (e.key === "Escape") {
                setShowSearch(false);
              }
            }}
            placeholder="搜索终端输出..."
          />
          <button
            className="icon-btn xs"
            onClick={() => targetSessionId && handlesRef.current.get(targetSessionId)?.searchPrev(searchQuery)}
            title="上一个匹配"
          >
            <ChevronUp size={12} />
          </button>
          <button
            className="icon-btn xs"
            onClick={() => targetSessionId && handlesRef.current.get(targetSessionId)?.searchNext(searchQuery)}
            title="下一个匹配"
          >
            <ChevronDown size={12} />
          </button>
          <button className="icon-btn xs" onClick={() => setShowSearch(false)}>
            <X size={12} />
          </button>
        </div>
      )}

      <div className="term-stage-row">
        <div className={`term-panes ${splitSession ? "is-split" : ""}`}>
          {sessions.length === 0 ? (
            <div className="term-empty">
              <TerminalIcon size={22} className="text-muted" />
              <span className="text-muted">暂无活动终端会话</span>
              <button className="btn-primary btn-xs" onClick={() => createSession()}>
                <Plus size={12} /> 启动终端
              </button>
            </div>
          ) : (
            sessions.map((s) => {
              const shown =
                s.sessionId === activeSession?.sessionId ||
                s.sessionId === splitSession?.sessionId;
              return (
                <div
                  key={s.sessionId}
                  className="term-pane-slot"
                  style={{ display: shown ? "flex" : "none" }}
                >
                  <SingleTerminalPane
                    session={s}
                    visible={visible && shown}
                    isFocused={focusedId === s.sessionId}
                    onFocus={() => setFocusedId(s.sessionId)}
                    onJumpToFile={onJumpToFile}
                    onNotify={onNotify}
                    onRegisterHandle={registerHandle}
                    onBlocksChange={handleBlocksChange}
                  />
                </div>
              );
            })
          )}
        </div>

        {/* Right-edge OSC 133 Command Block Indicator Gutter */}
        {activeBlocks.length > 0 && (
          <div className="term-osc-gutter" title="OSC 133 命令块状态轨迹">
            {activeBlocks.slice(-14).map((blk) => {
              const ok = blk.exitCode === undefined || blk.exitCode === 0;
              return (
                <button
                  key={blk.id}
                  className={`term-osc-dot ${blk.exitCode === undefined ? "running" : ok ? "ok" : "err"}`}
                  title={
                    blk.exitCode === undefined
                      ? `命令 #${blk.id} 运行中`
                      : `命令 #${blk.id} 退出码 ${blk.exitCode}（点击复制输出）`
                  }
                  onClick={() =>
                    targetSessionId &&
                    handlesRef.current.get(targetSessionId)?.copyLastCommandOutput()
                  }
                >
                  {blk.exitCode !== undefined &&
                    (ok ? <CheckCircle2 size={10} /> : <XCircle size={10} />)}
                </button>
              );
            })}
            {lastDoneBlock && (
              <span className="term-osc-code mono">
                {lastDoneBlock.exitCode}
              </span>
            )}
          </div>
        )}
      </div>
    </div>
  );
};
