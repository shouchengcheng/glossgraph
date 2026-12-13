import {
  AnnotationColor,
  Card,
  MindMapNode,
  WorkspaceSnapshot,
  cardResolvableSourceAnchor,
} from './types';
import { computeForestLayoutWithSizes, estimateNodeSize } from './layout';

export interface NodeRelationSnapshot {
  nodeId: string;
  oldParentId: string | null;
  oldOrderIndex: number;
  oldCollapsed: boolean;
}

export interface RelationMutationResult {
  nextSnapshot: WorkspaceSnapshot;
  affectedNodeIds: string[];
  expandedParentId: string | null;
  createdGroupCard?: Card;
  createdGroupNode?: MindMapNode;
  label: string;
  beforeNodes: NodeRelationSnapshot[];
}

export function orderedSiblings(
  nodes: Record<string, MindMapNode>,
  parentId: string | null
): MindMapNode[] {
  return Object.values(nodes)
    .filter((n) => n.parentId === parentId)
    .sort((a, b) => (a.orderIndex !== b.orderIndex ? a.orderIndex - b.orderIndex : a.id.localeCompare(b.id)));
}

/**
 * Collects `rootNodeIds` plus all of their descendants.
 * Used both for DAG cycle rejection and `ReparentPicking` UI dimming (`~25%` alpha).
 */
export function collectSubtreeNodeIds(
  nodes: Record<string, MindMapNode>,
  rootNodeIds: Iterable<string>
): Set<string> {
  const childrenByParent: Record<string, string[]> = {};
  for (const n of Object.values(nodes)) {
    if (!n.parentId) continue;
    if (!childrenByParent[n.parentId]) childrenByParent[n.parentId] = [];
    childrenByParent[n.parentId].push(n.id);
  }
  const visited = new Set<string>();
  const queue: string[] = [];
  for (const id of rootNodeIds) {
    if (nodes[id] && !visited.has(id)) {
      visited.add(id);
      queue.push(id);
    }
  }
  while (queue.length > 0) {
    const cur = queue.shift()!;
    for (const cid of childrenByParent[cur] ?? []) {
      if (!visited.has(cid)) {
        visited.add(cid);
        queue.push(cid);
      }
    }
  }
  return visited;
}

export function wouldCreateCycle(
  nodes: Record<string, MindMapNode>,
  movingNodeId: string,
  newParentId: string | null
): boolean {
  if (!newParentId) return false;
  let cursor: string | null = newParentId;
  const seen = new Set<string>();
  while (cursor && !seen.has(cursor)) {
    if (cursor === movingNodeId) return true;
    seen.add(cursor);
    cursor = nodes[cursor]?.parentId ?? null;
  }
  return false;
}

export function canMoveUp(snapshot: WorkspaceSnapshot, nodeId: string): boolean {
  const node = snapshot.mindMapNodes[nodeId];
  if (!node) return false;
  const sibs = orderedSiblings(snapshot.mindMapNodes, node.parentId);
  return sibs.findIndex((s) => s.id === nodeId) > 0;
}

export function canMoveDown(snapshot: WorkspaceSnapshot, nodeId: string): boolean {
  const node = snapshot.mindMapNodes[nodeId];
  if (!node) return false;
  const sibs = orderedSiblings(snapshot.mindMapNodes, node.parentId);
  const idx = sibs.findIndex((s) => s.id === nodeId);
  return idx >= 0 && idx < sibs.length - 1;
}

export function canIndent(snapshot: WorkspaceSnapshot, nodeId: string): boolean {
  return canMoveUp(snapshot, nodeId);
}

export function canOutdent(snapshot: WorkspaceSnapshot, nodeId: string): boolean {
  return Boolean(snapshot.mindMapNodes[nodeId]?.parentId);
}

export function canDetach(snapshot: WorkspaceSnapshot, nodeId: string): boolean {
  return Boolean(snapshot.mindMapNodes[nodeId]?.parentId);
}

