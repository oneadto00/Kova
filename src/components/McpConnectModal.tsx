import React, { useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Copy,
  Plug,
  RefreshCw,
  Terminal,
  Wrench,
  X,
} from "lucide-react";
import * as api from "../api/kova";
import type { McpClientConfig, McpStatusResponse } from "../types/kova";

interface McpConnectModalProps {
  initialStatus: McpStatusResponse | null;
  onStatusUpdated: (next: McpStatusResponse) => void;
  onNotify: (kind: "ok" | "error", text: string) => void;
  onClose: () => void;
}

const CLIENT_TABS: Array<{ id: string; label: string }> = [
  { id: "claude", label: "Claude Code" },
  { id: "codex", label: "OpenAI Codex" },
  { id: "antigravity", label: "Antigravity" },
  { id: "cursor", label: "Cursor" },
  { id: "dsh", label: "dsh" },
  { id: "generic", label: "通用 stdio" },
];

function formatKiB(bytes: number): string {
  return `${Math.round(bytes / 1024)} KiB`;
}

export const McpConnectModal: React.FC<McpConnectModalProps> = ({
  initialStatus,
  onStatusUpdated,
  onNotify,
  onClose,
}) => {
  const [status, setStatus] = useState<McpStatusResponse | null>(initialStatus);
  const [selectedClient, setSelectedClient] = useState<string>("claude");
  const [clientConfig, setClientConfig] = useState<McpClientConfig | null>(null);
  const [loadingStatus, setLoadingStatus] = useState(false);
  const [loadingConfig, setLoadingConfig] = useState(false);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const refreshStatus = useCallback(async () => {
    setLoadingStatus(true);
    try {
      const next = await api.getMcpStatus();
      setStatus(next);
      onStatusUpdated(next);
    } catch (err) {
      onNotify("error", api.parseError(err));
    } finally {
      setLoadingStatus(false);
    }
  }, [onNotify, onStatusUpdated]);

  const loadClientConfig = useCallback(
    async (clientId: string) => {
      setLoadingConfig(true);
      try {
        const cfg = await api.getMcpClientConfig(clientId);
        setClientConfig(cfg);
      } catch (err) {
        onNotify("error", api.parseError(err));
      } finally {
        setLoadingConfig(false);
      }
    },
    [onNotify]
  );

  useEffect(() => {
    refreshStatus();
  }, [refreshStatus]);

  useEffect(() => {
    loadClientConfig(selectedClient);
  }, [selectedClient, loadClientConfig]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const copyText = async (key: string, text: string, label: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      onNotify("ok", `已复制 ${label}`);
      window.setTimeout(() => {
        setCopiedKey((curr) => (curr === key ? null : curr));
      }, 1800);
    } catch {
      onNotify("error", "复制到剪贴板失败");
    }
  };

  const hostOnline = status?.host.online ?? false;

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-card mcp-modal-card"
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-label="AI Agent / MCP 接入中心"
      >
        <div className="modal-head">
          <div className="mcp-head-title">
            <Plug size={16} className="text-accent" />
            <h2>AI Agent / MCP 接入中心</h2>
            <span className={`mcp-badge ${hostOnline ? "online" : "offline"}`}>
              <span className={`wb-status-lamp ${hostOnline ? "lamp-green" : "lamp-yellow"}`} />
              {hostOnline ? "本地共享宿主在线" : "宿主未启动（将走离线模式）"}
            </span>
          </div>
          <div className="btn-group">
            <button
              className="icon-btn"
              onClick={refreshStatus}
              disabled={loadingStatus}
              title="刷新 MCP 宿主状态"
            >
              <RefreshCw size={14} className={loadingStatus ? "spin" : ""} />
            </button>
            <button className="icon-btn" onClick={onClose} aria-label="关闭">
              <X size={16} />
            </button>
          </div>
        </div>

        <div className="modal-body mcp-modal-body">
          {/* 1. Shared Host IPC Status & Binary Path */}
          <div className="mcp-status-grid">
            <div className="mcp-status-card">
              <div className="mcp-card-label">本地 IPC 共享宿主（零网络端口暴露）</div>
              <div className="mcp-kv-row">
                <span className="text-muted">传输端点</span>
                <span className="mono truncate" title={status?.host.endpoint ?? ""}>
                  {status?.host.endpoint ?? "加载中..."}
                </span>
              </div>
              <div className="mcp-kv-row">
                <span className="text-muted">运行模式</span>
                <span className="mono">
                  {status?.host.mode ?? "—"} · PID {status?.host.pid ?? "—"}
                </span>
              </div>
              <div className="mcp-kv-row">
                <span className="text-muted">活跃 / 累计请求</span>
                <span className="mono">
                  {status?.host.activeClients ?? 0} 连接 · {status?.host.totalRequests ?? 0} 次调用
                  {status?.host.lastMethod ? `（最近：${status.host.lastMethod}）` : ""}
                </span>
              </div>
              {status?.hostError && (
                <div className="mcp-warn-line">
                  <AlertTriangle size={12} />
                  <span>{status.hostError}</span>
                </div>
              )}
            </div>

            <div className="mcp-status-card">
              <div className="mcp-card-label">
                <span>kova-mcp 可执行路径</span>
                {status && (
                  <span className={`mcp-bin-pill ${status.binaryFound ? "ok" : "warn"}`}>
                    {status.binaryFound ? (
                      <>
                        <CheckCircle2 size={11} /> 已就绪
                      </>
                    ) : (
                      <>
                        <AlertTriangle size={11} /> 未构建
                      </>
                    )}
                  </span>
                )}
              </div>
              <div className="mcp-path-row">
                <code className="mono truncate" title={status?.binaryPath ?? ""}>
                  {status?.binaryPath ?? "解析中..."}
                </code>
                {status?.binaryPath && (
                  <button
                    className="btn-secondary btn-xs"
                    onClick={() => copyText("bin", status.binaryPath, "kova-mcp 路径")}
                  >
                    {copiedKey === "bin" ? <Check size={12} /> : <Copy size={12} />}
                    复制
                  </button>
                )}
              </div>
              <div className="mcp-hint">
                桌面端运行时自动通过本地 IPC 共享实时服务/报错/终端/串口状态；桌面端关闭时无缝回退无头模式。
              </div>
            </div>
          </div>

          {/* 2. Client Config Generator */}
          <section className="mcp-section">
            <div className="mcp-section-head">
              <span className="mcp-section-title">一键接入主流 AI Agent</span>
              <div className="mcp-client-tabs" role="tablist">
                {CLIENT_TABS.map((tab) => (
                  <button
                    key={tab.id}
                    role="tab"
                    aria-selected={selectedClient === tab.id}
                    className={`mcp-client-tab ${selectedClient === tab.id ? "active" : ""}`}
                    onClick={() => setSelectedClient(tab.id)}
                  >
                    {tab.label}
                  </button>
                ))}
              </div>
            </div>

            {clientConfig && !loadingConfig ? (
              <div className="mcp-config-panel">
                <div className="mcp-config-meta">
                  <span className="text-muted">配置位置：</span>
                  <span className="mono">{clientConfig.configPathHint}</span>
                </div>
                <p className="mcp-config-notes">{clientConfig.notes}</p>

                {clientConfig.cliCommand && (
                  <div className="mcp-code-block">
                    <div className="mcp-code-head">
                      <span>CLI 一键添加命令</span>
                      <button
                        className="btn-ghost btn-xs"
                        onClick={() =>
                          copyText(
                            "cli",
                            clientConfig.cliCommand!,
                            `${clientConfig.displayName} CLI 命令`
                          )
                        }
                      >
                        {copiedKey === "cli" ? <Check size={12} /> : <Copy size={12} />}
                        {copiedKey === "cli" ? "已复制" : "复制命令"}
                      </button>
                    </div>
                    <pre className="mono">{clientConfig.cliCommand}</pre>
                  </div>
                )}

                <div className="mcp-code-block">
                  <div className="mcp-code-head">
                    <span>
                      {clientConfig.displayName} 配置片段 ({clientConfig.configFormat.toUpperCase()})
                    </span>
                    <button
                      className="btn-primary btn-xs"
                      onClick={() =>
                        copyText(
                          "snippet",
                          clientConfig.snippet,
                          `${clientConfig.displayName} 配置`
                        )
                      }
                    >
                      {copiedKey === "snippet" ? <Check size={12} /> : <Copy size={12} />}
                      {copiedKey === "snippet" ? "已复制" : "一键复制配置"}
                    </button>
                  </div>
                  <pre className="mono">{clientConfig.snippet}</pre>
                </div>

                <div className="mcp-verify-row">
                  <Terminal size={13} className="text-muted" />
                  <span className="text-muted">1 步连通性验证：</span>
                  <code className="mono truncate" title={clientConfig.verifyCommand}>
                    {clientConfig.verifyCommand}
                  </code>
                  <button
                    className="btn-secondary btn-xs"
                    onClick={() => copyText("verify", clientConfig.verifyCommand, "验证命令")}
                  >
                    {copiedKey === "verify" ? <Check size={12} /> : <Copy size={12} />}
                    复制
                  </button>
                </div>
              </div>
            ) : (
              <div className="mcp-loading">正在生成配置...</div>
            )}
          </section>

          {/* 3. Registered 9 Token-Efficient Tools */}
          <section className="mcp-section">
            <div className="mcp-section-head">
              <span className="mcp-section-title">
                <Wrench size={13} /> 已注册省 Token 工具清单 ({status?.tools.length ?? 9})
              </span>
              <span className="text-muted" style={{ fontSize: 11.5 }}>
                强制 UTF-8 字节上限 + ANSI 剥离 + 报错指纹去重
              </span>
            </div>

            <div className="mcp-tools-grid">
              {(status?.tools ?? []).map((tool) => (
                <div key={tool.name} className="mcp-tool-card">
                  <div className="mcp-tool-head">
                    <code className="mono mcp-tool-name">{tool.name}</code>
                    <span className="mcp-budget-pill mono">≤ {formatKiB(tool.maxBytes)}</span>
                  </div>
                  <div className="mcp-tool-desc">{tool.summary}</div>
                </div>
              ))}
            </div>
          </section>
        </div>
      </div>
    </div>
  );
};
