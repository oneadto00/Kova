import type { GitCommitNode } from "../types/kova";

export interface Palette3D {
  top: string;
  topLight: string;
  side: string;
  glow: string;
}

export const MAINLINE_PALETTE: Palette3D = {
  top: "#0A84FF",
  topLight: "#64B5FF",
  side: "#0051A8",
  glow: "rgba(10, 132, 255, 0.35)",
};

export const WORKING_PALETTE: Palette3D = {
  top: "#FF9F0A",
  topLight: "#FFD166",
  side: "#B25E00",
  glow: "rgba(255, 159, 10, 0.38)",
};

const LEFT_PALETTES: Palette3D[] = [
  { top: "#30D158", topLight: "#80F09C", side: "#1A7F37", glow: "rgba(48, 209, 88, 0.34)" },
  { top: "#32ADE6", topLight: "#8CD7FA", side: "#0E6F9E", glow: "rgba(50, 173, 230, 0.34)" },
  { top: "#00C7BE", topLight: "#76ECE6", side: "#007A74", glow: "rgba(0, 199, 190, 0.34)" },
];

const RIGHT_PALETTES: Palette3D[] = [
  { top: "#BF5AF2", topLight: "#E1A8FF", side: "#7D2AB0", glow: "rgba(191, 90, 242, 0.34)" },
  { top: "#FF375F", topLight: "#FF8DA3", side: "#B2183A", glow: "rgba(255, 55, 95, 0.34)" },
  { top: "#5E5CE6", topLight: "#A5A4FF", side: "#3634A3", glow: "rgba(94, 92, 230, 0.34)" },
];

export interface GraphNode3D {
  commit: GitCommitNode;
  row: number;
  /** Signed lane: 0 = center mainline spine, -1/-2 = left side branches, +1/+2 = right side branches */
  lane: number;
  x: number;
  y: number;
  palette: Palette3D;
  isMainline: boolean;
  isHead: boolean;
  isRoot: boolean;
  isMerge: boolean;
}

export interface GraphEdge3D {
  id: string;
  fromX: number;
  fromY: number;
  toX: number;
  toY: number;
  palette: Palette3D;
  isMainline: boolean;
}

export interface Graph3DLayout {
  nodes: GraphNode3D[];
  edges: GraphEdge3D[];
  width: number;
  height: number;
  centerX: number;
  rowStepY: number;
  workingNode: {
    x: number;
    y: number;
    headX: number;
    headY: number;
    palette: Palette3D;
  } | null;
}

const LANE_STEP_X = 118;
const ROW_STEP_Y = 74;
const TOP_PAD = 46;
const BOTTOM_PAD = 56;
const SIDE_MARGIN = 175;

function paletteForLane(lane: number): Palette3D {
  if (lane === 0) return MAINLINE_PALETTE;
  if (lane < 0) return LEFT_PALETTES[(Math.abs(lane) - 1) % LEFT_PALETTES.length];
  return RIGHT_PALETTES[(lane - 1) % RIGHT_PALETTES.length];
}

/**
 * Centered Pseudo-3D Git Topology Layout:
 * - The branch owning the first-created root node forms the straight vertical center spine (lane = 0).
 * - Other branches fork outward symmetrically to the left (-1, -2...) and right (+1, +2...)
 *   from their exact creation/fork commit on the mainline.
 */