function reflowAfterRelationChange(
  snapshot: WorkspaceSnapshot,
  showNotes = true
): WorkspaceSnapshot {
  const sizes: Record<string, { width: number; height: number }> = {};
  for (const node of Object.values(snapshot.mindMapNodes)) {
    const card = snapshot.cards[node.cardId];
    const primaryAnchor = card ? cardResolvableSourceAnchor(snapshot, card) : undefined;
    const regionPayload =
      primaryAnchor?.payload.kind === 'Region' ? primaryAnchor.payload : undefined;
    const hasRegionVisual = Boolean(regionPayload) || Boolean(card?.detachedImageDataUrl);
    sizes[node.id] = estimateNodeSize(
      card,
      hasRegionVisual,
      showNotes,
      regionPayload?.normRect,
      regionPayload?.pageAspectRatio ?? 1.25
    );
  }
  const positions = computeForestLayoutWithSizes(snapshot, undefined, sizes);
  const nextNodes = { ...snapshot.mindMapNodes };
  for (const pos of positions) {
    const existing = nextNodes[pos.id];
    if (existing) {
      nextNodes[pos.id] = { ...existing, x: pos.x, y: pos.y };
    }
  }
  return { ...snapshot, mindMapNodes: nextNodes };
}

export function moveNodeInSnapshot(
  snapshot: WorkspaceSnapshot,
  nodeId: string,
  newParentId: string | null,
  targetIndex?: number,
  showNotes = true
): RelationMutationResult {
  const moving = snapshot.mindMapNodes[nodeId];
  if (!moving) throw new Error(`NodeNotFound:${nodeId}`);
  if (newParentId !== null) {
    if (!snapshot.mindMapNodes[newParentId]) throw new Error(`NodeNotFound:${newParentId}`);
    if (wouldCreateCycle(snapshot.mindMapNodes, nodeId, newParentId)) {
      throw new Error('CycleDetected');
    }
  }

  const oldParentId = moving.parentId;
  const nextNodes: Record<string, MindMapNode> = { ...snapshot.mindMapNodes };
  const beforeMap = new Map<string, NodeRelationSnapshot>();
  const recordBefore = (n: MindMapNode) => {
    if (!beforeMap.has(n.id)) {
      beforeMap.set(n.id, {
        nodeId: n.id,
        oldParentId: n.parentId,
        oldOrderIndex: n.orderIndex,
        oldCollapsed: n.collapsed,
      });
    }
  };

  recordBefore(moving);

  let expandedParentId: string | null = null;
  if (newParentId !== null) {
    const targetParent = nextNodes[newParentId];
    if (targetParent.collapsed) {
      recordBefore(targetParent);
      nextNodes[newParentId] = { ...targetParent, collapsed: false };
      expandedParentId = newParentId;
    }
  }

  if (oldParentId === newParentId) {
    const withoutMoving = orderedSiblings(nextNodes, oldParentId).filter((s) => s.id !== nodeId);
    const clampedIdx = Math.max(
      0,
      Math.min(withoutMoving.length, targetIndex ?? withoutMoving.length)
    );
    const reordered = [...withoutMoving];
    reordered.splice(clampedIdx, 0, moving);
    reordered.forEach((sib, idx) => {
      recordBefore(sib);
      nextNodes[sib.id] = { ...nextNodes[sib.id], parentId: newParentId, orderIndex: idx };
    });
  } else {
    const oldSibs = orderedSiblings(nextNodes, oldParentId).filter((s) => s.id !== nodeId);
    oldSibs.forEach((sib, idx) => {
      recordBefore(sib);
      nextNodes[sib.id] = { ...nextNodes[sib.id], orderIndex: idx };
    });

    const newSibs = orderedSiblings(nextNodes, newParentId).filter((s) => s.id !== nodeId);
    const clampedIdx = Math.max(0, Math.min(newSibs.length, targetIndex ?? newSibs.length));
    newSibs.splice(clampedIdx, 0, { ...moving, parentId: newParentId });
    newSibs.forEach((sib, idx) => {
      recordBefore(sib);
      nextNodes[sib.id] = { ...nextNodes[sib.id], parentId: newParentId, orderIndex: idx };
    });
  }

  const reflowed = reflowAfterRelationChange({ ...snapshot, mindMapNodes: nextNodes }, showNotes);
  const affectedNodeIds = Object.keys(reflowed.mindMapNodes).filter((id) => {
    const old = snapshot.mindMapNodes[id];
    const cur = reflowed.mindMapNodes[id];
    return (
      !old ||
      old.parentId !== cur.parentId ||
      old.orderIndex !== cur.orderIndex ||
      old.collapsed !== cur.collapsed ||
      old.x !== cur.x ||
      old.y !== cur.y
    );
  });

  return {
    nextSnapshot: reflowed,
    affectedNodeIds,
    expandedParentId,
    label: newParentId === null ? '已设为独立根节点' : '已调整节点关系',
    beforeNodes: Array.from(beforeMap.values()),
  };
}

