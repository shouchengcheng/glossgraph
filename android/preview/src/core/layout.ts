import {
  Card,
  CardLink,
  DEFAULT_LAYOUT_CONFIG,
  LayoutConfig,
  MindMapNode,
  NodeSize,
  WorkspaceSnapshot,
} from './types';

export interface ForestIndex {
  roots: string[];
  childrenByParent: Record<string, string[]>;
}

export interface LinkIndex {
  outgoing: Record<string, CardLink[]>;
  incoming: Record<string, CardLink[]>;
}

export function buildForestIndex(snapshot: WorkspaceSnapshot): ForestIndex {
  const validIds = new Set(Object.keys(snapshot.mindMapNodes));
  const rootNodes: MindMapNode[] = [];
  const grouped: Record<string, MindMapNode[]> = {};

  for (const node of Object.values(snapshot.mindMapNodes)) {
    if (!node.parentId || !validIds.has(node.parentId)) {
      rootNodes.push(node);
    } else {
      if (!grouped[node.parentId]) grouped[node.parentId] = [];
      grouped[node.parentId].push(node);
    }
  }

  const compareNodes = (a: MindMapNode, b: MindMapNode): number => {
    if (a.orderIndex !== b.orderIndex) return a.orderIndex - b.orderIndex;
    return a.id.localeCompare(b.id);
  };

  rootNodes.sort(compareNodes);
  const childrenByParent: Record<string, string[]> = {};
  for (const [parentId, list] of Object.entries(grouped)) {
    list.sort(compareNodes);
    childrenByParent[parentId] = list.map((n) => n.id);
  }

  return {
    roots: rootNodes.map((n) => n.id),
    childrenByParent,
  };
}

export function buildLinkIndex(links: Record<string, CardLink>): LinkIndex {
  const outgoing: Record<string, CardLink[]> = {};
  const incoming: Record<string, CardLink[]> = {};
  for (const link of Object.values(links)) {
    if (!outgoing[link.sourceId]) outgoing[link.sourceId] = [];
    if (!incoming[link.targetId]) incoming[link.targetId] = [];
    outgoing[link.sourceId].push(link);
    incoming[link.targetId].push(link);
  }
  return { outgoing, incoming };
}

function sanitizeDim(v: number): number {
  return Number.isFinite(v) && v >= 1 ? v : 1;
}

export function estimateNodeSize(
  card: Card | undefined,
  hasRegionAnchor: boolean,
  showNotes: boolean,
  regionRect?: { width: number; height: number },
  pageAspectRatio = 1.25
): NodeSize {
  if (!card) return { width: DEFAULT_LAYOUT_CONFIG.nodeWidth, height: DEFAULT_LAYOUT_CONFIG.nodeHeight };
  const width = hasRegionAnchor ? 256 : 244;
  let height = 56; // outer padding (24px) + footer row (26px) + vertical gaps
  if (card.customTitle && card.customTitle.trim().length > 0) {
    height += 28;
  }
  if (hasRegionAnchor) {
    if (regionRect && regionRect.width > 0.01 && regionRect.height > 0.01) {
      const innerWidth = 212;
      const cropAspect = (regionRect.height * pageAspectRatio) / regionRect.width;
      const previewHeight = Math.min(200, Math.max(110, Math.round(innerWidth * cropAspect)));
      height += previewHeight + 36;
    } else {
      height += 146; // region preview header + default cropped screenshot + padding
    }
  }
  if (card.excerptText.trim().length > 0) {
    const charsPerLine = hasRegionAnchor ? 24 : 22;
    const lines = Math.min(4, Math.max(1, Math.ceil(card.excerptText.length / charsPerLine)));
    height += lines * 20 + 8;
  }
  if (showNotes && card.noteMarkdown.trim().length > 0) {
    const rawLines = card.noteMarkdown.split('\n').filter((l) => l.trim().length > 0);
    const wrappedLines = rawLines.reduce(
      (sum, line) => sum + Math.max(1, Math.ceil(line.length / 20)),
      0
    );
    height += Math.min(5, wrappedLines) * 19 + 26;
  }
  return { width, height: Math.max(96, height) };
}

function resolveSize(
  nodeId: string,
  nodeSizes: Record<string, NodeSize>,
  config: LayoutConfig
): NodeSize {
  const s = nodeSizes[nodeId];
  if (!s) {
    return { width: sanitizeDim(config.nodeWidth), height: sanitizeDim(config.nodeHeight) };
  }
  return { width: sanitizeDim(s.width), height: sanitizeDim(s.height) };
}

