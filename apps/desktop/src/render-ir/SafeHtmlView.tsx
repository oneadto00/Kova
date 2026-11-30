import React, { useMemo, useState } from "react";
import { AlertTriangle, RefreshCw, ShieldAlert, ShieldCheck } from "lucide-react";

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
            <span style={{ fontWeight: 600 }}>Blocked Untrusted Preview Origin</span>
          </div>
        </div>
        <div className="panel-body">
          <p style={{ margin: 0, color: "var(--text-secondary)" }}>
            SafeHtml strictly requires a signed <code className="mono">http://127.0.0.1:&lt;port&gt;</code>{" "}
            read-only preview URL issued by <code className="mono">kovad</code>. Refused URL:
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
          <span style={{ fontWeight: 600 }}>{title || "Sandboxed Preview"}</span>
          <span className="badge">{mime}</span>
          <span className={`badge ${interactive ? "badge-warn" : "badge-ok"}`}>
            {interactive ? "Interactive Sandbox (Scripts On · No IPC)" : "Static Safe Mode (Scripts Off)"}
          </span>
        </div>

        <div className="ir-toolbar-group">
          {!interactive ? (
            <button
              type="button"
              className="btn btn-xs btn-warn"
              onClick={() => setConfirmingInteractive(true)}
            >
              Enable Interactive Mode…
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
              Return to Static Safe Mode
            </button>
          )}
          <button
            type="button"
            className="btn btn-xs"
            onClick={() => setReloadNonce((n) => n + 1)}
            title="Reload isolated frame"
          >
            <RefreshCw size={12} />
            Reload
          </button>
        </div>
      </div>

      {confirmingInteractive && !interactive && (
        <div className="env-guard-banner staging" data-testid="safehtml-confirm-banner">
          <span>
            Enabling Interactive Mode runs page JavaScript inside an opaque{" "}
            <code className="mono">&lt;iframe sandbox=&quot;allow-scripts&quot;&gt;</code> with zero
            same-origin access and zero Tauri IPC exposure.
          </span>
          <div className="ir-toolbar-group">
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => setConfirmingInteractive(false)}
            >
              Cancel
            </button>
            <button
              type="button"
              className="btn btn-xs btn-warn"
              onClick={() => {
                setInteractive(true);
                setConfirmingInteractive(false);
                setReloadNonce((n) => n + 1);
              }}
            >
              Confirm Interactive
            </button>
          </div>
        </div>
      )}

      <iframe
        key={`${previewUrl}-${interactive ? "int" : "static"}-${reloadNonce}`}
        className="ir-safehtml-frame"
        title={title || "Kova Sandboxed Preview"}
        src={previewUrl}
        sandbox={sandboxAttr}
        referrerPolicy="no-referrer"
      />
    </div>
  );
};
