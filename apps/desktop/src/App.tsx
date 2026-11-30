import React from "react";
import { X } from "lucide-react";
import { BottomDrawer } from "./components/BottomDrawer";
import { CommandPalette } from "./components/CommandPalette";
import { ConnectionModal } from "./components/ConnectionModal";
import { McpConnectModal } from "./components/McpConnectModal";
import { ModulesSettingsModal } from "./components/ModulesSettingsModal";
import { NavRail } from "./components/NavRail";
import { QuitConfirmModal } from "./components/QuitConfirmModal";
import { TopBar } from "./components/TopBar";
import { TrustedApprovalModal } from "./components/TrustedApprovalModal";
import { RenderIrView } from "./render-ir/RenderIrView";
import { useI18n } from "./i18n";
import { KovaProvider, useKovaStore } from "./state/store";
import { CockpitWorkspace } from "./workspaces/CockpitWorkspace";
import { DatabaseWorkspace } from "./workspaces/DatabaseWorkspace";
import { GitInspectWorkspace } from "./workspaces/GitInspectWorkspace";
import { RuntimeWorkspace } from "./workspaces/RuntimeWorkspace";
import { TerminalWorkspace } from "./workspaces/TerminalWorkspace";

const QuickPreviewOverlay: React.FC = () => {
  const { quickPreview, setQuickPreview } = useKovaStore();
  if (!quickPreview) return null;

  return (
    <div className="modal-backdrop" onClick={() => setQuickPreview(null)}>
      <div
        className="modal-card"
        style={{ maxWidth: 940, maxHeight: "86vh" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <span className="panel-title mono">{quickPreview.title}</span>
          <button
            type="button"
            className="btn btn-ghost btn-icon"
            onClick={() => setQuickPreview(null)}
          >
            <X size={15} />
          </button>
        </div>
        <div className="modal-body" style={{ padding: 12 }}>
          <RenderIrView ir={quickPreview.ir} highlightLine={quickPreview.highlightLine} />
        </div>
      </div>
    </div>
  );
};

const ToastOverlay: React.FC = () => {
  const { toasts, dismissToast } = useKovaStore();
  if (toasts.length === 0) return null;

  return (
    <div className="toast-stack" aria-live="polite">
      {toasts.map((t) => (
        <div key={t.id} className={`toast-item ${t.level}`}>
          <div style={{ minWidth: 0 }}>
            <div style={{ fontWeight: 600 }}>{t.title}</div>
            {t.detail && (
              <div style={{ color: "var(--text-secondary)", fontSize: 11.5, marginTop: 2 }}>
                {t.detail}
              </div>
            )}
          </div>
          <button
            type="button"
            className="btn btn-ghost btn-xs"
            onClick={() => dismissToast(t.id)}
          >
            <X size={12} />
          </button>
        </div>
      ))}
    </div>
  );
};

const ShellFrame: React.FC = () => {
  const { activeTab, connectionStatus, connectionError, reconnectDaemon } = useKovaStore();
  const { t } = useI18n();

  return (
    <div className="app-shell">
      <TopBar />

      {connectionStatus === "disconnected" && connectionError && (
        <div
          className="env-guard-banner prod"
          style={{ padding: "5px 12px" }}
          role="alert"
        >
          <span>
            <strong>{t("app.disconnectedBanner")}</strong> {connectionError}
          </span>
          <button
            type="button"
            className="btn btn-xs btn-primary"
            onClick={() => void reconnectDaemon()}
          >
            {t("app.reconnectDaemon")}
          </button>
        </div>
      )}

      <div className="app-body">
        <NavRail />
        <div className="main-column">
          <main className="workspace-stage">
            {activeTab === "cockpit" && <CockpitWorkspace />}
            {activeTab === "runtime" && <RuntimeWorkspace />}
            {activeTab === "database" && <DatabaseWorkspace />}
            <div
              style={{
                display: activeTab === "terminal" ? "flex" : "none",
                flex: 1,
                minHeight: 0,
              }}
            >
              <TerminalWorkspace />
            </div>
            {activeTab === "git" && <GitInspectWorkspace />}
          </main>
          <BottomDrawer />
        </div>
      </div>

      {/* Global Shell Modals */}
      <CommandPalette />
      <ConnectionModal />
      <McpConnectModal />
      <ModulesSettingsModal />
      <QuickPreviewOverlay />
      <ToastOverlay />

      {/* Top-Level Isolated Trusted Security Overlays (unreachable by modules or sandboxed iframes) */}
      <QuitConfirmModal />
      <TrustedApprovalModal />
    </div>
  );
};

export const App: React.FC = () => (
  <KovaProvider>
    <ShellFrame />
  </KovaProvider>
);