export function aabbsOverlap(
  x1: number,
  y1: number,
  s1: NodeSize,
  x2: number,
  y2: number,
  s2: NodeSize
): boolean {
  return x1 < x2 + s2.width && x2 < x1 + s1.width && y1 < y2 + s2.height && y2 < y1 + s1.height;
}

interface PreorderEntry {
  id: string;
  depth: number;
  width: number;
  height: number;
  children: string[];
}

/**
 * Deterministic 4-pass horizontal tidy forest layout ported directly from
 * `crates/gloss-graph/src/layout.rs::compute_forest_layout_with_sizes`.
 */
export function computeForestLayoutWithSizes(
  snapshot: WorkspaceSnapshot,
  config: LayoutConfig = DEFAULT_LAYOUT_CONFIG,
  nodeSizes: Record<string, NodeSize> = {}
): Array<{ id: string; x: number; y: number }> {
  const forest = buildForestIndex(snapshot);
  const visited = new Set<string>();
  const treeEntries: PreorderEntry[][] = [];

  for (const rootId of forest.roots) {
    if (!snapshot.mindMapNodes[rootId] || visited.has(rootId)) continue;
    visited.add(rootId);
    const entries: PreorderEntry[] = [];
    const stack: Array<{ id: string; depth: number }> = [{ id: rootId, depth: 0 }];

    while (stack.length > 0) {
      const current = stack.pop()!;
      const rawChildren = forest.childrenByParent[current.id] ?? [];
      const filteredChildren: string[] = [];
      for (const childId of rawChildren) {
        if (snapshot.mindMapNodes[childId] && !visited.has(childId)) {
          visited.add(childId);
          filteredChildren.push(childId);
        }
      }
      for (let i = filteredChildren.length - 1; i >= 0; i--) {
        stack.push({ id: filteredChildren[i], depth: current.depth + 1 });
      }
      const size = resolveSize(current.id, nodeSizes, config);
      entries.push({
        id: current.id,
        depth: current.depth,
        width: size.width,
        height: size.height,
        children: filteredChildren,
      });
    }
    treeEntries.push(entries);
  }

  if (treeEntries.length === 0) return [];

  const hGap = Math.max(0, config.horizontalGap);
  const vGap = Math.max(0, config.verticalGap);
  const treeGap = Math.max(0, config.treeGap);

  const nodeHeights: Record<string, number> = {};
  const subtreeHeights: Record<string, number> = {};
  const bandTops: Record<string, number> = {};
  const yCoords: Record<string, number> = {};
  const result: Array<{ id: string; x: number; y: number }> = [];

  let treeCursorY = config.originY;

  for (const entries of treeEntries) {
    for (const e of entries) nodeHeights[e.id] = e.height;

    // Pass 1 (bottom-up): subtree band heights
    for (let i = entries.length - 1; i >= 0; i--) {
      const e = entries[i];
      if (e.children.length === 0) {
        subtreeHeights[e.id] = e.height;
      } else {
        let sum = 0;
        e.children.forEach((cid, idx) => {
          if (idx > 0) sum += vGap;
          sum += subtreeHeights[cid];
        });
        subtreeHeights[e.id] = Math.max(sum, e.height);
      }
    }

    const rootId = entries[0].id;
    const treeHeight = subtreeHeights[rootId];
    bandTops[rootId] = treeCursorY;

    // Pass 2 (top-down): partition vertical bands
    for (const e of entries) {
      if (e.children.length === 0) continue;
      const parentBandTop = bandTops[e.id];
      const parentHeight = subtreeHeights[e.id];
      let childrenSum = 0;
      e.children.forEach((cid, idx) => {
        if (idx > 0) childrenSum += vGap;
        childrenSum += subtreeHeights[cid];
      });
      let childY = parentBandTop + Math.max(0, (parentHeight - childrenSum) * 0.5);
      for (const cid of e.children) {
        bandTops[cid] = childY;
        childY += subtreeHeights[cid] + vGap;
      }
    }

    // Pass 3 (bottom-up): place leaves and center parents on first/last child centers
    for (let i = entries.length - 1; i >= 0; i--) {
      const e = entries[i];
      if (e.children.length === 0) {
        yCoords[e.id] = bandTops[e.id];
      } else {
        const firstId = e.children[0];
        const lastId = e.children[e.children.length - 1];
        const firstCenter = yCoords[firstId] + nodeHeights[firstId] * 0.5;
        const lastCenter = yCoords[lastId] + nodeHeights[lastId] * 0.5;
        const idealY = 0.5 * (firstCenter + lastCenter) - e.height * 0.5;
        const bandTop = bandTops[e.id];
        const bandMaxY = Math.max(bandTop, bandTop + subtreeHeights[e.id] - e.height);
        yCoords[e.id] = Math.min(bandMaxY, Math.max(bandTop, idealY));
      }
    }

    // Pass 4: dynamic column X per depth
    let maxDepth = 0;
    for (const e of entries) {
      if (e.depth > maxDepth) maxDepth = e.depth;
    }
    const maxWidthAtDepth = new Array<number>(maxDepth + 1).fill(0);
    for (const e of entries) {
      if (e.width > maxWidthAtDepth[e.depth]) {
        maxWidthAtDepth[e.depth] = e.width;
      }
    }
    const colX = new Array<number>(maxDepth + 1).fill(config.originX);
    for (let d = 0; d < maxDepth; d++) {
      colX[d + 1] = colX[d] + maxWidthAtDepth[d] + hGap;
    }

    for (const e of entries) {
      result.push({ id: e.id, x: Math.round(colX[e.depth]), y: Math.round(yCoords[e.id]) });
    }
    treeCursorY += treeHeight + treeGap;
  }

  return result;
}

