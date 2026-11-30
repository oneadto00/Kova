import React, { useEffect, useMemo, useState } from "react";
import {
  CheckCircle2,
  Database,
  FolderOpen,
  KeyRound,
  Link2,
  Lock,
  PlugZap,
  ShieldAlert,
  X,
} from "lucide-react";
import { kovaApi, nativeBridge } from "../api/daemon";
import { useKovaStore } from "../state/store";
import type {
  EnvTier,
  JsonValue,
  ParsedConnectionUri,
  QueryDriverContribution,
} from "../types/protocol";

const FALLBACK_DRIVERS: QueryDriverContribution[] = [
  {
    driverId: "postgres",
    displayName: "PostgreSQL",
    supportsTransactions: true,
    supportsExplain: true,
    authSchema: { properties: { host: { default: "127.0.0.1" }, port: { default: 5432 } } },
  },
  {
    driverId: "mysql",
    displayName: "MySQL / MariaDB",
    supportsTransactions: true,
    supportsExplain: true,
    authSchema: { properties: { host: { default: "127.0.0.1" }, port: { default: 3306 } } },
  },
  {
    driverId: "sqlite",
    displayName: "SQLite",
    supportsTransactions: true,
    supportsExplain: true,
    authSchema: { properties: { path: { title: "Database File Path" } } },
  },
  {
    driverId: "redis",
    displayName: "Redis",
    supportsTransactions: false,
    supportsExplain: true,
    authSchema: { properties: { host: { default: "127.0.0.1" }, port: { default: 6379 } } },
  },
];

function defaultPortFor(driver: string): number {
  switch (driver) {
    case "postgres":
      return 5432;
    case "mysql":
      return 3306;
    case "redis":
      return 6379;
    default:
      return 0;
  }
}

