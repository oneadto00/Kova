import React, { useEffect, useState } from "react";
import { Blocks, KeyRound, Plus, SlidersHorizontal, Trash2, X } from "lucide-react";
import { kovaApi } from "../api/daemon";
import { useKovaStore } from "../state/store";

export const ModulesSettingsModal: React.FC = () => {
  const {
    modulesModalOpen,
    setModulesModalOpen,
    modules,
    syncSnapshot,
    pushToast,
    preferredIde,
    setPreferredIde,
    terminalFont,
    setTerminalFont,
    theme,
    toggleTheme,
    daemonStatus,
  } = useKovaStore();

  const [tab, setTab] = useState<"modules" | "vault" | "prefs">("modules");
  const [secretKeys, setSecretKeys] = useState<string[]>([]);
  const [newKey, setNewKey] = useState("");
  const [newVal, setNewVal] = useState("");
  const [busyId, setBusyId] = useState<string | null>(null);

  useEffect(() => {
    if (!modulesModalOpen || tab !== "vault") return;
    void kovaApi
      .secretList()
      .then((res) => setSecretKeys(res.keys))
      .catch(() => {});
  }, [modulesModalOpen, tab]);

  if (!modulesModalOpen) return null;

  const toggleModule = async (id: string, currentlyEnabled: boolean) => {
    setBusyId(id);
    try {
      if (currentlyEnabled) {
        await kovaApi.moduleDisable(id);
      } else {
        await kovaApi.moduleEnable(id);
      }
      await syncSnapshot();
      pushToast("ok", `${currentlyEnabled ? "Disabled" : "Enabled"} module ${id}`);
    } catch (err) {
      pushToast("err", `Failed toggling ${id}`, err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleAddSecret = async () => {
    if (!newKey.trim() || !newVal) return;
    try {
      await kovaApi.secretSet(newKey.trim(), newVal);
      setNewKey("");
      setNewVal("");
      const res = await kovaApi.secretList();
      setSecretKeys(res.keys);
      pushToast("ok", "Secret stored in Kernel Vault");
    } catch (err) {
      pushToast("err", "Secret store failed", err instanceof Error ? err.message : String(err));
    }
  };

  const handleDeleteSecret = async (key: string) => {
    try {
      await kovaApi.secretDelete(key);
      setSecretKeys((prev) => prev.filter((k) => k !== key));
      pushToast("warn", `Deleted Vault secret ${key}`);
    } catch (err) {
      pushToast("err", "Delete failed", err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div className="modal-backdrop" onClick={() => setModulesModalOpen(false)}>
      <div className="modal-card" style={{ maxWidth: 680 }} onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="tab-strip">
            <button
              type="button"
              className={`tab-btn${tab === "modules" ? " active" : ""}`}
              onClick={() => setTab("modules")}
            >
              <Blocks size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
              Modules ({modules.length})
            </button>
            <button
              type="button"
              className={`tab-btn${tab === "vault" ? " active" : ""}`}
              onClick={() => setTab("vault")}
            >
              <KeyRound size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
              Secret Vault
            </button>
            <button
              type="button"
              className={`tab-btn${tab === "prefs" ? " active" : ""}`}
              onClick={() => setTab("prefs")}
            >
              <SlidersHorizontal size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
              Preferences
            </button>
          </div>
          <button
            type="button"
            className="btn btn-ghost btn-icon"
            onClick={() => setModulesModalOpen(false)}
          >
            <X size={15} />
          </button>
        </div>

        <div className="modal-body">
          {tab === "modules" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {modules.length === 0 ? (
                <div className="empty-state">No modules discovered by kovad.</div>
              ) : (
                modules.map((m) => (
                  <div
                    key={m.manifest.id}
                    style={{
                      padding: 10,
                      borderRadius: 7,
                      background: "var(--bg-elevated)",
                      border: "1px solid var(--border-subtle)",
                      display: "flex",
                      flexDirection: "column",
                      gap: 6,
                    }}
                  >
                    <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                        <strong className="mono">{m.manifest.id}</strong>
                        <span className="badge">v{m.manifest.version}</span>
                        <span className="badge badge-info">{m.manifest.runtime}</span>
                        {m.runningSidecar && <span className="badge badge-ok">Sidecar Live</span>}
                      </div>
                      <button
                        type="button"
                        className={`btn btn-xs ${m.enabled ? "" : "btn-primary"}`}
                        disabled={busyId === m.manifest.id}
                        onClick={() => void toggleModule(m.manifest.id, m.enabled)}
                      >
                        {m.enabled ? "Disable" : "Enable"}
                      </button>
                    </div>
                    <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                      {m.manifest.description}
                    </div>
                    <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                      {m.manifest.capabilities.map((cap) => (
                        <span key={cap} className="badge mono" style={{ fontSize: 10.5 }}>
                          {cap}
                        </span>
                      ))}
                    </div>
                  </div>
                ))
              )}
            </div>
          )}

          {tab === "vault" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                Backend: <strong className="mono">{daemonStatus?.vaultBackend ?? "OS Keychain / Vault"}</strong>.
                Only key names are ever displayed; values are injected in memory via{" "}
                <code className="mono">zeroize</code> and redacted in logs/audit/MCP.
              </div>

              <div style={{ display: "flex", gap: 6 }}>
                <input
                  type="text"
                  className="input mono"
                  placeholder="Secret key (e.g. db_prod_password)"
                  value={newKey}
                  onChange={(e) => setNewKey(e.target.value)}
                />
                <input
                  type="password"
                  className="input mono"
                  placeholder="Secret value"
                  value={newVal}
                  onChange={(e) => setNewVal(e.target.value)}
                />
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={!newKey.trim() || !newVal}
                  onClick={() => void handleAddSecret()}
                >
                  <Plus size={13} />
                  Store
                </button>
              </div>

              {secretKeys.length === 0 ? (
                <div className="empty-state" style={{ padding: 18 }}>
                  No secrets stored in Vault yet.
                </div>
              ) : (
                <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
                  {secretKeys.map((k) => (
                    <div
                      key={k}
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        padding: "6px 10px",
                        borderRadius: 6,
                        background: "var(--bg-elevated)",
                        border: "1px solid var(--border-subtle)",
                      }}
                    >
                      <span className="mono">
                        ${"{secret:"}
                        {k}
                        {"}"}
                      </span>
                      <button
                        type="button"
                        className="btn btn-xs btn-danger"
                        onClick={() => void handleDeleteSecret(k)}
                      >
                        <Trash2 size={11} />
                        Delete
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}

          {tab === "prefs" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div className="form-field">
                <label className="form-label">Preferred External IDE Executable (for R3 / CodeText Jump)</label>
                <input
                  type="text"
                  className="input mono"
                  placeholder="Leave blank to use $KOVA_IDE / $VISUAL / OS default (e.g. code, cursor, zed, rustrover)"
                  value={preferredIde}
                  onChange={(e) => setPreferredIde(e.target.value)}
                />
              </div>

              <div className="form-field">
                <label className="form-label">
                  Preferred Terminal Font Family (OMZ / Powerlevel10k Nerd Font)
                </label>
                <input
                  type="text"
                  className="input mono"
                  placeholder="Default stack: MesloLGS NF → JetBrainsMono Nerd Font → FiraCode Nerd Font → Bundled SymbolsNerdFontMono"
                  value={terminalFont}
                  onChange={(e) => setTerminalFont(e.target.value)}
                />
                <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                  Bundled open-source <code className="mono">SymbolsNerdFontMono</code> is always
                  appended as glyph fallback so p10k icons never render tofu boxes.
                </span>
              </div>

              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                <span className="form-label">Appearance Theme</span>
                <button type="button" className="btn btn-xs" onClick={toggleTheme}>
                  Current: {theme === "dark" ? "Dark" : "Light"} (Toggle)
                </button>
              </div>
            </div>
          )}
        </div>

        <div className="modal-footer">
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setModulesModalOpen(false)}
          >
            Close
          </button>
        </div>
      </div>
    </div>
  );
};