export function suggestChildPositionWithSizes(
  snapshot: WorkspaceSnapshot,
  parentId: string | null,
  config: LayoutConfig = DEFAULT_LAYOUT_CONFIG,
  nodeSizes: Record<string, NodeSize> = {},
  newNodeSize: NodeSize = { width: config.nodeWidth, height: config.nodeHeight }
): { x: number; y: number } {
  const sanitizedNew: NodeSize = {
    width: sanitizeDim(newNodeSize.width),
    height: sanitizeDim(newNodeSize.height),
  };
  const forest = buildForestIndex(snapshot);
  const allNodes = Object.values(snapshot.mindMapNodes);

  if (!parentId || !snapshot.mindMapNodes[parentId]) {
    if (allNodes.length === 0) return { x: config.originX, y: config.originY };
    let maxBottom = -Infinity;
    for (const node of allNodes) {
      const sz = resolveSize(node.id, nodeSizes, config);
      maxBottom = Math.max(maxBottom, node.y + sz.height);
    }
    return { x: config.originX, y: Math.max(config.originY, Math.round(maxBottom + config.treeGap)) };
  }

  const parent = snapshot.mindMapNodes[parentId];
  const parentSize = resolveSize(parentId, nodeSizes, config);
  const childX = Math.round(parent.x + parentSize.width + config.horizontalGap);

  const children = forest.childrenByParent[parentId] ?? [];
  let candidateY: number;
  if (children.length === 0) {
    candidateY = parent.y;
  } else {
    let maxBottom = -Infinity;
    const visited = new Set<string>([parentId]);
    const stack = [...children];
    while (stack.length > 0) {
      const descId = stack.pop()!;
      if (visited.has(descId)) continue;
      visited.add(descId);
      const descNode = snapshot.mindMapNodes[descId];
      if (!descNode) continue;
      const descSize = resolveSize(descId, nodeSizes, config);
      maxBottom = Math.max(maxBottom, descNode.y + descSize.height);
      if (!descNode.collapsed) {
        for (const gc of forest.childrenByParent[descId] ?? []) {
          if (!visited.has(gc)) stack.push(gc);
        }
      }
    }
    candidateY = Number.isFinite(maxBottom) ? Math.round(maxBottom + config.verticalGap) : parent.y;
  }

  const safeVGap = Math.max(0, config.verticalGap);
  for (let iter = 0; iter <= allNodes.length; iter++) {
    let collided = false;
    for (const existing of allNodes) {
      const existingSize = resolveSize(existing.id, nodeSizes, config);
      if (aabbsOverlap(childX, candidateY, sanitizedNew, existing.x, existing.y, existingSize)) {
        const nextY = existing.y + existingSize.height + safeVGap;
        candidateY = nextY > candidateY ? Math.round(nextY) : Math.round(candidateY + existingSize.height + safeVGap);
        collided = true;
        break;
      }
    }
    if (!collided) break;
  }

  return { x: childX, y: candidateY };
}

