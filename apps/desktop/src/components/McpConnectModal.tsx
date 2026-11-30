import React, { useEffect, useState } from "react";
import { Check, Copy, Cpu, Terminal, X } from "lucide-react";
import { isTauriRuntime, nativeBridge } from "../api/daemon";
import { useKovaStore } from "../state/store";
import type { McpClientConfigResult } from "../types/protocol";

const CLIENTS = [
  { id: "claude-code", label: "Claude Code" },
  { id: "codex", label: "Codex" },
  { id: "cursor", label: "Cursor" },
  { id: "antigravity", label: "Antigravity" },
  { id: "generic", label: "Generic stdio" },
] as const;

const CORE_TOOLS = [
  { name: "kova_overview", budget: "8 KiB", desc: "Active projects, services, DB health & diagnostics" },
  { name: "kova_diagnostics", budget: "16 KiB", desc: "Deduplicated errors + R1/R2/R3 remediations" },
  { name: "kova_runtime", budget: "16 KiB", desc: "Service status, checks & ANSI-clean tail logs" },
  { name: "kova_terminal", budget: "16 KiB", desc: "Active PTY sessions & clean OSC 133 command blocks" },
  { name: "kova_inspect", budget: "24 KiB", desc: "Read-only previewers, differs & ReadOnly DB queries" },
  { name: "kova_action", budget: "16 KiB", desc: "Safety-gated tasks/fixes (high-risk triggers approval)" },
];

export const McpConnectModal: React.FC = () => {
  const { mcpModalOpen, setMcpModalOpen, mcpTools, modules, daemonStatus, connectionStatus } =
    useKovaStore();
  const [target, setTarget] = useState<string>("claude-code");
  const [config, setConfig] = useState<McpClientConfigResult | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  useEffect(() => {
    if (!mcpModalOpen) return;
    if (isTauriRuntime()) {
      void nativeBridge
        .getMcpClientConfig(target)
        .then(setConfig)
        .catch(() => setConfig(null));
    } else {
      setConfig({
        target,
        mcpBinary: "kova-mcp",
        cliCommand: `kova-mcp --print-config ${target}`,
        configJson: JSON.stringify(
          target === "codex"
            ? { mcp_servers: { kova: { command: "kova-mcp", args: [] } } }
            : {
                mcpServers: {
                  kova:
                    target === "claude-code"
                      ? { type: "stdio", command: "kova-mcp", args: [] }
                      : { command: "kova-mcp", args: [] },
                },
              },
          null,
          2,
        ),
      });
    }
  }, [mcpModalOpen, target]);

  if (!mcpModalOpen) return null;

  const copyText = (key: string, text: string) => {
    void navigator.clipboard?.writeText(text).catch(() => {});
    setCopiedKey(key);
    setTimeout(() => setCopiedKey(null), 1500);
  };

  return (
    <div className="modal-backdrop" onClick={() => setMcpModalOpen(false)}>
      <div className="modal-card" style={{ maxWidth: 680 }} onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="panel-title">
            <Cpu size={15} style={{ color: "var(--accent)" }} />
            <span>Dynamic MCP Server & AI Agent Connect</span>
            <span className={`badge ${connectionStatus === "connected" ? "badge-ok" : "badge-err"}`}>
              kovad {connectionStatus === "connected" ? `PID ${daemonStatus?.pid ?? "?"}` : "offline"}
            </span>
          </div>
          <button
            type="button"
            className="btn btn-ghost btn-icon"
            onClick={() => setMcpModalOpen(false)}
          >
            <X size={15} />
          </button>
        </div>

        <div className="modal-body">
          {/* Client selector */}
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
            <div className="tab-strip">
              {CLIENTS.map((c) => (
                <button
                  key={c.id}
                  type="button"
                  className={`tab-btn${target === c.id ? " active" : ""}`}
                  onClick={() => setTarget(c.id)}
                >
                  {c.label}
                </button>
              ))}
            </div>
            {config && (
              <button
                type="button"
                className="btn btn-xs btn-primary"
                onClick={() => copyText("json", config.configJson)}
              >
                {copiedKey === "json" ? <Check size={12} /> : <Copy size={12} />}
                {copiedKey === "json" ? "Copied JSON" : "Copy Config"}
              </button>
            )}
          </div>

          {config && (
            <>
              <pre
                className="mono"
                style={{
                  margin: 0,
                  padding: 12,
                  borderRadius: 6,
                  background: "var(--bg-inset)",
                  border: "1px solid var(--border-subtle)",
                  fontSize: 12,
                  overflow: "auto",
                }}
              >
                {config.configJson}
              </pre>

              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  padding: "6px 10px",
                  borderRadius: 6,
                  background: "var(--bg-elevated)",
                  fontSize: 12,
                }}
              >
                <span className="mono" style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                  <Terminal size={12} />
                  {config.cliCommand}
                </span>
                <button
                  type="button"
                  className="btn btn-xs"
                  onClick={() => copyText("cli", config.cliCommand)}
                >
                  {copiedKey === "cli" ? <Check size={11} /> : <Copy size={11} />}
                  Copy CLI
                </button>
              </div>
            </>
          )}

          {/* Core + Dynamic Tools */}
          <div>
            <div className="form-label" style={{ marginBottom: 6 }}>
              6 Core System MCP Tools (UTF-8 Budgeted · Zero Plaintext Secrets · No Self-Approve)
            </div>
            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
              {CORE_TOOLS.map((t) => (
                <div
                  key={t.name}
                  style={{
                    padding: "6px 8px",
                    borderRadius: 6,
                    background: "var(--bg-elevated)",
                    border: "1px solid var(--border-subtle)",
                    fontSize: 11.5,
                  }}
                >
                  <div style={{ display: "flex", justifyContent: "space-between", gap: 4 }}>
                    <strong className="mono">{t.name}</strong>
                    <span className="badge">{t.budget}</span>
                  </div>
                  <div style={{ color: "var(--text-muted)", marginTop: 2 }}>{t.desc}</div>
                </div>
              ))}
            </div>
          </div>

          <div>
            <div className="form-label" style={{ marginBottom: 6 }}>
              Dynamically Exposed Module Tools ({mcpTools.length}) · Active Modules (
              {modules.filter((m) => m.enabled).length}/{modules.length})
            </div>
            {mcpTools.length === 0 ? (
              <div style={{ color: "var(--text-muted)", fontSize: 12 }}>
                No dynamic module MCP tools currently registered.
              </div>
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 5, maxHeight: 170, overflow: "auto" }}>
                {mcpTools.map((tool) => (
                  <div
                    key={tool.name}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      padding: "6px 9px",
                      borderRadius: 6,
                      background: "var(--bg-elevated)",
                      border: "1px solid var(--border-subtle)",
                      fontSize: 12,
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                        <strong className="mono">{tool.name}</strong>
                        <span className="badge badge-info">{tool.moduleId}</span>
                        <span className="badge">{tool.risk}</span>
                      </div>
                      <div style={{ color: "var(--text-muted)", fontSize: 11.5 }}>{tool.description}</div>
                    </div>
                    <span className="badge mono" style={{ flexShrink: 0 }}>
                      ≤{Math.round(tool.maxOutputBytes / 1024)} KiB
                    </span>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>

        <div className="modal-footer">
          <button type="button" className="btn btn-primary" onClick={() => setMcpModalOpen(false)}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
};
