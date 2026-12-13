import {
  Anchor,
  AnnotationColor,
  AnnotationStyleKind,
  Card,
  CardLink,
  GlossDocument,
  MindMapNode,
  NormRect,
  WorkspaceSnapshot,
  cardAllAnchorIds,
} from './types';
import {
  computeForestLayoutWithSizes,
  estimateNodeSize,
  getAncestorIds,
  resolveLocalOverlapAfterResize,
  suggestChildPositionWithSizes,
} from './layout';
import { buildVersionedBlobHash } from './regionGeometry';
import {
  RelationMutationResult,
  batchMoveNodesInSnapshot,
  detachNodeInSnapshot,
  groupNodesInSnapshot,
  indentNodeInSnapshot,
  moveNodeInSnapshot,
  moveSiblingStepInSnapshot,
  outdentNodeInSnapshot,
} from './mindmapRelations';

export interface HistoryState {
  snapshot: WorkspaceSnapshot;
  undoStack: WorkspaceSnapshot[];
  redoStack: WorkspaceSnapshot[];
}

export function createInitialHistory(snapshot: WorkspaceSnapshot): HistoryState {
  return {
    snapshot,
    undoStack: [],
    redoStack: [],
  };
}

let idCounter = 100;
function makeId(prefix: string): string {
  idCounter += 1;
  return `${prefix}-${Date.now().toString(36)}-${idCounter.toString(36)}`;
}

