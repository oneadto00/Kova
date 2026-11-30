import React, { useMemo, useState } from "react";
import { Network } from "lucide-react";
import { useI18n } from "../i18n";
import type { TopologyEdge, TopologyNode } from "../types/protocol";

export interface TopologyGraphViewProps {
  title?: string;
  nodes: TopologyNode[];
  edges: TopologyEdge[];
  onSelectNode?: (node: TopologyNode) => void;
}

function statusColor(status: string): string {
  const s = status.toLowerCase();
  if (["running", "passing", "healthy", "active", "head", "primary", "succeeded"].includes(s)) {
    return "var(--ok)";
  }
  if (["starting", "stopping", "warn", "warning", "ref", "linked", "pending"].includes(s)) {
    return "var(--warn)";
  }
  if (["failed", "failing", "error", "unreachable", "conflict"].includes(s)) {
    return "var(--err)";
  }
  return "var(--info)";
}

interface PlacedNode {
  node: TopologyNode;
  x: number;
  y: number;
  w: number;
  h: number;
}

export const TopologyGraphView: React.FC<TopologyGraphViewProps> = ({
  title,
  nodes,
  edges,
  onSelectNode,
}) => {
  const { t } = useI18n();
  const [selectedId, setSelectedId] = useState<string | null>(null);

  const layout = useMemo(() => {
    if (nodes.length === 0) {
      return { placed: [] as PlacedNode[], map: new Map<string, PlacedNode>(), width: 520, height: 180 };
    }

    // Assign topological layers via BFS/Kahn relaxation (safe against cycles)
    const inDeg = new Map<string, number>();
    const outgoing = new Map<string, string[]>();
    for (const n of nodes) {
      inDeg.set(n.id, 0);
      outgoing.set(n.id, []);
    }
    for (const e of edges) {
      if (outgoing.has(e.from) && inDeg.has(e.to)) {
        outgoing.get(e.from)!.push(e.to);
        inDeg.set(e.to, (inDeg.get(e.to) ?? 0) + 1);
      }
    }

    const layer = new Map<string, number>();
    const queue: string[] = [];
    for (const n of nodes) {
      if ((inDeg.get(n.id) ?? 0) === 0) {
        layer.set(n.id, 0);
        queue.push(n.id);
      }
    }
    if (queue.length === 0) {
      layer.set(nodes[0].id, 0);
      queue.push(nodes[0].id);
    }

    const visitedCap = nodes.length * 4;
    let steps = 0;
    while (queue.length > 0 && steps < visitedCap) {
      steps += 1;
      const cur = queue.shift()!;
      const curLayer = layer.get(cur) ?? 0;
      for (const next of outgoing.get(cur) ?? []) {
        const nextLayer = curLayer + 1;
        if ((layer.get(next) ?? -1) < nextLayer && nextLayer < nodes.length) {
          layer.set(next, nextLayer);
          queue.push(next);
        }
      }
    }
    for (const n of nodes) {
      if (!layer.has(n.id)) layer.set(n.id, 0);
    }

    const buckets = new Map<number, TopologyNode[]>();
    for (const n of nodes) {
      const l = layer.get(n.id) ?? 0;
      if (!buckets.has(l)) buckets.set(l, []);
      buckets.get(l)!.push(n);
    }

    const sortedLayers = Array.from(buckets.keys()).sort((a, b) => a - b);
    const nodeW = 186;
    const nodeH = 54;
    const colGap = 76;
    const rowGap = 24;
    const padX = 28;
    const padY = 24;

    const placed: PlacedNode[] = [];
    const map = new Map<string, PlacedNode>();
    let maxRows = 1;

    sortedLayers.forEach((l, colIdx) => {
      const list = buckets.get(l)!;
      maxRows = Math.max(maxRows, list.length);
      list.forEach((node, rowIdx) => {
        const p: PlacedNode = {
          node,
          x: padX + colIdx * (nodeW + colGap),
          y: padY + rowIdx * (nodeH + rowGap),
          w: nodeW,
          h: nodeH,
        };
        placed.push(p);
        map.set(node.id, p);
      });
    });

    const width = Math.max(540, padX * 2 + sortedLayers.length * nodeW + Math.max(0, sortedLayers.length - 1) * colGap);
    const height = Math.max(200, padY * 2 + maxRows * nodeH + Math.max(0, maxRows - 1) * rowGap);
    return { placed, map, width, height };
  }, [nodes, edges]);

  const selectedNode = useMemo(
    () => nodes.find((n) => n.id === selectedId) ?? null,
    [nodes, selectedId],
  );

  const selectedEdges = useMemo(
    () =>
      selectedId
        ? edges.filter((e) => e.from === selectedId || e.to === selectedId)
        : [],
    [edges, selectedId],
  );

  return (
    <div className="ir-container" data-testid="ir-topology-graph">
      <div className="ir-toolbar">
        <div className="ir-toolbar-group">
          <Network size={14} />
          <span style={{ fontWeight: 600 }}>{title || t("ir.topo.defaultTitle")}</span>
          <span className="badge">{t("ir.topo.nodesCount", { count: nodes.length })}</span>
          <span className="badge">{t("ir.topo.edgesCount", { count: edges.length })}</span>
        </div>
        {selectedNode && (
          <span className="badge badge-info mono">
            {t("ir.topo.selected", {
              label: selectedNode.label,
              kind: selectedNode.kind,
              status: selectedNode.status,
            })}
          </span>
        )}
      </div>

      {nodes.length === 0 ? (
        <div className="empty-state">{t("ir.topo.empty")}</div>
      ) : (
        <div className="ir-topo-canvas">
          <svg width={layout.width} height={layout.height} role="img" aria-label={title || "Topology"}>
            <defs>
              <marker
                id="kova-arrow"
                viewBox="0 0 10 10"
                refX="8"
                refY="5"
                markerWidth="6"
                markerHeight="6"
                orient="auto-start-reverse"
              >
                <path d="M 0 1 L 10 5 L 0 9 z" fill="var(--text-muted)" />
              </marker>
            </defs>

            {/* Edges */}
            {edges.map((edge, idx) => {
              const from = layout.map.get(edge.from);
              const to = layout.map.get(edge.to);
              if (!from || !to) return null;
              const x1 = from.x + from.w;
              const y1 = from.y + from.h / 2;
              const x2 = to.x;
              const y2 = to.y + to.h / 2;
              const dx = Math.max(32, Math.abs(x2 - x1) * 0.45);
              const pathD = `M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`;
              const highlighted = selectedId === edge.from || selectedId === edge.to;
              const midX = (x1 + x2) / 2;
              const midY = (y1 + y2) / 2 - 5;

              return (
                <g key={`${edge.from}-${edge.to}-${idx}`}>
                  <path
                    d={pathD}
                    fill="none"
                    stroke={highlighted ? "var(--accent)" : "var(--border-strong)"}
                    strokeWidth={highlighted ? 2 : 1.3}
                    markerEnd="url(#kova-arrow)"
                  />
                  {edge.label && (
                    <text
                      x={midX}
                      y={midY}
                      textAnchor="middle"
                      fill="var(--text-muted)"
                      fontSize={10}
                      fontFamily="var(--font-mono)"
                    >
                      {edge.label}
                    </text>
                  )}
                </g>
              );
            })}

            {/* Nodes */}
            {layout.placed.map(({ node, x, y, w, h }) => {
              const isSelected = selectedId === node.id;
              const dotColor = statusColor(node.status);
              return (
                <g
                  key={node.id}
                  style={{ cursor: "pointer" }}
                  onClick={() => {
                    setSelectedId(node.id);
                    onSelectNode?.(node);
                  }}
                >
                  <rect
                    x={x}
                    y={y}
                    width={w}
                    height={h}
                    rx={8}
                    fill="var(--bg-surface)"
                    stroke={isSelected ? "var(--accent)" : "var(--border-default)"}
                    strokeWidth={isSelected ? 2 : 1}
                  />
                  <circle cx={x + 14} cy={y + 20} r={4.5} fill={dotColor} />
                  <text
                    x={x + 25}
                    y={y + 24}
                    fill="var(--text-primary)"
                    fontSize={12}
                    fontWeight={600}
                  >
                    {node.label.length > 21 ? `${node.label.slice(0, 20)}…` : node.label}
                  </text>
                  <text
                    x={x + 25}
                    y={y + 41}
                    fill="var(--text-muted)"
                    fontSize={10.5}
                    fontFamily="var(--font-mono)"
                  >
                    {node.kind} · {node.status}
                  </text>
                </g>
              );
            })}
          </svg>
        </div>
      )}

      {selectedNode && (
        <div
          style={{
            padding: "8px 12px",
            borderTop: "1px solid var(--border-subtle)",
            background: "var(--bg-elevated)",
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            fontSize: 12,
          }}
        >
          <div>
            <strong className="mono">{selectedNode.id}</strong> — {selectedNode.label}{" "}
            <span className="badge">{selectedNode.kind}</span>{" "}
            <span className="badge">{selectedNode.status}</span>
          </div>
          <div style={{ color: "var(--text-secondary)" }}>
            {t("ir.topo.connectedEdges", { count: selectedEdges.length })}
          </div>
        </div>
      )}
    </div>
  );
};