export function moveSiblingStepInSnapshot(
  snapshot: WorkspaceSnapshot,
  nodeId: string,
  delta: number,
  showNotes = true
): RelationMutationResult | null {
  const node = snapshot.mindMapNodes[nodeId];
  if (!node) throw new Error(`NodeNotFound:${nodeId}`);
  const sibs = orderedSiblings(snapshot.mindMapNodes, node.parentId);
  const curIdx = sibs.findIndex((s) => s.id === nodeId);
  if (curIdx < 0) return null;
  const nextIdx = Math.max(0, Math.min(sibs.length - 1, curIdx + delta));
  if (nextIdx === curIdx) return null;
  return moveNodeInSnapshot(snapshot, nodeId, node.parentId, nextIdx, showNotes);
}

export function detachNodeInSnapshot(
  snapshot: WorkspaceSnapshot,
  nodeId: string,
  showNotes = true
): RelationMutationResult {
  const rootCount = Object.values(snapshot.mindMapNodes).filter(
    (n) => n.parentId === null && n.id !== nodeId
  ).length;
  return moveNodeInSnapshot(snapshot, nodeId, null, rootCount, showNotes);
}

export function indentNodeInSnapshot(
  snapshot: WorkspaceSnapshot,
  nodeId: string,
  showNotes = true
): RelationMutationResult | null {
  const node = snapshot.mindMapNodes[nodeId];
  if (!node) throw new Error(`NodeNotFound:${nodeId}`);
  const sibs = orderedSiblings(snapshot.mindMapNodes, node.parentId);
  const idx = sibs.findIndex((s) => s.id === nodeId);
  if (idx <= 0) return null;
  const prevSib = sibs[idx - 1];
  const childCount = orderedSiblings(snapshot.mindMapNodes, prevSib.id).length;
  return moveNodeInSnapshot(snapshot, nodeId, prevSib.id, childCount, showNotes);
}

export function outdentNodeInSnapshot(
  snapshot: WorkspaceSnapshot,
  nodeId: string,
  showNotes = true
): RelationMutationResult | null {
  const node = snapshot.mindMapNodes[nodeId];
  if (!node || !node.parentId) return null;
  const parent = snapshot.mindMapNodes[node.parentId];
  if (!parent) return null;
  const parentSibs = orderedSiblings(snapshot.mindMapNodes, parent.parentId);
  const parentIdx = Math.max(0, parentSibs.findIndex((s) => s.id === parent.id));
  return moveNodeInSnapshot(snapshot, nodeId, parent.parentId, parentIdx + 1, showNotes);
}

let groupIdSeq = 1;

