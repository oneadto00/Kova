import React, { useState } from "react";
import { ArrowRightLeft, Check, Copy, Eye, FolderOpen, Package } from "lucide-react";
import type { ArtifactRecord } from "../types/protocol";
import { nativeBridge } from "../api/daemon";
import { useI18n } from "../i18n";

export interface ArtifactListViewProps {
  title?: string;
  artifacts: ArtifactRecord[];
  onPreviewArtifact?: (artifact: ArtifactRecord) => void;
  onConvertArtifact?: (artifact: ArtifactRecord) => void;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

export const ArtifactListView: React.FC<ArtifactListViewProps> = ({
  title,
  artifacts,
  onPreviewArtifact,
  onConvertArtifact,
}) => {
  const { t } = useI18n();
  const [copiedId, setCopiedId] = useState<string | null>(null);

  const handleCopy = (art: ArtifactRecord) => {
    void navigator.clipboard?.writeText(art.path).catch(() => {});
    setCopiedId(art.id);
    setTimeout(() => setCopiedId(null), 1400);
  };

  return (
    <div className="ir-container" data-testid="ir-artifact-list">
      <div className="ir-toolbar">
        <div className="ir-toolbar-group">
          <Package size={14} />
          <span style={{ fontWeight: 600 }}>{title || t("ir.artifact.defaultTitle")}</span>
          <span className="badge">{t("ir.artifact.itemsCount", { count: artifacts.length })}</span>
        </div>
      </div>

      {artifacts.length === 0 ? (
        <div className="empty-state">{t("ir.artifact.empty")}</div>
      ) : (
        <div className="ir-artifact-grid">
          {artifacts.map((art) => {
            const basename = art.path.split(/[\\/]/).pop() || art.id;
            return (
              <div key={art.id} className="ir-artifact-card">
                <div style={{ display: "flex", justifyContent: "space-between", gap: 6 }}>
                  <strong
                    className="mono"
                    style={{
                      fontSize: 12,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                    title={art.path}
                  >
                    {basename}
                  </strong>
                  <span className="badge">{formatBytes(art.sizeBytes)}</span>
                </div>

                <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                  <span className="badge badge-info">{art.kind}</span>
                  <span className="badge">{art.mime}</span>
                </div>

                <div
                  className="mono"
                  style={{
                    fontSize: 11,
                    color: "var(--text-muted)",
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                  title={art.path}
                >
                  {art.path}
                </div>

                <div style={{ display: "flex", flexWrap: "wrap", gap: 5, marginTop: 2 }}>
                  {onPreviewArtifact && (
                    <button
                      type="button"
                      className="btn btn-xs btn-primary"
                      onClick={() => onPreviewArtifact(art)}
                    >
                      <Eye size={11} />
                      {t("common.preview")}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-xs"
                    onClick={() => void nativeBridge.revealInFileManager(art.path)}
                    title={t("ir.artifact.revealTitle")}
                  >
                    <FolderOpen size={11} />
                    {t("ir.artifact.reveal")}
                  </button>
                  <button
                    type="button"
                    className="btn btn-xs"
                    onClick={() => handleCopy(art)}
                  >
                    {copiedId === art.id ? <Check size={11} /> : <Copy size={11} />}
                    {copiedId === art.id ? t("common.copied") : t("ir.artifact.pathBtn")}
                  </button>
                  {onConvertArtifact && (
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => onConvertArtifact(art)}
                    >
                      <ArrowRightLeft size={11} />
                      {t("ir.artifact.convert")}
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
};
