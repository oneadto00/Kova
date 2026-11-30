import React, { useMemo, useState } from "react";
import { AlertTriangle, RefreshCw, ShieldAlert, ShieldCheck } from "lucide-react";
import { useI18n } from "../i18n";

export interface SafeHtmlViewProps {
  title?: string;
  previewUrl: string;
  mime: string;
  sandboxFlags: string[];
}

const ALLOWED_INTERACTIVE_FLAGS = new Set(["allow-scripts", "allow-forms"]);

/**
 * Strictly validates that a preview URL originates from the local `kovad` read-only HTTP bridge
 * (`http://127.0.0.1:<port>/(artifacts|workspace|preview)/...` with session token).
 * Rejects external origins, `javascript:`, `data:`, `file:`, and `tauri:` schemes.
 */
export function isAllowedKovaPreviewUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== "http:") return false;
    if (parsed.hostname !== "127.0.0.1") return false;
    const port = Number(parsed.port);
    if (!Number.isInteger(port) || port < 1 || port > 65535) return false;
    const validPath =
      parsed.pathname.startsWith("/artifacts/") ||
      parsed.pathname.startsWith("/workspace/") ||
      parsed.pathname.startsWith("/preview/");
    if (!validPath) return false;
    const hasQueryToken = Boolean(parsed.searchParams.get("token"));
    const hasPathToken = /^\/preview\/[a-fA-F0-9]{16,}\//.test(parsed.pathname);
    return hasQueryToken || hasPathToken;
  } catch {
    return false;
  }
}

/**
 * Computes the strict `<iframe sandbox>` attribute.
 * - Static Safe Mode (default): `""` (scripts strictly blocked, opaque origin, zero Tauri IPC).
 * - Interactive Mode (explicit user confirmation): allows ONLY filtered safe tokens
 *   (`allow-scripts`, optionally `allow-forms`), NEVER `allow-same-origin` or `allow-top-navigation`.
 */
export function computeSandboxAttribute(interactive: boolean, requestedFlags: string[]): string {
  if (!interactive) return "";
  const safe = new Set<string>(["allow-scripts"]);
  for (const flag of requestedFlags) {
    if (ALLOWED_INTERACTIVE_FLAGS.has(flag)) {
      safe.add(flag);
    }
  }
  return Array.from(safe).join(" ");
}

export const SafeHtmlView: React.FC<SafeHtmlViewProps> = ({
  title,
  previewUrl,
  mime,
  sandboxFlags,
}) => {
  const { t } = useI18n();
  const [interactive, setInteractive] = useState(false);
  const [confirmingInteractive, setConfirmingInteractive] = useState(false);
  const [reloadNonce, setReloadNonce] = useState(0);

  const urlAllowed = useMemo(() => isAllowedKovaPreviewUrl(previewUrl), [previewUrl]);
  const sandboxAttr = useMemo(
    () => computeSandboxAttribute(interactive, sandboxFlags),
    [interactive, sandboxFlags],
  );

  if (!urlAllowed) {
    return (
      <div className="ir-container" data-testid="ir-safe-html-blocked">
        <div className="ir-toolbar" style={{ background: "var(--err-soft)", color: "var(--err)" }}>
          <div className="ir-toolbar-group">
            <ShieldAlert size={14} />
            <span style={{ fontWeight: 600 }}>{t("ir.safeHtml.blockedTitle")}</span>
          </div>
        </div>
        <div className="panel-body">
          <p style={{ margin: 0, color: "var(--text-secondary)" }}>
            {t("ir.safeHtml.blockedDesc")}
          </p>
          <pre
            className="mono"
            style={{
              marginTop: 8,
              padding: 8,
              background: "var(--bg-inset)",
              borderRadius: 6,
              color: "var(--err)",
              overflow: "auto",
            }}
          >
            {previewUrl}
          </pre>
        </div>
      </div>
    );
  }

  return (
    <div className="ir-container" data-testid="ir-safe-html">
      <div className="ir-toolbar">
        <div className="ir-toolbar-group">
          {interactive ? (
            <AlertTriangle size={14} style={{ color: "var(--warn)" }} />
          ) : (
            <ShieldCheck size={14} style={{ color: "var(--ok)" }} />
          )}
          <span style={{ fontWeight: 600 }}>{title || t("ir.safeHtml.defaultTitle")}</span>
          <span className="badge">{mime}</span>
          <span className={`badge ${interactive ? "badge-warn" : "badge-ok"}`}>
            {interactive ? t("ir.safeHtml.interactiveBadge") : t("ir.safeHtml.staticBadge")}
          </span>
        </div>

        <div className="ir-toolbar-group">
          {!interactive ? (
            <button
              type="button"
              className="btn btn-xs btn-warn"
              data-testid="safehtml-enable-interactive-btn"
              onClick={() => setConfirmingInteractive(true)}
            >
              {t("ir.safeHtml.enableInteractive")}
            </button>
          ) : (
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => {
                setInteractive(false);
                setConfirmingInteractive(false);
                setReloadNonce((n) => n + 1);
              }}
            >
              {t("ir.safeHtml.returnStatic")}
            </button>
          )}
          <button
            type="button"
            className="btn btn-xs"
            onClick={() => setReloadNonce((n) => n + 1)}
            title={t("ir.safeHtml.reloadTitle")}
          >
            <RefreshCw size={12} />
            {t("ir.safeHtml.reload")}
          </button>
        </div>
      </div>

      {confirmingInteractive && !interactive && (
        <div className="env-guard-banner staging" data-testid="safehtml-confirm-banner">
          <span>{t("ir.safeHtml.confirmBanner")}</span>
          <div className="ir-toolbar-group">
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => setConfirmingInteractive(false)}
            >
              {t("common.cancel")}
            </button>
            <button
              type="button"
              className="btn btn-xs btn-warn"
              data-testid="safehtml-confirm-interactive-btn"
              onClick={() => {
                setInteractive(true);
                setConfirmingInteractive(false);
                setReloadNonce((n) => n + 1);
              }}
            >
              {t("ir.safeHtml.confirmInteractive")}
            </button>
          </div>
        </div>
      )}

      <iframe
        key={`${previewUrl}-${interactive ? "int" : "static"}-${reloadNonce}`}
        className="ir-safehtml-frame"
        title={title || t("ir.safeHtml.defaultTitle")}
        src={previewUrl}
        sandbox={sandboxAttr}
        referrerPolicy="no-referrer"
      />
    </div>
  );
};
