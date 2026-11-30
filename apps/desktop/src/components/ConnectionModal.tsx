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
import { useI18n } from "../i18n";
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
  const { t, envLabel, envBannerTag } = useI18n();
  const { open, prefill } = connectionModalState;

  const [drivers, setDrivers] = useState<QueryDriverContribution[]>(FALLBACK_DRIVERS);
  const [driver, setDriver] = useState("postgres");
  const [name, setName] = useState("");
  const [envTier, setEnvTier] = useState<EnvTier>("local");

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

  const [useSshTunnel, setUseSshTunnel] = useState(false);
  const [sshHost, setSshHost] = useState("");
  const [sshPort, setSshPort] = useState("22");
  const [sshUser, setSshUser] = useState("");
  const [sshSecretRef, setSshSecretRef] = useState("");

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
      pushToast("ok", t("connModal.toastParsedUri", { driver: parsed.driver.toUpperCase() }));
    } catch (err) {
      pushToast(
        "err",
        t("connModal.toastParseFailed"),
        err instanceof Error ? err.message : String(err),
      );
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
        throw new Error(t("connModal.sqlitePathRequired"));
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
          ? t("connModal.connected", { info: `${latency}${version}`.trim() || "ok" })
          : errText || t("connModal.unreachable"),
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
      pushToast("ok", t("connModal.toastSaved"));
      closeConnectionModal();
    } catch (err) {
      pushToast(
        "err",
        t("connModal.toastSaveFailed"),
        err instanceof Error ? err.message : String(err),
      );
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
            <span>{t("connModal.title")}</span>
            <span className={`badge badge-env-${envTier}`}>{envLabel(envTier)}</span>
          </div>
          <button type="button" className="btn btn-ghost btn-icon" onClick={closeConnectionModal}>
            <X size={15} />
          </button>
        </div>

        {(envTier === "staging" || envTier === "prod") && (
          <div className={`env-guard-banner ${envTier}`}>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
              <Lock size={13} />
              <strong>
                {t("connModal.safetyGatePrefix", { env: envBannerTag(envTier) })}
              </strong>{" "}
              {t("connModal.safetyGateDesc")}
            </span>
          </div>
        )}

        <div className="modal-body">
          <div className="form-field">
            <label className="form-label" style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
              <Link2 size={12} />
              {t("connModal.quickUriLabel")}
            </label>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                type="text"
                className="input mono"
                placeholder={t("connModal.quickUriPlaceholder")}
                value={uriInput}
                onChange={(e) => setUriInput(e.target.value)}
              />
              <button
                type="button"
                className="btn"
                disabled={parsingUri || !uriInput.trim()}
                onClick={() => void handleParseUri()}
              >
                {parsingUri ? t("connModal.parsingUri") : t("connModal.parseUri")}
              </button>
            </div>
            {uriWarnings.length > 0 && (
              <div style={{ fontSize: 11.5, color: "var(--warn)" }}>{uriWarnings.join(" ")}</div>
            )}
          </div>

          <div className="form-grid">
            <div className="form-field">
              <label className="form-label">{t("connModal.engineDriver")}</label>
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
              <label className="form-label">{t("connModal.envTier")}</label>
              <select
                className="select"
                value={envTier}
                onChange={(e) => setEnvTier(e.target.value as EnvTier)}
              >
                <option value="local">{t("env.localOption")}</option>
                <option value="dev">{t("env.devOption")}</option>
                <option value="staging">{t("env.stagingOption")}</option>
                <option value="prod">{t("env.prodOption")}</option>
              </select>
            </div>

            <div className="form-field full">
              <label className="form-label">{t("connModal.connectionName")}</label>
              <input
                type="text"
                className="input"
                placeholder={t("connModal.connectionNamePlaceholder", { driver, env: envTier })}
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </div>

            {driver === "sqlite" ? (
              <>
                <div className="form-field full">
                  <label className="form-label">{t("connModal.sqlitePath")}</label>
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      type="text"
                      className="input mono"
                      placeholder={t("connModal.sqlitePathPlaceholder")}
                      value={sqlitePath}
                      onChange={(e) => setSqlitePath(e.target.value)}
                    />
                    <button
                      type="button"
                      className="btn"
                      onClick={() =>
                        void nativeBridge
                          .pickFile(t("connModal.pickSqliteTitle"), [
                            { name: "SQLite", extensions: ["sqlite", "sqlite3", "db"] },
                          ])
                          .then((p) => p && setSqlitePath(p))
                      }
                    >
                      <FolderOpen size={13} />
                      {t("common.browse")}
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
                  {t("connModal.sqliteReadOnly")}
                </label>
              </>
            ) : (
              <>
                <div className="form-field">
                  <label className="form-label">{t("connModal.host")}</label>
                  <input
                    type="text"
                    className="input mono"
                    value={host}
                    onChange={(e) => setHost(e.target.value)}
                  />
                </div>
                <div className="form-field">
                  <label className="form-label">{t("connModal.port")}</label>
                  <input
                    type="number"
                    className="input mono"
                    value={port}
                    onChange={(e) => setPort(e.target.value)}
                  />
                </div>
                <div className="form-field">
                  <label className="form-label">{t("connModal.username")}</label>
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
                    {t("connModal.password")}
                  </label>
                  <input
                    type="password"
                    className="input mono"
                    placeholder={t("connModal.passwordPlaceholder")}
                    value={password}
                    onChange={(e) => setPassword(e.target.value)}
                  />
                </div>

                {driver === "redis" ? (
                  <>
                    <div className="form-field">
                      <label className="form-label">{t("connModal.redisDbIndex")}</label>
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
                      <label className="form-label">{t("connModal.redisKeySep")}</label>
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
                    <label className="form-label">{t("connModal.defaultDb")}</label>
                    <input
                      type="text"
                      className="input mono"
                      value={database}
                      onChange={(e) => setDatabase(e.target.value)}
                    />
                  </div>
                )}

                <div className="form-field">
                  <label className="form-label">{t("connModal.tlsMode")}</label>
                  <select className="select" value={tlsMode} onChange={(e) => setTlsMode(e.target.value)}>
                    <option value="disable">{t("connModal.tlsDisable")}</option>
                    {driver !== "redis" && <option value="prefer">{t("connModal.tlsPrefer")}</option>}
                    <option value="require">{t("connModal.tlsRequire")}</option>
                  </select>
                </div>

                <div className="form-field full">
                  <label className="form-label">{t("connModal.vaultKeyOverride")}</label>
                  <input
                    type="text"
                    className="input mono"
                    placeholder={t("connModal.vaultKeyPlaceholder")}
                    value={secretKeyName}
                    onChange={(e) => setSecretKeyName(e.target.value)}
                  />
                </div>

                <div className="form-field full">
                  <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}>
                    <input
                      type="checkbox"
                      checked={useSshTunnel}
                      onChange={(e) => setUseSshTunnel(e.target.checked)}
                    />
                    {t("connModal.useSshTunnel")}
                  </label>
                </div>

                {useSshTunnel && (
                  <>
                    <div className="form-field">
                      <label className="form-label">{t("connModal.sshHost")}</label>
                      <input
                        type="text"
                        className="input mono"
                        placeholder="bastion.example.com"
                        value={sshHost}
                        onChange={(e) => setSshHost(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("connModal.sshPort")}</label>
                      <input
                        type="number"
                        className="input mono"
                        value={sshPort}
                        onChange={(e) => setSshPort(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("connModal.sshUser")}</label>
                      <input
                        type="text"
                        className="input mono"
                        value={sshUser}
                        onChange={(e) => setSshUser(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("connModal.sshVaultKey")}</label>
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
                  {t("connModal.prodPolicyTitle")}
                </div>
                <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}>
                  <input
                    type="checkbox"
                    checked={mcpAuthorizedProdRead}
                    onChange={(e) => setMcpAuthorizedProdRead(e.target.checked)}
                  />
                  {t("connModal.prodMcpRead")}
                </label>
                <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}>
                  <input
                    type="checkbox"
                    checked={allowProdDestructive}
                    onChange={(e) => setAllowProdDestructive(e.target.checked)}
                  />
                  {t("connModal.prodAllowDestructive")}
                </label>
              </div>
            )}
          </div>

          <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
            {t("connModal.driverCapabilities")}{" "}
            {activeDriverMeta.supportsTransactions ? t("connModal.capExplicitTx") : ""}
            {activeDriverMeta.supportsExplain ? t("connModal.capExplain") : ""}
            {t("connModal.capVaultAudit")}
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
            {t("common.cancel")}
          </button>
          <button
            type="button"
            className="btn"
            disabled={testing || saving}
            onClick={() => void handleTest()}
          >
            <PlugZap size={13} />
            {testing ? t("connModal.testing") : t("connModal.testConnection")}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={saving || testing}
            onClick={() => void handleSave()}
          >
            {saving ? t("connModal.saving") : t("connModal.saveConnection")}
          </button>
        </div>
      </div>
    </div>
  );
};