function estimateSnapshotNodeSizes(
  snapshot: WorkspaceSnapshot,
  showNotes = true
): Record<string, { width: number; height: number }> {
  const sizes: Record<string, { width: number; height: number }> = {};
  for (const node of Object.values(snapshot.mindMapNodes)) {
    const card = snapshot.cards[node.cardId];
    const primaryAnchor = card?.anchorId ? snapshot.anchors[card.anchorId] : undefined;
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
  return sizes;
}

function commitSnapshot(
  state: HistoryState,
  next: WorkspaceSnapshot,
  recordUndo = true
): HistoryState {
  if (!recordUndo) {
    return { ...state, snapshot: next };
  }
  const undoStack = [...state.undoStack, state.snapshot].slice(-80);
  return {
    snapshot: next,
    undoStack,
    redoStack: [],
  };
}

export function undoHistory(state: HistoryState): HistoryState {
  if (state.undoStack.length === 0) return state;
  const previous = state.undoStack[state.undoStack.length - 1];
  return {
    snapshot: previous,
    undoStack: state.undoStack.slice(0, -1),
    redoStack: [...state.redoStack, state.snapshot],
  };
}

export function redoHistory(state: HistoryState): HistoryState {
  if (state.redoStack.length === 0) return state;
  const next = state.redoStack[state.redoStack.length - 1];
  return {
    snapshot: next,
    undoStack: [...state.undoStack, state.snapshot],
    redoStack: state.redoStack.slice(0, -1),
  };
}

export function registerDocument(state: HistoryState, doc: GlossDocument): HistoryState {
  const next: WorkspaceSnapshot = {
    ...state.snapshot,
    documents: {
      ...state.snapshot.documents,
      [doc.id]: doc,
    },
  };
  return commitSnapshot(state, next, false);
}

/**
 * Returns all cards currently linked to at least one anchor belonging to `docId`.
 */
export function getCardsBoundToDocument(snapshot: WorkspaceSnapshot, docId: string): Card[] {
  const docAnchorIds = new Set(
    Object.values(snapshot.anchors)
      .filter((a) => a.docId === docId)
      .map((a) => a.id)
  );
  if (docAnchorIds.size === 0) return [];
  return Object.values(snapshot.cards).filter((card) =>
    cardAllAnchorIds(card).some((aid) => docAnchorIds.has(aid))
  );
}

/**
 * Deletes a document from the workspace.
 * - `keepCards: true`: removes the document and its anchors, detaches deleted anchor IDs
 *   from affected cards (disabling source jump-back), preserves captured screenshot bitmaps
 *   on detached region cards, and keeps all MindMap nodes and bidirectional links intact.
 * - `keepCards: false`: removes the document, its anchors, and permanently deletes cards
 *   whose anchors belonged solely to that document (reparenting surviving child MindMap nodes
 *   and pruning dangling links). Multi-doc cards retain surviving anchors from other documents.
 */
export function deleteDocument(
  state: HistoryState,
  docId: string,
  options: { keepCards: boolean }
): { state: HistoryState; affectedCardIds: string[]; removedCardIds: string[] } {
  if (!state.snapshot.documents[docId]) {
    return { state, affectedCardIds: [], removedCardIds: [] };
  }

  const nextDocuments = { ...state.snapshot.documents };
  delete nextDocuments[docId];

  const docAnchorIds = new Set<string>();
  const nextAnchors: Record<string, Anchor> = {};
  for (const anchor of Object.values(state.snapshot.anchors)) {
    if (anchor.docId === docId) {
      docAnchorIds.add(anchor.id);
    } else {
      nextAnchors[anchor.id] = anchor;
    }
  }

  const nextCards: Record<string, Card> = { ...state.snapshot.cards };
  const affectedCardIds: string[] = [];
  const removedCardIds: string[] = [];

  for (const card of Object.values(state.snapshot.cards)) {
    const allIds = cardAllAnchorIds(card);
    const removedForThisCard = allIds.filter((aid) => docAnchorIds.has(aid));
    if (removedForThisCard.length === 0) continue;

    affectedCardIds.push(card.id);
    const survivingAnchors = allIds.filter((aid) => !docAnchorIds.has(aid));

    if (!options.keepCards && survivingAnchors.length === 0) {
      delete nextCards[card.id];
      removedCardIds.push(card.id);
    } else {
      // Preserve any captured region screenshot bitmap before stripping the deleted doc's anchor
      let detachedImageDataUrl = card.detachedImageDataUrl;
      let detachedImageLabel = card.detachedImageLabel;
      if (!detachedImageDataUrl) {
        for (const removedAid of removedForThisCard) {
          const oldAnc = state.snapshot.anchors[removedAid];
          if (oldAnc?.payload.kind === 'Region') {
            if (oldAnc.payload.cropImageDataUrl) {
              detachedImageDataUrl = oldAnc.payload.cropImageDataUrl;
            }
            if (!detachedImageLabel && oldAnc.payload.previewLabel) {
              detachedImageLabel = oldAnc.payload.previewLabel;
            }
            break;
          }
        }
      }

      nextCards[card.id] = {
        ...card,
        anchorId: survivingAnchors[0] ?? null,
        extraAnchorIds: survivingAnchors.slice(1),
        detachedImageDataUrl,
        detachedImageLabel,
      };
    }
  }

  const removedCardSet = new Set(removedCardIds);
  const nextMindMapNodes: Record<string, MindMapNode> = { ...state.snapshot.mindMapNodes };
  if (removedCardSet.size > 0) {
    for (const node of Object.values(state.snapshot.mindMapNodes)) {
      if (removedCardSet.has(node.cardId)) {
        const parentId = nextMindMapNodes[node.id]?.parentId ?? null;
        delete nextMindMapNodes[node.id];
        for (const child of Object.values(nextMindMapNodes)) {
          if (child.parentId === node.id) {
            nextMindMapNodes[child.id] = { ...child, parentId };
          }
        }
      }
    }
  }

  const nextLinks: Record<string, CardLink> = {};
  for (const link of Object.values(state.snapshot.cardLinks)) {
    if (!removedCardSet.has(link.sourceId) && !removedCardSet.has(link.targetId)) {
      nextLinks[link.id] = link;
    }
  }

  const nextSnapshot: WorkspaceSnapshot = {
    ...state.snapshot,
    documents: nextDocuments,
    anchors: nextAnchors,
    cards: nextCards,
    mindMapNodes: nextMindMapNodes,
    cardLinks: nextLinks,
  };

  return {
    state: commitSnapshot(state, nextSnapshot, true),
    affectedCardIds,
    removedCardIds,
  };
}

export function createTextExcerpt(
  state: HistoryState,
  params: {
    docId: string;
    pageIdx: number;
    passageId?: string;
    normRect: NormRect;
    style: AnnotationStyleKind;
    color: AnnotationColor;
    excerptText: string;
    noteMarkdown?: string;
    parentNodeId?: string | null;
    addToMindMap?: boolean;
    nowMs?: number;
  }
): { state: HistoryState; card: Card; anchor: Anchor; node: MindMapNode | null } {
  const doc = state.snapshot.documents[params.docId];
  if (!doc) {
    throw new Error(`DocumentNotFound:${params.docId}`);
  }
  const now = params.nowMs ?? Date.now();
  const anchorId = makeId('anc');
  const cardId = makeId('crd');
  const seqNo = state.snapshot.nextCardSeqNo;

  const anchor: Anchor = {
    id: anchorId,
    docId: params.docId,
    pageIdx: params.pageIdx,
    payload: {
      kind: 'Text',
      passageId: params.passageId,
      normRect: params.normRect,
      style: params.style,
      color: params.color,
    },
    createdAtMs: now,
  };

  const card: Card = {
    id: cardId,
    seqNo,
    anchorId,
    extraAnchorIds: [],
    customTitle: null,
    color: params.color,
    excerptText: params.excerptText.trim(),
    noteMarkdown: params.noteMarkdown ?? '',
    tags: [],
    createdAtMs: now,
    updatedAtMs: now,
  };

  const nextMindMapNodes = { ...state.snapshot.mindMapNodes };
  let createdNode: MindMapNode | null = null;
  if (params.addToMindMap !== false) {
    const parentId = params.parentNodeId ?? null;
    const sizes = estimateSnapshotNodeSizes(state.snapshot, true);
    const newSize = estimateNodeSize(card, false, true);
    const pos = suggestChildPositionWithSizes(state.snapshot, parentId, undefined, sizes, newSize);
    const siblingCount = Object.values(nextMindMapNodes).filter(
      (n) => n.parentId === parentId
    ).length;
    createdNode = {
      id: makeId('nod'),
      cardId,
      parentId,
      x: pos.x,
      y: pos.y,
      collapsed: false,
      orderIndex: siblingCount,
    };
    nextMindMapNodes[createdNode.id] = createdNode;
  }

  const next: WorkspaceSnapshot = {
    ...state.snapshot,
    anchors: { ...state.snapshot.anchors, [anchorId]: anchor },
    cards: { ...state.snapshot.cards, [cardId]: card },
    mindMapNodes: nextMindMapNodes,
    nextCardSeqNo: seqNo + 1,
  };

  return { state: commitSnapshot(state, next, true), card, anchor, node: createdNode };
}

export function createRegionExcerpt(
  state: HistoryState,
  params: {
    docId: string;
    pageIdx: number;
    normRect: NormRect;
    color: AnnotationColor;
    previewLabel?: string;
    cropImageDataUrl?: string;
    pageAspectRatio?: number;
    caption?: string;
    parentNodeId?: string | null;
    nowMs?: number;
  }
): { state: HistoryState; card: Card; anchor: Anchor; node: MindMapNode } {
  const doc = state.snapshot.documents[params.docId];
  if (!doc) {
    throw new Error(`DocumentNotFound:${params.docId}`);
  }
  const now = params.nowMs ?? Date.now();
  const anchorId = makeId('anc');
  const cardId = makeId('crd');
  const seqNo = state.snapshot.nextCardSeqNo;
  const blobHash = `region-${params.docId.slice(-4)}-p${params.pageIdx + 1}-${Math.round(params.normRect.x * 100)}x${Math.round(params.normRect.y * 100)}`;

  const anchor: Anchor = {
    id: anchorId,
    docId: params.docId,
    pageIdx: params.pageIdx,
    payload: {
      kind: 'Region',
      normRect: params.normRect,
      imageBlobHash: blobHash,
      previewLabel: params.previewLabel ?? `第 ${params.pageIdx + 1} 页区域截图`,
      cropImageDataUrl: params.cropImageDataUrl,
      pageAspectRatio: params.pageAspectRatio,
      color: params.color,
    },
    createdAtMs: now,
  };

  const card: Card = {
    id: cardId,
    seqNo,
    anchorId,
    extraAnchorIds: [],
    customTitle: null,
    color: params.color,
    excerptText: params.caption?.trim() ?? '',
    noteMarkdown: '',
    tags: ['区域截图'],
    createdAtMs: now,
    updatedAtMs: now,
  };

  const parentId = params.parentNodeId ?? null;
  const sizes = estimateSnapshotNodeSizes(state.snapshot, true);
  const newSize = estimateNodeSize(card, true, true, params.normRect, params.pageAspectRatio ?? 1.25);
  const pos = suggestChildPositionWithSizes(state.snapshot, parentId, undefined, sizes, newSize);
  const siblingCount = Object.values(state.snapshot.mindMapNodes).filter(
    (n) => n.parentId === parentId
  ).length;
  const node: MindMapNode = {
    id: makeId('nod'),
    cardId,
    parentId,
    x: pos.x,
    y: pos.y,
    collapsed: false,
    orderIndex: siblingCount,
  };

  const next: WorkspaceSnapshot = {
    ...state.snapshot,
    anchors: { ...state.snapshot.anchors, [anchorId]: anchor },
    cards: { ...state.snapshot.cards, [cardId]: card },
    mindMapNodes: { ...state.snapshot.mindMapNodes, [node.id]: node },
    nextCardSeqNo: seqNo + 1,
  };
  return { state: commitSnapshot(state, next, true), card, anchor, node };
}

let regionRevCounter = 1;

/**
 * Updates an existing Region anchor's `normRect`, versioned `imageBlobHash` (`<card_id>_v<rev>`),
 * optional captured crop bitmap, and performs incremental local overlap resolution in the MindMap
 * if the card's new aspect ratio causes it to collide with sibling nodes.
 */
export function updateRegionAnchor(
  state: HistoryState,
  params: {
    anchorId: string;
    normRect: NormRect;
    previewLabel?: string;
    cropImageDataUrl?: string;
    pageAspectRatio?: number;
    rev?: number;
    showNotes?: boolean;
    recordUndo?: boolean;
  }
): {
  state: HistoryState;
  anchor: Anchor;
  movedNodeIds: string[];
  previousNormRect: NormRect;
  previousBlobHash: string;
} {
  const existing = state.snapshot.anchors[params.anchorId];
  if (!existing || existing.payload.kind !== 'Region') {
    throw new Error(`RegionAnchorNotFound:${params.anchorId}`);
  }
  const boundCard = Object.values(state.snapshot.cards).find((c) =>
    cardAllAnchorIds(c).includes(params.anchorId)
  );
  const rev = params.rev ?? ++regionRevCounter;
  const newBlobHash = buildVersionedBlobHash(boundCard?.id ?? params.anchorId, rev);

  const updatedAnchor: Anchor = {
    ...existing,
    payload: {
      ...existing.payload,
      normRect: params.normRect,
      imageBlobHash: newBlobHash,
      previewLabel: params.previewLabel ?? existing.payload.previewLabel,
      cropImageDataUrl:
        params.cropImageDataUrl !== undefined
          ? params.cropImageDataUrl
          : existing.payload.cropImageDataUrl,
      pageAspectRatio:
        params.pageAspectRatio !== undefined
          ? params.pageAspectRatio
          : existing.payload.pageAspectRatio,
    },
  };

  let nextSnapshot: WorkspaceSnapshot = {
    ...state.snapshot,
    anchors: { ...state.snapshot.anchors, [params.anchorId]: updatedAnchor },
  };

  const movedNodeIds: string[] = [];
  if (boundCard) {
    const boundNode = Object.values(nextSnapshot.mindMapNodes).find(
      (n) => n.cardId === boundCard.id
    );
    if (boundNode) {
      const sizes = estimateSnapshotNodeSizes(nextSnapshot, params.showNotes ?? true);
      const adjustments = resolveLocalOverlapAfterResize(
        nextSnapshot,
        boundNode.id,
        undefined,
        sizes
      );
      if (adjustments.length > 0) {
        const nextNodes = { ...nextSnapshot.mindMapNodes };
        for (const adj of adjustments) {
          const prev = nextNodes[adj.id];
          if (prev) {
            nextNodes[adj.id] = { ...prev, x: adj.x, y: adj.y };
            movedNodeIds.push(adj.id);
          }
        }
        nextSnapshot = { ...nextSnapshot, mindMapNodes: nextNodes };
      }
    }
  }

  return {
    state: commitSnapshot(state, nextSnapshot, params.recordUndo ?? true),
    anchor: updatedAnchor,
    movedNodeIds,
    previousNormRect: existing.payload.normRect,
    previousBlobHash: existing.payload.imageBlobHash,
  };
}

export function createStandaloneCard(
  state: HistoryState,
  params: {
    customTitle?: string | null;
    excerptText: string;
    noteMarkdown?: string;
    color?: AnnotationColor;
    tags?: string[];
    parentNodeId?: string | null;
    nowMs?: number;
  }
): { state: HistoryState; card: Card; node: MindMapNode } {
  const now = params.nowMs ?? Date.now();
  const cardId = makeId('crd');
  const seqNo = state.snapshot.nextCardSeqNo;

  const card: Card = {
    id: cardId,
    seqNo,
    anchorId: null,
    extraAnchorIds: [],
    customTitle: params.customTitle?.trim() || null,
    color: params.color ?? 'Blue',
    excerptText: params.excerptText.trim(),
    noteMarkdown: params.noteMarkdown ?? '',
    tags: params.tags ?? [],
    createdAtMs: now,
    updatedAtMs: now,
  };

  const parentId = params.parentNodeId ?? null;
  const sizes = estimateSnapshotNodeSizes(state.snapshot, true);
  const newSize = estimateNodeSize(card, false, true);
  const pos = suggestChildPositionWithSizes(state.snapshot, parentId, undefined, sizes, newSize);
  const siblingCount = Object.values(state.snapshot.mindMapNodes).filter(
    (n) => n.parentId === parentId
  ).length;
  const node: MindMapNode = {
    id: makeId('nod'),
    cardId,
    parentId,
    x: pos.x,
    y: pos.y,
    collapsed: false,
    orderIndex: siblingCount,
  };

  const next: WorkspaceSnapshot = {
    ...state.snapshot,
    cards: { ...state.snapshot.cards, [cardId]: card },
    mindMapNodes: { ...state.snapshot.mindMapNodes, [node.id]: node },
    nextCardSeqNo: seqNo + 1,
  };
  return { state: commitSnapshot(state, next, true), card, node };
}

export function updateCard(
  state: HistoryState,
  cardId: string,
  patch: {
    customTitle?: string | null;
    noteMarkdown?: string;
    color?: AnnotationColor | null;
    tags?: string[];
  },
  nowMs = Date.now()
): HistoryState {
  const existing = state.snapshot.cards[cardId];
  if (!existing) throw new Error(`CardNotFound:${cardId}`);

  const nextColor = patch.color !== undefined ? patch.color : existing.color;
  const updated: Card = {
    ...existing,
    customTitle:
      patch.customTitle !== undefined
        ? patch.customTitle?.trim() || null
        : existing.customTitle,
    noteMarkdown: patch.noteMarkdown !== undefined ? patch.noteMarkdown : existing.noteMarkdown,
    color: nextColor,
    tags:
      patch.tags !== undefined
        ? Array.from(new Set(patch.tags.map((t) => t.trim()).filter(Boolean)))
        : existing.tags,
    updatedAtMs: nowMs,
  };

  const nextAnchors = { ...state.snapshot.anchors };
  if (nextColor) {
    for (const aid of cardAllAnchorIds(updated)) {
      const anc = nextAnchors[aid];
      if (!anc) continue;
      nextAnchors[aid] = {
        ...anc,
        payload: { ...anc.payload, color: nextColor },
      };
    }
  }

  return commitSnapshot(
    state,
    {
      ...state.snapshot,
      cards: { ...state.snapshot.cards, [cardId]: updated },
      anchors: nextAnchors,
    },
    true
  );
}

export function reparentMindMapNode(
  state: HistoryState,
  nodeId: string,
  newParentId: string | null,
  targetIndex?: number,
  showNotes = true
): HistoryState {
  const res = moveNodeInSnapshot(state.snapshot, nodeId, newParentId, targetIndex, showNotes);
  return commitSnapshot(state, res.nextSnapshot, true);
}

export function moveMindMapNodeRelation(
  state: HistoryState,
  nodeId: string,
  newParentId: string | null,
  targetIndex?: number,
  showNotes = true
): { state: HistoryState; result: RelationMutationResult } {
  const result = moveNodeInSnapshot(state.snapshot, nodeId, newParentId, targetIndex, showNotes);
  return { state: commitSnapshot(state, result.nextSnapshot, true), result };
}

export function moveMindMapSiblingStep(
  state: HistoryState,
  nodeId: string,
  delta: number,
  showNotes = true
): { state: HistoryState; result: RelationMutationResult | null } {
  const result = moveSiblingStepInSnapshot(state.snapshot, nodeId, delta, showNotes);
  if (!result) return { state, result: null };
  return { state: commitSnapshot(state, result.nextSnapshot, true), result };
}

export function detachMindMapNode(
  state: HistoryState,
  nodeId: string,
  showNotes = true
): { state: HistoryState; result: RelationMutationResult } {
  const result = detachNodeInSnapshot(state.snapshot, nodeId, showNotes);
  return { state: commitSnapshot(state, result.nextSnapshot, true), result };
}

export function indentMindMapNode(
  state: HistoryState,
  nodeId: string,
  showNotes = true
): { state: HistoryState; result: RelationMutationResult | null } {
  const result = indentNodeInSnapshot(state.snapshot, nodeId, showNotes);
  if (!result) return { state, result: null };
  return { state: commitSnapshot(state, result.nextSnapshot, true), result };
}

export function outdentMindMapNode(
  state: HistoryState,
  nodeId: string,
  showNotes = true
): { state: HistoryState; result: RelationMutationResult | null } {
  const result = outdentNodeInSnapshot(state.snapshot, nodeId, showNotes);
  if (!result) return { state, result: null };
  return { state: commitSnapshot(state, result.nextSnapshot, true), result };
}

export function groupMindMapNodes(
  state: HistoryState,
  nodeIds: string[],
  groupTitle = '分组主题',
  showNotes = true
): { state: HistoryState; result: RelationMutationResult | null } {
  const result = groupNodesInSnapshot(state.snapshot, nodeIds, groupTitle, Date.now(), showNotes);
  if (!result) return { state, result: null };
  return { state: commitSnapshot(state, result.nextSnapshot, true), result };
}

export function batchMoveMindMapNodes(
  state: HistoryState,
  nodeIds: string[],
  newParentId: string | null,
  targetIndex?: number,
  showNotes = true
): { state: HistoryState; result: RelationMutationResult | null } {
  const result = batchMoveNodesInSnapshot(
    state.snapshot,
    nodeIds,
    newParentId,
    targetIndex,
    showNotes
  );
  if (!result) return { state, result: null };
  return { state: commitSnapshot(state, result.nextSnapshot, true), result };
}

export function moveMindMapNode(
  state: HistoryState,
  nodeId: string,
  x: number,
  y: number,
  recordUndo = false
): HistoryState {
  const node = state.snapshot.mindMapNodes[nodeId];
  if (!node) return state;
  return commitSnapshot(
    state,
    {
      ...state.snapshot,
      mindMapNodes: {
        ...state.snapshot.mindMapNodes,
        [nodeId]: { ...node, x, y },
      },
    },
    recordUndo
  );
}

export function toggleNodeCollapse(state: HistoryState, nodeId: string): HistoryState {
  const node = state.snapshot.mindMapNodes[nodeId];
  if (!node) return state;
  return commitSnapshot(
    state,
    {
      ...state.snapshot,
      mindMapNodes: {
        ...state.snapshot.mindMapNodes,
        [nodeId]: { ...node, collapsed: !node.collapsed },
      },
    },
    true
  );
}

export function expandAncestorsForNode(state: HistoryState, nodeId: string): HistoryState {
  const ancestors = getAncestorIds(state.snapshot, nodeId);
  if (ancestors.length === 0) return state;
  let changed = false;
  const nextNodes = { ...state.snapshot.mindMapNodes };
  for (const aid of ancestors) {
    const anc = nextNodes[aid];
    if (anc && anc.collapsed) {
      nextNodes[aid] = { ...anc, collapsed: false };
      changed = true;
    }
  }
  if (!changed) return state;
  return commitSnapshot(state, { ...state.snapshot, mindMapNodes: nextNodes }, false);
}

export function applyAutoTidyLayout(
  state: HistoryState,
  showNotes: boolean,
  recordUndo = true
): HistoryState {
  const sizes = estimateSnapshotNodeSizes(state.snapshot, showNotes);
  const positions = computeForestLayoutWithSizes(state.snapshot, undefined, sizes);
  const nextNodes = { ...state.snapshot.mindMapNodes };
  for (const pos of positions) {
    const existing = nextNodes[pos.id];
    if (existing) {
      nextNodes[pos.id] = { ...existing, x: pos.x, y: pos.y };
    }
  }
  return commitSnapshot(state, { ...state.snapshot, mindMapNodes: nextNodes }, recordUndo);
}

export function addCardToMindMap(
  state: HistoryState,
  cardId: string,
  parentId: string | null = null
): { state: HistoryState; node: MindMapNode } {
  const card = state.snapshot.cards[cardId];
  if (!card) throw new Error(`CardNotFound:${cardId}`);
  const existing = Object.values(state.snapshot.mindMapNodes).find((n) => n.cardId === cardId);
  if (existing) return { state, node: existing };

  const sizes = estimateSnapshotNodeSizes(state.snapshot, true);
  const primaryAnchor = card.anchorId ? state.snapshot.anchors[card.anchorId] : undefined;
  const newSize = estimateNodeSize(
    card,
    primaryAnchor?.payload.kind === 'Region' || Boolean(card.detachedImageDataUrl),
    true
  );
  const pos = suggestChildPositionWithSizes(state.snapshot, parentId, undefined, sizes, newSize);
  const siblingCount = Object.values(state.snapshot.mindMapNodes).filter(
    (n) => n.parentId === parentId
  ).length;
  const node: MindMapNode = {
    id: makeId('nod'),
    cardId,
    parentId,
    x: pos.x,
    y: pos.y,
    collapsed: false,
    orderIndex: siblingCount,
  };
  return {
    state: commitSnapshot(
      state,
      {
        ...state.snapshot,
        mindMapNodes: { ...state.snapshot.mindMapNodes, [node.id]: node },
      },
      true
    ),
    node,
  };
}

/**
 * Removes a node from the MindMap forest while preserving the underlying Card and Anchor.
 */
export function removeMindMapNode(state: HistoryState, nodeId: string): HistoryState {
  const node = state.snapshot.mindMapNodes[nodeId];
  if (!node) return state;
  const nextNodes = { ...state.snapshot.mindMapNodes };
  delete nextNodes[nodeId];
  for (const child of Object.values(nextNodes)) {
    if (child.parentId === nodeId) {
      nextNodes[child.id] = { ...child, parentId: node.parentId };
    }
  }
  return commitSnapshot(state, { ...state.snapshot, mindMapNodes: nextNodes }, true);
}

/**
 * Permanently deletes a Card and cascades its MindMap nodes, CardLinks, and unreferenced Anchors.
 */
export function deleteCardPermanently(state: HistoryState, cardId: string): HistoryState {
  const card = state.snapshot.cards[cardId];
  if (!card) return state;

  const nextCards = { ...state.snapshot.cards };
  delete nextCards[cardId];

  const nextNodes = { ...state.snapshot.mindMapNodes };
  for (const node of Object.values(state.snapshot.mindMapNodes)) {
    if (node.cardId === cardId) {
      delete nextNodes[node.id];
      for (const child of Object.values(nextNodes)) {
        if (child.parentId === node.id) {
          nextNodes[child.id] = { ...child, parentId: node.parentId };
        }
      }
    }
  }

  const nextLinks: Record<string, CardLink> = {};
  for (const link of Object.values(state.snapshot.cardLinks)) {
    if (link.sourceId !== cardId && link.targetId !== cardId) {
      nextLinks[link.id] = link;
    }
  }

  const stillReferenced = new Set<string>();
  for (const c of Object.values(nextCards)) {
    for (const aid of cardAllAnchorIds(c)) stillReferenced.add(aid);
  }
  const nextAnchors = { ...state.snapshot.anchors };
  for (const aid of cardAllAnchorIds(card)) {
    if (!stillReferenced.has(aid)) {
      delete nextAnchors[aid];
    }
  }

  return commitSnapshot(
    state,
    {
      ...state.snapshot,
      cards: nextCards,
      mindMapNodes: nextNodes,
      cardLinks: nextLinks,
      anchors: nextAnchors,
    },
    true
  );
}

export function createCardLink(
  state: HistoryState,
  sourceId: string,
  targetId: string,
  label: string | null = null,
  nowMs = Date.now()
): { state: HistoryState; link: CardLink } {
  if (sourceId === targetId) throw new Error('SelfLinkNotAllowed');
  if (!state.snapshot.cards[sourceId]) throw new Error(`CardNotFound:${sourceId}`);
  if (!state.snapshot.cards[targetId]) throw new Error(`CardNotFound:${targetId}`);
  const duplicate = Object.values(state.snapshot.cardLinks).some(
    (l) => l.sourceId === sourceId && l.targetId === targetId
  );
  if (duplicate) throw new Error('DuplicateLink');

  const link: CardLink = {
    id: makeId('lnk'),
    sourceId,
    targetId,
    label: label?.trim() || null,
    createdAtMs: nowMs,
  };
  return {
    state: commitSnapshot(
      state,
      {
        ...state.snapshot,
        cardLinks: { ...state.snapshot.cardLinks, [link.id]: link },
      },
      true
    ),
    link,
  };
}

export function removeCardLink(state: HistoryState, linkId: string): HistoryState {
  if (!state.snapshot.cardLinks[linkId]) return state;
  const nextLinks = { ...state.snapshot.cardLinks };
  delete nextLinks[linkId];
  return commitSnapshot(state, { ...state.snapshot, cardLinks: nextLinks }, true);
}

export function fuzzyMatchScore(query: string, target: string): number {
  const q = query.trim().toLowerCase();
  if (!q) return 1;
  const t = target.toLowerCase();
  if (t.includes(q)) return 100 - t.indexOf(q) * 0.2;
  let qi = 0;
  let score = 0;
  for (let ti = 0; ti < t.length && qi < q.length; ti++) {
    if (t[ti] === q[qi]) {
      qi += 1;
      score += 10;
    }
  }
  return qi === q.length ? score : 0;
}