/**
 * Returns the set of node IDs visible on canvas given collapsed ancestors and optional hoist root.
 */
export function computeVisibleNodeIds(
  snapshot: WorkspaceSnapshot,
  hoistRootId: string | null
): Set<string> {
  const forest = buildForestIndex(snapshot);
  const visible = new Set<string>();
  const startRoots =
    hoistRootId && snapshot.mindMapNodes[hoistRootId] ? [hoistRootId] : forest.roots;

  const stack = [...startRoots];
  while (stack.length > 0) {
    const id = stack.pop()!;
    const node = snapshot.mindMapNodes[id];
    if (!node || visible.has(id)) continue;
    visible.add(id);
    if (!node.collapsed) {
      for (const childId of forest.childrenByParent[id] ?? []) {
        stack.push(childId);
      }
    }
  }
  return visible;
}

/**
 * Computes ancestor chain for a node (excluding itself), used when auto-expanding collapsed paths.
 */
export function getAncestorIds(snapshot: WorkspaceSnapshot, nodeId: string): string[] {
  const ancestors: string[] = [];
  const seen = new Set<string>([nodeId]);
  let cursor = snapshot.mindMapNodes[nodeId]?.parentId ?? null;
  while (cursor && !seen.has(cursor)) {
    seen.add(cursor);
    ancestors.push(cursor);
    cursor = snapshot.mindMapNodes[cursor]?.parentId ?? null;
  }
  return ancestors;
}

/**
 * Incremental local reflow after a region screenshot card changes aspect ratio on PointerUp.
 * Keeps `resizedNodeId` anchored and pushes down only overlapping nodes in the affected
 * vertical band while preserving unrelated branches' manual coordinates.
 */
export function resolveLocalOverlapAfterResize(
  snapshot: WorkspaceSnapshot,
  resizedNodeId: string,
  config: LayoutConfig = DEFAULT_LAYOUT_CONFIG,
  nodeSizes: Record<string, NodeSize> = {}
): Array<{ id: string; x: number; y: number }> {
  if (!snapshot.mindMapNodes[resizedNodeId]) return [];
  const safeVGap = Math.max(16, config.verticalGap);
  const working: Record<string, { x: number; y: number }> = {};
  for (const node of Object.values(snapshot.mindMapNodes)) {
    working[node.id] = { x: node.x, y: node.y };
  }
  const orderedIds = Object.values(snapshot.mindMapNodes)
    .sort((a, b) => (a.y !== b.y ? a.y - b.y : a.x !== b.x ? a.x - b.x : a.id.localeCompare(b.id)))
    .map((n) => n.id);

  const moved = new Set<string>();
  const queue: string[] = [resizedNodeId];
  let guard = 0;
  const maxIters = orderedIds.length * orderedIds.length + 8;

  while (queue.length > 0 && guard < maxIters) {
    guard += 1;
    const srcId = queue.shift()!;
    const srcPos = working[srcId];
    if (!srcPos) continue;
    const srcSize = resolveSize(srcId, nodeSizes, config);

    for (const otherId of orderedIds) {
      if (otherId === srcId || otherId === resizedNodeId) continue;
      const otherPos = working[otherId];
      if (!otherPos) continue;
      const otherSize = resolveSize(otherId, nodeSizes, config);

      const horizontalOverlap =
        srcPos.x < otherPos.x + otherSize.width && otherPos.x < srcPos.x + srcSize.width;
      if (!horizontalOverlap) continue;
      const verticalOverlap =
        srcPos.y < otherPos.y + otherSize.height &&
        otherPos.y < srcPos.y + srcSize.height + safeVGap;
      if (verticalOverlap && otherPos.y >= srcPos.y - 1) {
        const targetY = Math.round(srcPos.y + srcSize.height + safeVGap);
        if (targetY > otherPos.y + 0.5) {
          working[otherId] = { x: otherPos.x, y: targetY };
          moved.add(otherId);
          queue.push(otherId);
        }
      }
    }
  }

  moved.delete(resizedNodeId);
  return Array.from(moved).map((id) => ({
    id,
    x: working[id].x,
    y: working[id].y,
  }));
}