export function groupNodesInSnapshot(
  snapshot: WorkspaceSnapshot,
  nodeIds: string[],
  groupTitle = '分组主题',
  nowMs = Date.now(),
  showNotes = true
): RelationMutationResult | null {
  const validIds = Array.from(new Set(nodeIds.filter((id) => Boolean(snapshot.mindMapNodes[id]))));
  if (validIds.length === 0) return null;

  const selectedSet = new Set(validIds);
  const topLevelIds = validIds.filter((nid) => {
    let cur = snapshot.mindMapNodes[nid]?.parentId ?? null;
    const seen = new Set<string>();
    while (cur && !seen.has(cur)) {
      if (selectedSet.has(cur)) return false;
      seen.add(cur);
      cur = snapshot.mindMapNodes[cur]?.parentId ?? null;
    }
    return true;
  });
  if (topLevelIds.length === 0) return null;

  const first = snapshot.mindMapNodes[topLevelIds[0]];
  const targetParentId = first.parentId;
  const targetSibs = orderedSiblings(snapshot.mindMapNodes, targetParentId);
  const insertIdx = Math.max(0, targetSibs.findIndex((s) => s.id === first.id));

  const seqNo = snapshot.nextCardSeqNo;
  groupIdSeq += 1;
  const groupCardId = `crd-grp-${nowMs.toString(36)}-${groupIdSeq}`;
  const groupNodeId = `nod-grp-${nowMs.toString(36)}-${groupIdSeq}`;
  const firstColor: AnnotationColor =
    snapshot.cards[first.cardId]?.color ?? 'Blue';

  const groupCard: Card = {
    id: groupCardId,
    seqNo,
    anchorId: null,
    extraAnchorIds: [],
    customTitle: groupTitle.trim() || null,
    color: firstColor,
    excerptText: '',
    noteMarkdown: '',
    tags: ['分组'],
    createdAtMs: nowMs,
    updatedAtMs: nowMs,
  };
  const groupNode: MindMapNode = {
    id: groupNodeId,
    cardId: groupCardId,
    parentId: targetParentId,
    x: first.x,
    y: first.y,
    collapsed: false,
    orderIndex: insertIdx,
  };

  const beforeNodes: NodeRelationSnapshot[] = topLevelIds.map((id) => {
    const n = snapshot.mindMapNodes[id];
    return {
      nodeId: n.id,
      oldParentId: n.parentId,
      oldOrderIndex: n.orderIndex,
      oldCollapsed: n.collapsed,
    };
  });

  const nextCards = { ...snapshot.cards, [groupCardId]: groupCard };
  const nextNodes: Record<string, MindMapNode> = {
    ...snapshot.mindMapNodes,
    [groupNodeId]: groupNode,
  };
  const topSet = new Set(topLevelIds);
  const affectedParents = new Set<string | null>([targetParentId]);
  topLevelIds.forEach((id) => affectedParents.add(snapshot.mindMapNodes[id]?.parentId ?? null));

  const remainingTarget = orderedSiblings(nextNodes, targetParentId).filter(
    (s) => s.id !== groupNodeId && !topSet.has(s.id)
  );
  remainingTarget.splice(Math.min(insertIdx, remainingTarget.length), 0, groupNode);
  remainingTarget.forEach((sib, idx) => {
    nextNodes[sib.id] = { ...nextNodes[sib.id], parentId: targetParentId, orderIndex: idx };
  });

  topLevelIds.forEach((id, idx) => {
    nextNodes[id] = { ...nextNodes[id], parentId: groupNodeId, orderIndex: idx };
  });

  for (const pid of affectedParents) {
    if (pid === targetParentId) continue;
    const remaining = orderedSiblings(nextNodes, pid).filter((s) => !topSet.has(s.id));
    remaining.forEach((sib, idx) => {
      nextNodes[sib.id] = { ...nextNodes[sib.id], orderIndex: idx };
    });
  }

  const intermediate: WorkspaceSnapshot = {
    ...snapshot,
    cards: nextCards,
    mindMapNodes: nextNodes,
    nextCardSeqNo: seqNo + 1,
  };
  const reflowed = reflowAfterRelationChange(intermediate, showNotes);
  const affectedNodeIds = Object.keys(reflowed.mindMapNodes).filter((id) => {
    const old = snapshot.mindMapNodes[id];
    const cur = reflowed.mindMapNodes[id];
    return !old || JSON.stringify(old) !== JSON.stringify(cur);
  });

  return {
    nextSnapshot: reflowed,
    affectedNodeIds,
    expandedParentId: null,
    createdGroupCard: groupCard,
    createdGroupNode: reflowed.mindMapNodes[groupNodeId],
    label: `已将 ${topLevelIds.length} 张卡片成组`,
    beforeNodes,
  };
}