export function computePseudo3DGitLayout(
  commits: GitCommitNode[],
  mainlineHashes: string[],
  headOid: string | null,
  hasWorkingChanges: boolean
): Graph3DLayout {
  if (commits.length === 0) {
    return {
      nodes: [],
      edges: [],
      width: 440,
      height: 220,
      centerX: 220,
      rowStepY: ROW_STEP_Y,
      workingNode: null,
    };
  }

  const mainlineSet = new Set(mainlineHashes);
  const byHash = new Map<string, GitCommitNode>();
  const rowIndexByHash = new Map<string, number>();
  const childrenByHash = new Map<string, string[]>();

  const rowOffset = hasWorkingChanges ? 1 : 0;

  commits.forEach((c, idx) => {
    byHash.set(c.hash, c);
    rowIndexByHash.set(c.hash, idx + rowOffset);
    childrenByHash.set(c.hash, []);
  });

  for (const c of commits) {
    for (const p of c.parents) {
      const list = childrenByHash.get(p);
      if (list) list.push(c.hash);
    }
  }

  // Assign signed lanes: mainline = 0; side chains alternate -1, +1, -2, +2...
  const laneByHash = new Map<string, number>();
  for (const c of commits) {
    if (mainlineSet.has(c.hash)) {
      laneByHash.set(c.hash, 0);
    }
  }

  // Track occupied row intervals per non-zero lane to avoid visual collision
  const laneIntervals = new Map<number, Array<[number, number]>>();
  const candidateLanes = [-1, 1, -2, 2, -3, 3, -4, 4];

  const isLaneFree = (lane: number, minR: number, maxR: number): boolean => {
    const intervals = laneIntervals.get(lane) ?? [];
    return intervals.every(([a, b]) => maxR < a || minR > b);
  };

  const reserveLane = (lane: number, minR: number, maxR: number) => {
    const intervals = laneIntervals.get(lane) ?? [];
    intervals.push([minR, maxR]);
    laneIntervals.set(lane, intervals);
  };

  // Walk non-mainline commits top-down (newest first) to form coherent side branch chains
  let sideToggle = 0;
  for (const c of commits) {
    if (laneByHash.has(c.hash)) continue;

    // Collect this side chain along first-parent while unassigned & non-mainline
    const chain: string[] = [];
    let cur: string | null = c.hash;
    while (cur && !laneByHash.has(cur) && byHash.has(cur)) {
      chain.push(cur);
      const commitNode: GitCommitNode = byHash.get(cur)!;
      cur = commitNode.parents[0] ?? null;
    }

    // Compute vertical row span including fork parent and any merge children
    let minRow = rowIndexByHash.get(chain[0])!;
    let maxRow = rowIndexByHash.get(chain[chain.length - 1])!;
    for (const h of chain) {
      const r = rowIndexByHash.get(h)!;
      if (r < minRow) minRow = r;
      if (r > maxRow) maxRow = r;
      const kids = childrenByHash.get(h) ?? [];
      for (const k of kids) {
        const kr = rowIndexByHash.get(k);
        if (kr !== undefined && kr < minRow) minRow = kr;
      }
      const node = byHash.get(h)!;
      for (const p of node.parents) {
        const pr = rowIndexByHash.get(p);
        if (pr !== undefined && pr > maxRow) maxRow = pr;
      }
    }

    // Alternate starting preference between Left (-1) and Right (+1) for visual balance
    const orderedCandidates =
      sideToggle % 2 === 0
        ? candidateLanes
        : [1, -1, 2, -2, 3, -3, 4, -4];
    sideToggle += 1;

    let chosenLane = orderedCandidates[0];
    for (const cand of orderedCandidates) {
      if (isLaneFree(cand, minRow, maxRow)) {
        chosenLane = cand;
        break;
      }
    }

    reserveLane(chosenLane, minRow, maxRow);
    for (const h of chain) {
      laneByHash.set(h, chosenLane);
    }
  }

  // Determine left/right extent for balanced center spine
  let maxLeft = 0;
  let maxRight = 0;
  for (const lane of laneByHash.values()) {
    if (lane < 0 && -lane > maxLeft) maxLeft = -lane;
    if (lane > 0 && lane > maxRight) maxRight = lane;
  }

  const symmetricSpan = Math.max(maxLeft, maxRight, 1);
  const centerX = SIDE_MARGIN + symmetricSpan * LANE_STEP_X;
  const width = centerX * 2;
  const totalRows = commits.length + rowOffset;
  const height = TOP_PAD + Math.max(totalRows - 1, 0) * ROW_STEP_Y + BOTTOM_PAD;

  const nodeMap = new Map<string, GraphNode3D>();
  const nodes: GraphNode3D[] = commits.map((commit, idx) => {
    const row = idx + rowOffset;
    const lane = laneByHash.get(commit.hash) ?? 0;
    const x = centerX + lane * LANE_STEP_X;
    const y = TOP_PAD + row * ROW_STEP_Y;
    const isMainline = lane === 0;
    const isHead = commit.hash === headOid || commit.refs.some((r) => r.isHead);
    const node: GraphNode3D = {
      commit,
      row,
      lane,
      x,
      y,
      palette: paletteForLane(lane),
      isMainline,
      isHead,
      isRoot: commit.parents.length === 0,
      isMerge: commit.parents.length > 1,
    };
    nodeMap.set(commit.hash, node);
    return node;
  });

  const edges: GraphEdge3D[] = [];
  for (const node of nodes) {
    for (let pIdx = 0; pIdx < node.commit.parents.length; pIdx++) {
      const parentHash = node.commit.parents[pIdx];
      const parentNode = nodeMap.get(parentHash);
      if (!parentNode) continue;

      const isMainEdge = node.isMainline && parentNode.isMainline && pIdx === 0;
      const edgePalette =
        node.lane !== 0
          ? node.palette
          : parentNode.lane !== 0
            ? parentNode.palette
            : MAINLINE_PALETTE;

      edges.push({
        id: `${node.commit.hash}->${parentHash}`,
        fromX: node.x,
        fromY: node.y,
        toX: parentNode.x,
        toY: parentNode.y,
        palette: edgePalette,
        isMainline: isMainEdge,
      });
    }
  }

  let workingNode: Graph3DLayout["workingNode"] = null;
  if (hasWorkingChanges) {
    const headNode = nodes.find((n) => n.isHead) ?? nodes[0];
    workingNode = {
      x: headNode.x,
      y: TOP_PAD,
      headX: headNode.x,
      headY: headNode.y,
      palette: WORKING_PALETTE,
    };
  }

  return {
    nodes,
    edges,
    width,
    height,
    centerX,
    rowStepY: ROW_STEP_Y,
    workingNode,
  };
}
