import React, { useMemo, useState } from "react";
import { BarChart3 } from "lucide-react";
import { useI18n } from "../i18n";
import type { ChartSeries, ChartType } from "../types/protocol";

export interface ChartSpecViewProps {
  title: string;
  chartType: ChartType;
  xLabel?: string;
  yLabel?: string;
  series: ChartSeries[];
}

const SERIES_PALETTE = [
  "var(--accent)",
  "var(--info)",
  "var(--warn)",
  "var(--ok)",
  "var(--err)",
  "#a78bfa",
  "#f472b6",
];

export const ChartSpecView: React.FC<ChartSpecViewProps> = ({
  title,
  chartType,
  xLabel,
  yLabel,
  series,
}) => {
  const { t } = useI18n();
  const [hiddenSeries, setHiddenSeries] = useState<Record<string, boolean>>({});
  const [hovered, setHovered] = useState<{
    seriesName: string;
    x: string;
    y: number;
    px: number;
    py: number;
  } | null>(null);

  const visibleSeries = useMemo(
    () => series.filter((s) => !hiddenSeries[s.name]),
    [series, hiddenSeries],
  );

  const { categories, minY, maxY } = useMemo(() => {
    const catSet: string[] = [];
    let minVal = Number.POSITIVE_INFINITY;
    let maxVal = Number.NEGATIVE_INFINITY;

    for (const s of visibleSeries) {
      for (const [rawX, y] of s.points) {
        const label = String(rawX);
        if (!catSet.includes(label)) catSet.push(label);
        if (Number.isFinite(y)) {
          minVal = Math.min(minVal, y);
          maxVal = Math.max(maxVal, y);
        }
      }
    }

    if (!Number.isFinite(minVal) || !Number.isFinite(maxVal)) {
      minVal = 0;
      maxVal = 1;
    }
    if (chartType === "bar" || chartType === "distribution") {
      minVal = Math.min(0, minVal);
    }
    if (minVal === maxVal) {
      maxVal = minVal + 1;
    }
    return { categories: catSet, minY: minVal, maxY: maxVal };
  }, [visibleSeries, chartType]);

  const width = 680;
  const height = 270;
  const pad = { top: 20, right: 24, bottom: 44, left: 56 };
  const plotW = width - pad.left - pad.right;
  const plotH = height - pad.top - pad.bottom;

  const xPos = (index: number) => {
    if (categories.length <= 1) return pad.left + plotW / 2;
    if (chartType === "bar" || chartType === "distribution") {
      const slot = plotW / categories.length;
      return pad.left + slot * index + slot / 2;
    }
    return pad.left + (index / (categories.length - 1)) * plotW;
  };

  const yPos = (val: number) => {
    const ratio = (val - minY) / (maxY - minY);
    return pad.top + plotH - ratio * plotH;
  };

  const yTicks = [0, 0.25, 0.5, 0.75, 1].map((t) => minY + t * (maxY - minY));

  const toggleSeries = (name: string) => {
    setHiddenSeries((prev) => ({ ...prev, [name]: !prev[name] }));
  };

  return (
    <div className="ir-container" data-testid="ir-chart-spec">
      <div className="ir-toolbar">
        <div className="ir-toolbar-group">
          <BarChart3 size={14} />
          <span style={{ fontWeight: 600 }}>{title}</span>
          <span className="badge">{chartType}</span>
        </div>
        <div className="ir-toolbar-group" style={{ flexWrap: "wrap" }}>
          {series.map((s, idx) => {
            const color = SERIES_PALETTE[idx % SERIES_PALETTE.length];
            const isHidden = Boolean(hiddenSeries[s.name]);
            return (
              <button
                key={s.name}
                type="button"
                className="btn btn-xs"
                style={{ opacity: isHidden ? 0.4 : 1 }}
                onClick={() => toggleSeries(s.name)}
              >
                <span
                  style={{
                    width: 8,
                    height: 8,
                    borderRadius: 2,
                    background: color,
                    display: "inline-block",
                  }}
                />
                {s.name}
              </button>
            );
          })}
        </div>
      </div>

      <div style={{ padding: "10px 12px", background: "var(--bg-inset)", position: "relative" }}>
        {categories.length === 0 ? (
          <div className="empty-state">{t("ir.chart.noData")}</div>
        ) : (
          <svg
            viewBox={`0 0 ${width} ${height}`}
            style={{ width: "100%", height: "auto", maxHeight: 300, display: "block" }}
            role="img"
            aria-label={title}
          >
            {/* Horizontal gridlines + Y ticks */}
            {yTicks.map((tick, i) => {
              const y = yPos(tick);
              return (
                <g key={i}>
                  <line
                    x1={pad.left}
                    x2={width - pad.right}
                    y1={y}
                    y2={y}
                    stroke="var(--border-subtle)"
                    strokeDasharray="3 3"
                  />
                  <text
                    x={pad.left - 8}
                    y={y + 4}
                    textAnchor="end"
                    fill="var(--text-muted)"
                    fontSize={10}
                    fontFamily="var(--font-mono)"
                  >
                    {Math.abs(tick) >= 1000 ? tick.toFixed(0) : Number(tick.toFixed(2))}
                  </text>
                </g>
              );
            })}

            {/* Axes */}
            <line
              x1={pad.left}
              x2={pad.left}
              y1={pad.top}
              y2={pad.top + plotH}
              stroke="var(--border-default)"
            />
            <line
              x1={pad.left}
              x2={width - pad.right}
              y1={pad.top + plotH}
              y2={pad.top + plotH}
              stroke="var(--border-default)"
            />

            {/* X category labels (sampled cleanly when dense) */}
            {categories.map((cat, idx) => {
              const step = Math.max(1, Math.ceil(categories.length / 8));
              if (idx % step !== 0 && idx !== categories.length - 1) return null;
              return (
                <text
                  key={cat}
                  x={xPos(idx)}
                  y={pad.top + plotH + 16}
                  textAnchor="middle"
                  fill="var(--text-muted)"
                  fontSize={10}
                  fontFamily="var(--font-mono)"
                >
                  {cat.length > 12 ? `${cat.slice(0, 11)}…` : cat}
                </text>
              );
            })}

            {/* Axis Titles */}
            {xLabel && (
              <text
                x={pad.left + plotW / 2}
                y={height - 6}
                textAnchor="middle"
                fill="var(--text-secondary)"
                fontSize={11}
              >
                {xLabel}
              </text>
            )}
            {yLabel && (
              <text
                x={14}
                y={pad.top + plotH / 2}
                textAnchor="middle"
                fill="var(--text-secondary)"
                fontSize={11}
                transform={`rotate(-90 14 ${pad.top + plotH / 2})`}
              >
                {yLabel}
              </text>
            )}

            {/* Series Geometries */}
            {visibleSeries.map((s) => {
              const originalIdx = series.findIndex((o) => o.name === s.name);
              const color = SERIES_PALETTE[originalIdx % SERIES_PALETTE.length];
              const mapped = s.points.map(([rawX, y]) => {
                const catIdx = categories.indexOf(String(rawX));
                return {
                  rawX: String(rawX),
                  y,
                  px: xPos(catIdx),
                  py: yPos(y),
                };
              });

              if (chartType === "bar" || chartType === "distribution") {
                const slot = plotW / Math.max(1, categories.length);
                const groupW = Math.min(48, slot * 0.72);
                const barW = Math.max(4, groupW / Math.max(1, visibleSeries.length));
                const sIdx = visibleSeries.indexOf(s);
                const zeroY = yPos(Math.max(minY, 0));
                return (
                  <g key={s.name}>
                    {mapped.map((pt, i) => {
                      const bx = pt.px - groupW / 2 + sIdx * barW;
                      const by = Math.min(pt.py, zeroY);
                      const bh = Math.max(1, Math.abs(zeroY - pt.py));
                      return (
                        <rect
                          key={i}
                          x={bx}
                          y={by}
                          width={barW - 1}
                          height={bh}
                          rx={2}
                          fill={color}
                          fillOpacity={0.82}
                          onMouseEnter={() =>
                            setHovered({
                              seriesName: s.name,
                              x: pt.rawX,
                              y: pt.y,
                              px: bx + barW / 2,
                              py: by,
                            })
                          }
                          onMouseLeave={() => setHovered(null)}
                        />
                      );
                    })}
                  </g>
                );
              }

              const pathD = mapped
                .map((pt, i) => `${i === 0 ? "M" : "L"} ${pt.px.toFixed(1)} ${pt.py.toFixed(1)}`)
                .join(" ");

              const areaD =
                mapped.length > 1
                  ? `${pathD} L ${mapped[mapped.length - 1].px.toFixed(1)} ${(pad.top + plotH).toFixed(1)} L ${mapped[0].px.toFixed(1)} ${(pad.top + plotH).toFixed(1)} Z`
                  : "";

              return (
                <g key={s.name}>
                  {chartType === "area" && areaD && (
                    <path d={areaD} fill={color} fillOpacity={0.18} />
                  )}
                  {chartType !== "scatter" && mapped.length > 1 && (
                    <path d={pathD} fill="none" stroke={color} strokeWidth={2} />
                  )}
                  {mapped.map((pt, i) => (
                    <circle
                      key={i}
                      cx={pt.px}
                      cy={pt.py}
                      r={chartType === "scatter" ? 4 : 3}
                      fill={color}
                      stroke="var(--bg-inset)"
                      strokeWidth={1}
                      onMouseEnter={() =>
                        setHovered({
                          seriesName: s.name,
                          x: pt.rawX,
                          y: pt.y,
                          px: pt.px,
                          py: pt.py,
                        })
                      }
                      onMouseLeave={() => setHovered(null)}
                    />
                  ))}
                </g>
              );
            })}

            {/* Hover Callout */}
            {hovered && (
              <g pointerEvents="none">
                <rect
                  x={Math.min(width - 156, Math.max(pad.left, hovered.px - 68))}
                  y={Math.max(4, hovered.py - 36)}
                  width={148}
                  height={28}
                  rx={4}
                  fill="var(--bg-elevated)"
                  stroke="var(--border-strong)"
                />
                <text
                  x={Math.min(width - 82, Math.max(pad.left + 74, hovered.px + 6))}
                  y={Math.max(22, hovered.py - 18)}
                  textAnchor="middle"
                  fill="var(--text-primary)"
                  fontSize={10.5}
                  fontFamily="var(--font-mono)"
                >
                  {hovered.seriesName}: {hovered.x} → {hovered.y}
                </text>
              </g>
            )}
          </svg>
        )}
      </div>
    </div>
  );
};