export const ConnectionModal: React.FC = () => {
  const { connectionModalState, closeConnectionModal, syncSnapshot, pushToast } = useKovaStore();
  const { open, prefill } = connectionModalState;

  const [drivers, setDrivers] = useState<QueryDriverContribution[]>(FALLBACK_DRIVERS);
  const [driver, setDriver] = useState("postgres");
  const [name, setName] = useState("");
  const [envTier, setEnvTier] = useState<EnvTier>("local");

  // Connection fields
  const [uriInput, setUriInput] = useState("");
  const [uriWarnings, setUriWarnings] = useState<string[]>([]);
  const [host, setHost] = useState("127.0.0.1");
  const [port, setPort] = useState("5432");
  const [username, setUsername] = useState("postgres");
  const [password, setPassword] = useState("");
  const [secretKeyName, setSecretKeyName] = useState("");
  const [database, setDatabase] = useState("postgres");
  const [sqlitePath, setSqlitePath] = useState("");
  const [sqliteReadOnly, setSqliteReadOnly] = useState(false);
  const [redisDbIndex, setRedisDbIndex] = useState("0");
  const [redisKeySep, setRedisKeySep] = useState(":");
  const [tlsMode, setTlsMode] = useState("prefer");

  // Optional SSH bastion tunnel
  const [useSshTunnel, setUseSshTunnel] = useState(false);
  const [sshHost, setSshHost] = useState("");
  const [sshPort, setSshPort] = useState("22");
  const [sshUser, setSshUser] = useState("");
  const [sshSecretRef, setSshSecretRef] = useState("");

  // Prod governance options
  const [mcpAuthorizedProdRead, setMcpAuthorizedProdRead] = useState(false);
  const [allowProdDestructive, setAllowProdDestructive] = useState(false);

  const [parsingUri, setParsingUri] = useState(false);
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<{
    healthy: boolean;
    message: string;
    connectionId?: string;
  } | null>(null);

  // Dynamically load driver authSchemas from `kova-db` module manifest
  useEffect(() => {
    if (!open) return;
    void kovaApi
      .moduleInspect("kova-db")
      .then((info) => {
        if (info.manifest.contributions.queryDrivers.length > 0) {
          setDrivers(info.manifest.contributions.queryDrivers);
        }
      })
      .catch(() => {
        setDrivers(FALLBACK_DRIVERS);
      });
  }, [open]);

  // Apply prefill candidate or reset clean defaults on open
  useEffect(() => {
    if (!open) return;
    setTestResult(null);
    setUriInput("");
    setUriWarnings([]);
    setPassword("");
    setUseSshTunnel(false);
    setSshHost("");
    setSshPort("22");
    setSshUser("");
    setSshSecretRef("");
    setMcpAuthorizedProdRead(false);
    setAllowProdDestructive(false);

    if (prefill) {
      const drv = prefill.driver || "postgres";
      setDriver(drv);
      setName(prefill.name || `${drv}-local`);
      setEnvTier(prefill.envTier ?? "local");
      const cfg = prefill.config || {};
      setHost(String(cfg.host ?? "127.0.0.1"));
      setPort(String(cfg.port ?? defaultPortFor(drv)));
      setUsername(String(cfg.username ?? (drv === "mysql" ? "root" : drv === "postgres" ? "postgres" : "")));
      setDatabase(String(cfg.database ?? (drv === "postgres" ? "postgres" : "")));
      setSqlitePath(String(cfg.path ?? ""));
      setSqliteReadOnly(Boolean(cfg.readOnly));
      setRedisDbIndex(String(cfg.dbIndex ?? 0));
      setRedisKeySep(String(cfg.keySeparator ?? ":"));
      setTlsMode(String(cfg.tlsMode ?? (drv === "redis" ? "disable" : "prefer")));
      setSecretKeyName(`db_${drv}_${(prefill.name || "conn").replace(/[^a-zA-Z0-9_]/g, "_")}_pwd`);
    } else {
      setDriver("postgres");
      setName("");
      setEnvTier("local");
      setHost("127.0.0.1");
      setPort("5432");
      setUsername("postgres");
      setDatabase("postgres");
      setSqlitePath("");
      setSqliteReadOnly(false);
      setRedisDbIndex("0");
      setRedisKeySep(":");
      setTlsMode("prefer");
      setSecretKeyName("");
    }
  }, [open, prefill]);

  const activeDriverMeta = useMemo(
    () => drivers.find((d) => d.driverId === driver) ?? FALLBACK_DRIVERS[0],
    [drivers, driver],
  );

  if (!open) return null;

  const handleDriverSelect = (nextDriver: string) => {
    setDriver(nextDriver);
    setTestResult(null);
    if (nextDriver === "postgres") {
      setPort("5432");
      setUsername("postgres");
      setDatabase("postgres");
      setTlsMode("prefer");
    } else if (nextDriver === "mysql") {
      setPort("3306");
      setUsername("root");
      setDatabase("");
      setTlsMode("prefer");
    } else if (nextDriver === "redis") {
      setPort("6379");
      setUsername("");
      setRedisDbIndex("0");
      setTlsMode("disable");
    }
  };

  const handleParseUri = async () => {
    const trimmed = uriInput.trim();
    if (!trimmed) return;
    setParsingUri(true);
    setUriWarnings([]);
    try {
      const parsed = await kovaApi.moduleRunTask<ParsedConnectionUri>({
        moduleId: "kova-db",
        taskId: "parse_uri",
        input: { uri: trimmed },
      });
      setDriver(parsed.driver);
      const cfg = parsed.config || {};
      if (parsed.driver === "sqlite") {
        setSqlitePath(String(cfg.path ?? ":memory:"));
      } else {
        if (cfg.host) setHost(String(cfg.host));
        if (cfg.port) setPort(String(cfg.port));
        if (cfg.username) setUsername(String(cfg.username));
        if (cfg.database) setDatabase(String(cfg.database));
        if (cfg.dbIndex !== undefined) setRedisDbIndex(String(cfg.dbIndex));
        if (cfg.keySeparator) setRedisKeySep(String(cfg.keySeparator));
        if (cfg.tlsMode) setTlsMode(String(cfg.tlsMode));
      }
      if (parsed.suggestedSecretKey) {
        setSecretKeyName(parsed.suggestedSecretKey);
      }
      // Extract password locally into password input field only if present so user can store it directly in Vault
      try {
        const u = new URL(trimmed);
        if (u.password) setPassword(decodeURIComponent(u.password));
      } catch {
        // ignore sqlite or custom scheme URL errors
      }
      if (!name) {
        setName(
          parsed.driver === "sqlite"
            ? `sqlite-${String(cfg.path ?? "db").split(/[\\/]/).pop() || "local"}`
            : `${parsed.driver}-${String(cfg.host ?? "local")}`,
        );
      }
      setUriWarnings(parsed.warnings ?? []);
      pushToast("ok", `Parsed ${parsed.driver.toUpperCase()} connection URI`);
    } catch (err) {
      pushToast("err", "URI parse failed", err instanceof Error ? err.message : String(err));
    } finally {
      setParsingUri(false);
    }
  };

  const persistConnection = async (): Promise<string> => {
    const displayName =
      name.trim() ||
      (driver === "sqlite"
        ? sqlitePath.split(/[\\/]/).pop() || "sqlite-local"
        : `${driver}@${host}:${port}`);

    const secretRefs: string[] = [];
    const config: Record<string, JsonValue> = {};

    if (driver === "sqlite") {
      if (!sqlitePath.trim()) {
        throw new Error("SQLite database path (or :memory:) is required.");
      }
      config.path = sqlitePath.trim();
      config.readOnly = sqliteReadOnly;
    } else {
      config.host = host.trim() || "127.0.0.1";
      config.port = Number(port) || defaultPortFor(driver);
      if (username.trim()) config.username = username.trim();
      if (driver === "redis") {
        config.dbIndex = Number(redisDbIndex) || 0;
        config.keySeparator = redisKeySep || ":";
      } else if (database.trim()) {
        config.database = database.trim();
      }
      config.tlsMode = tlsMode;

      if (password.length > 0) {
        const vaultKey =
          secretKeyName.trim() ||
          `db_${driver}_${displayName.toLowerCase().replace(/[^a-z0-9_]+/g, "_")}_password`;
        await kovaApi.secretSet(vaultKey, password);
        config.password = `\${secret:${vaultKey}}`;
        secretRefs.push(vaultKey);
      } else if (secretKeyName.trim()) {
        config.password = `\${secret:${secretKeyName.trim()}}`;
        secretRefs.push(secretKeyName.trim());
      }

      if (useSshTunnel && sshHost.trim() && sshUser.trim()) {
        const tunnel: Record<string, JsonValue> = {
          host: sshHost.trim(),
          port: Number(sshPort) || 22,
          user: sshUser.trim(),
        };
        if (sshSecretRef.trim()) {
          const refKey = sshSecretRef.trim().replace(/^\$\{secret:|\}$/g, "");
          tunnel.authSecretRef = `\${secret:${refKey}}`;
          secretRefs.push(refKey);
        }
        config.sshTunnel = tunnel;
      }
    }

    const created = await kovaApi.connectionAdd({
      id: testResult?.connectionId,
      name: displayName,
      driver,
      envTier,
      config,
      secretRefs,
      discoveredFrom: prefill?.discoveredFrom ?? prefill?.source,
      allowProdDestructive: envTier === "prod" ? allowProdDestructive : false,
      mcpAuthorizedProdRead: envTier === "prod" ? mcpAuthorizedProdRead : false,
    });
    return created.id;
  };

  const handleTest = async () => {
    setTesting(true);
    setTestResult(null);
    try {
      const connId = await persistConnection();
      const res = await kovaApi.connectionTest(connId);
      const latency = res.details.latencyMs ? `${res.details.latencyMs} ms` : "";
      const version = res.details.serverVersion ? ` · ${res.details.serverVersion}` : "";
      const errText = res.details.error ? String(res.details.error) : "";
      setTestResult({
        healthy: res.healthy,
        connectionId: connId,
        message: res.healthy
          ? `Connected (${latency}${version})`
          : errText || "Connection unreachable",
      });
      await syncSnapshot();
    } catch (err) {
      setTestResult({
        healthy: false,
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setTesting(false);
    }
  };

  const handleSave = async () => {
    setSaving(true);
    try {
      await persistConnection();
      await syncSnapshot();
      pushToast("ok", "Connection saved securely (credentials in Vault)");
      closeConnectionModal();
    } catch (err) {
      pushToast("err", "Failed saving connection", err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={closeConnectionModal}>
      <div className="modal-card" style={{ maxWidth: 660 }} onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="panel-title">
            <Database size={15} style={{ color: "var(--accent)" }} />
            <span>New Database Connection</span>
            <span className={`badge badge-env-${envTier}`}>{envTier.toUpperCase()}</span>
          </div>
          <button type="button" className="btn btn-ghost btn-icon" onClick={closeConnectionModal}>
            <X size={15} />
          </button>
        </div>

        {(envTier === "staging" || envTier === "prod") && (
          <div className={`env-guard-banner ${envTier}`}>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
              <Lock size={13} />
              <strong>{envTier.toUpperCase()} Safety Gate:</strong> Sessions default to strict
              Read-Only mode. Mutations require explicit time-limited unlock & trusted approval.
            </span>
          </div>
        )}

        <div className="modal-body">
          {/* Quick URI Paste */}
          <div className="form-field">
            <label className="form-label" style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
              <Link2 size={12} />
              Quick Paste Connection URI (optional)
            </label>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                type="text"
                className="input mono"
                placeholder="postgres://user:pass@127.0.0.1:5432/mydb or mysql://… or redis://… or sqlite:///path"
                value={uriInput}
                onChange={(e) => setUriInput(e.target.value)}
              />
              <button
                type="button"
                className="btn"
                disabled={parsingUri || !uriInput.trim()}
                onClick={() => void handleParseUri()}
              >
                {parsingUri ? "Parsing…" : "Parse URI"}
              </button>
            </div>
            {uriWarnings.length > 0 && (
              <div style={{ fontSize: 11.5, color: "var(--warn)" }}>{uriWarnings.join(" ")}</div>
            )}
          </div>

          {/* Driver & Environment */}
          <div className="form-grid">
            <div className="form-field">
              <label className="form-label">Engine Driver</label>
              <select
                className="select"
                value={driver}
                onChange={(e) => handleDriverSelect(e.target.value)}
              >
                {drivers.map((d) => (
                  <option key={d.driverId} value={d.driverId}>
                    {d.displayName} ({d.driverId})
                  </option>
                ))}
              </select>
            </div>

            <div className="form-field">
              <label className="form-label">Environment Tier (Safety Gate)</label>
              <select
                className="select"
                value={envTier}
                onChange={(e) => setEnvTier(e.target.value as EnvTier)}
              >
                <option value="local">Local (Dev workstation)</option>
                <option value="dev">Dev (Shared dev instance)</option>
                <option value="staging">Staging (Default Read-Only Lock)</option>
                <option value="prod">Prod (Strict Read-Only Lock + Strong Confirm)</option>
              </select>
            </div>

            <div className="form-field full">
              <label className="form-label">Connection Name</label>
              <input
                type="text"
                className="input"
                placeholder={`e.g. billing-${driver}-${envTier}`}
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </div>

            {driver === "sqlite" ? (
              <>
                <div className="form-field full">
                  <label className="form-label">SQLite File Path (or :memory:)</label>
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      type="text"
                      className="input mono"
                      placeholder="/path/to/app.sqlite or :memory:"
                      value={sqlitePath}
                      onChange={(e) => setSqlitePath(e.target.value)}
                    />
                    <button
                      type="button"
                      className="btn"
                      onClick={() =>
                        void nativeBridge
                          .pickFile("Select SQLite Database", [
                            { name: "SQLite", extensions: ["sqlite", "sqlite3", "db"] },
                          ])
                          .then((p) => p && setSqlitePath(p))
                      }
                    >
                      <FolderOpen size={13} />
                      Browse
                    </button>
                  </div>
                </div>
                <label
                  style={{
                    gridColumn: "1 / -1",
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    fontSize: 12,
                  }}
                >
                  <input
                    type="checkbox"
                    checked={sqliteReadOnly}
                    onChange={(e) => setSqliteReadOnly(e.target.checked)}
                  />
                  Open SQLite database in read-only mode
                </label>
              </>
            ) : (
              <>
                <div className="form-field">
                  <label className="form-label">Host</label>
                  <input
                    type="text"
                    className="input mono"
                    value={host}
                    onChange={(e) => setHost(e.target.value)}
                  />
                </div>
                <div className="form-field">
                  <label className="form-label">Port</label>
                  <input
                    type="number"
                    className="input mono"
                    value={port}
                    onChange={(e) => setPort(e.target.value)}
                  />
                </div>
                <div className="form-field">
                  <label className="form-label">Username</label>
                  <input
                    type="text"
                    className="input mono"
                    value={username}
                    onChange={(e) => setUsername(e.target.value)}
                  />
                </div>
                <div className="form-field">
                  <label className="form-label" style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                    <KeyRound size={11} />
                    Password (Stored in Kernel Vault)
                  </label>
                  <input
                    type="password"
                    className="input mono"
                    placeholder="Stored encrypted; never saved plaintext"
                    value={password}
                    onChange={(e) => setPassword(e.target.value)}
                  />
                </div>

                {driver === "redis" ? (
                  <>
                    <div className="form-field">
                      <label className="form-label">Redis DB Index (0–15)</label>
                      <input
                        type="number"
                        min={0}
                        max={15}
                        className="input mono"
                        value={redisDbIndex}
                        onChange={(e) => setRedisDbIndex(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">Key Prefix Separator</label>
                      <input
                        type="text"
                        className="input mono"
                        value={redisKeySep}
                        onChange={(e) => setRedisKeySep(e.target.value)}
                      />
                    </div>
                  </>
                ) : (
                  <div className="form-field">
                    <label className="form-label">Default Database</label>
                    <input
                      type="text"
                      className="input mono"
                      value={database}
                      onChange={(e) => setDatabase(e.target.value)}
                    />
                  </div>
                )}

                <div className="form-field">
                  <label className="form-label">TLS Mode</label>
                  <select className="select" value={tlsMode} onChange={(e) => setTlsMode(e.target.value)}>
                    <option value="disable">disable</option>
                    {driver !== "redis" && <option value="prefer">prefer</option>}
                    <option value="require">require</option>
                  </select>
                </div>

                <div className="form-field full">
                  <label className="form-label">Vault Secret Key Name (optional override)</label>
                  <input
                    type="text"
                    className="input mono"
                    placeholder="auto-generated if blank (e.g. db_postgres_prod_password)"
                    value={secretKeyName}
                    onChange={(e) => setSecretKeyName(e.target.value)}
                  />
                </div>

                {/* Optional SSH Tunnel */}
                <div className="form-field full">
                  <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}>
                    <input
                      type="checkbox"
                      checked={useSshTunnel}
                      onChange={(e) => setUseSshTunnel(e.target.checked)}
                    />
                    Connect via SSH Bastion Tunnel
                  </label>
                </div>

                {useSshTunnel && (
                  <>
                    <div className="form-field">
                      <label className="form-label">SSH Bastion Host</label>
                      <input
                        type="text"
                        className="input mono"
                        placeholder="bastion.example.com"
                        value={sshHost}
                        onChange={(e) => setSshHost(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">SSH Port</label>
                      <input
                        type="number"
                        className="input mono"
                        value={sshPort}
                        onChange={(e) => setSshPort(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">SSH User</label>
                      <input
                        type="text"
                        className="input mono"
                        value={sshUser}
                        onChange={(e) => setSshUser(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">SSH Auth Vault Key</label>
                      <input
                        type="text"
                        className="input mono"
                        placeholder="ssh_bastion_passphrase"
                        value={sshSecretRef}
                        onChange={(e) => setSshSecretRef(e.target.value)}
                      />
                    </div>
                  </>
                )}
              </>
            )}

            {envTier === "prod" && (
              <div
                className="form-field full"
                style={{
                  padding: 10,
                  borderRadius: 6,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--env-prod-border)",
                  gap: 6,
                }}
              >
                <div style={{ fontSize: 11.5, fontWeight: 600, color: "var(--err)" }}>
                  Production Connection Policy
                </div>
                <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}>
                  <input
                    type="checkbox"
                    checked={mcpAuthorizedProdRead}
                    onChange={(e) => setMcpAuthorizedProdRead(e.target.checked)}
                  />
                  Authorize external MCP AI Agents for Read-Only Schema/EXPLAIN inspection
                </label>
                <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}>
                  <input
                    type="checkbox"
                    checked={allowProdDestructive}
                    onChange={(e) => setAllowProdDestructive(e.target.checked)}
                  />
                  Permit Destructive SQL on Prod (still requires explicit unlock + strong confirm)
                </label>
              </div>
            )}
          </div>

          <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
            Driver capabilities: {activeDriverMeta.supportsTransactions ? "Explicit TX · " : ""}
            {activeDriverMeta.supportsExplain ? "EXPLAIN Plan · " : ""}
            Vault Zeroize Injection · Audited Execution
          </div>

          {testResult && (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                padding: "8px 10px",
                borderRadius: 6,
                background: testResult.healthy ? "var(--ok-soft)" : "var(--err-soft)",
                border: `1px solid ${testResult.healthy ? "var(--ok-border)" : "var(--err-border)"}`,
                color: testResult.healthy ? "var(--ok)" : "var(--err)",
                fontSize: 12,
              }}
            >
              {testResult.healthy ? <CheckCircle2 size={14} /> : <ShieldAlert size={14} />}
              <span>{testResult.message}</span>
            </div>
          )}
        </div>

        <div className="modal-footer">
          <button type="button" className="btn" onClick={closeConnectionModal}>
            Cancel
          </button>
          <button
            type="button"
            className="btn"
            disabled={testing || saving}
            onClick={() => void handleTest()}
          >
            <PlugZap size={13} />
            {testing ? "Testing…" : "Test Connection"}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={saving || testing}
            onClick={() => void handleSave()}
          >
            {saving ? "Saving…" : "Save Connection"}
          </button>
        </div>
      </div>
    </div>
  );
};