export function batchMoveNodesInSnapshot(
  snapshot: WorkspaceSnapshot,
  nodeIds: string[],
  newParentId: string | null,
  targetIndex?: number,
  showNotes = true
): RelationMutationResult | null {
  const validIds = Array.from(new Set(nodeIds.filter((id) => Boolean(snapshot.mindMapNodes[id]))));
  if (validIds.length === 0) return null;

  const forbidden = collectSubtreeNodeIds(snapshot.mindMapNodes, validIds);
  if (newParentId !== null) {
    if (!snapshot.mindMapNodes[newParentId]) throw new Error(`NodeNotFound:${newParentId}`);
    if (forbidden.has(newParentId)) throw new Error('CycleDetected');
  }

  const selectedSet = new Set(validIds);
  const topLevelIds = validIds.filter((nid) => {
    let cur = snapshot.mindMapNodes[nid]?.parentId ?? null;
    const seen = new Set<string>();
    while (cur && !seen.has(cur)) {
      if (selectedSet.has(cur)) return false;
      seen.add(cur);
      cur = snapshot.mindMapNodes[cur]?.parentId ?? null;
    }
    return true;
  });
  if (topLevelIds.length === 0) return null;

  const beforeNodes: NodeRelationSnapshot[] = topLevelIds.map((id) => {
    const n = snapshot.mindMapNodes[id];
    return {
      nodeId: n.id,
      oldParentId: n.parentId,
      oldOrderIndex: n.orderIndex,
      oldCollapsed: n.collapsed,
    };
  });

  const nextNodes: Record<string, MindMapNode> = { ...snapshot.mindMapNodes };
  let expandedParentId: string | null = null;
  if (newParentId !== null && nextNodes[newParentId].collapsed) {
    nextNodes[newParentId] = { ...nextNodes[newParentId], collapsed: false };
    expandedParentId = newParentId;
  }

  const topSet = new Set(topLevelIds);
  const oldParents = new Set(topLevelIds.map((id) => snapshot.mindMapNodes[id]?.parentId ?? null));

  const targetSibs = orderedSiblings(nextNodes, newParentId).filter((s) => !topSet.has(s.id));
  const insertAt = Math.max(0, Math.min(targetSibs.length, targetIndex ?? targetSibs.length));
  const movedNodes = topLevelIds.map((id) => ({ ...nextNodes[id], parentId: newParentId }));
  targetSibs.splice(insertAt, 0, ...movedNodes);
  targetSibs.forEach((sib, idx) => {
    nextNodes[sib.id] = { ...nextNodes[sib.id], parentId: newParentId, orderIndex: idx };
  });

  for (const oldPid of oldParents) {
    if (oldPid === newParentId) continue;
    const rem = orderedSiblings(nextNodes, oldPid).filter((s) => !topSet.has(s.id));
    rem.forEach((sib, idx) => {
      nextNodes[sib.id] = { ...nextNodes[sib.id], orderIndex: idx };
    });
  }

  const reflowed = reflowAfterRelationChange({ ...snapshot, mindMapNodes: nextNodes }, showNotes);
  const affectedNodeIds = Object.keys(reflowed.mindMapNodes).filter((id) => {
    const old = snapshot.mindMapNodes[id];
    const cur = reflowed.mindMapNodes[id];
    return !old || JSON.stringify(old) !== JSON.stringify(cur);
  });

  return {
    nextSnapshot: reflowed,
    affectedNodeIds,
    expandedParentId,
    label: newParentId === null ? `已批量脱离 ${topLevelIds.length} 张卡片` : `已批量重挂 ${topLevelIds.length} 张卡片`,
    beforeNodes,
  };
}
