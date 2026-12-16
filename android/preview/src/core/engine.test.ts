import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {
  BoundedImageLruCache,
  PDF_LRU_CACHE_MAX_BYTES,
  SerializedRenderQueue,
  computeSafePdfRenderDimensions,
  validatePdfBytes,
} from './pdfRenderer';
import {
  applyAutoTidyLayout,
  batchMoveMindMapNodes,
  createCardLink,
  createInitialHistory,
  createRegionExcerpt,
  createTextExcerpt,
  deleteCardPermanently,
  deleteDocument,
  detachMindMapNode,
  fuzzyMatchScore,
  getCardsBoundToDocument,
  groupMindMapNodes,
  indentMindMapNode,
  moveMindMapNodeRelation,
  moveMindMapSiblingStep,
  outdentMindMapNode,
  redoHistory,
  removeMindMapNode,
  reparentMindMapNode,
  toggleNodeCollapse,
  undoHistory,
  updateCard,
  updateRegionAnchor,
} from './engine';
import { collectSubtreeNodeIds, orderedSiblings } from './mindmapRelations';
import {
  buildVersionedBlobHash,
  computeMinNormalizedSize,
  hitTestRegionBox,
  moveRegionRect,
  resizeRegionRect,
} from './regionGeometry';
import {
  aabbsOverlap,
  buildLinkIndex,
  computeForestLayoutWithSizes,
  estimateNodeSize,
} from './layout';
import { createSeedWorkspace } from './seedData';
import { DEFAULT_LAYOUT_CONFIG, cardResolvableSourceAnchor } from './types';
import { clampNormRect, computeCropViewportTransform } from './regionCrop';
import { buildDocumentFromText } from './documentImport';
import {
  CARD_DRAG_FEEDBACK_DELAY_MS,
  CARD_DRAG_HOLD_TIMEOUT_MS,
  CardHoldDragStateMachine,
  computeBacklinkWorldQuad,
  computeCardHoldChargeProgress,
  computeTreeEdgeWorldCubic,
  effectiveNodePosition,
  isEdgeIncidentToNode,
} from './cardHoldDrag';
import {
  MINDMAP_MAX_ZOOM,
  MINDMAP_MIN_ZOOM,
  applyCentroidZoomAndPan,
  clampSplitRatio,
  computeFitToViewCamera,
  computeVisibleWorldRect,
  intersectsWorldViewport,
  isLargeScreenDesktopLayout,
  nodeFilterAlpha,
  safeCentroidDelta,
  screenToWorld,
  shouldSuspendPdfRerender,
  stepInertialFling,
  worldToScreen,
} from './mindmapCamera';

test('computeForestLayoutWithSizes guarantees zero pairwise AABB overlap for mixed cards', () => {
  const snapshot = createSeedWorkspace();
  const sizes: Record<string, { width: number; height: number }> = {};
  for (const node of Object.values(snapshot.mindMapNodes)) {
    const card = snapshot.cards[node.cardId];
    const anc = card?.anchorId ? snapshot.anchors[card.anchorId] : undefined;
    sizes[node.id] = estimateNodeSize(card, anc?.payload.kind === 'Region', true);
  }

  const positions = computeForestLayoutWithSizes(snapshot, DEFAULT_LAYOUT_CONFIG, sizes);
  assert.equal(positions.length, Object.keys(snapshot.mindMapNodes).length);

  for (let i = 0; i < positions.length; i++) {
    for (let j = i + 1; j < positions.length; j++) {
      const a = positions[i];
      const b = positions[j];
      assert.equal(
        aabbsOverlap(a.x, a.y, sizes[a.id], b.x, b.y, sizes[b.id]),
        false,
        `Overlap detected between ${a.id} and ${b.id}`
      );
    }
  }
});

test('reparentMindMapNode rejects ancestor cycles with CycleDetected', () => {
  const state = createInitialHistory(createSeedWorkspace());
  // nod-1 -> nod-2 -> nod-4; reparenting nod-1 under nod-4 would create a cycle.
  assert.throws(() => reparentMindMapNode(state, 'nod-1', 'nod-4'), /CycleDetected/);
  // Reparenting nod-5 under nod-3 is valid.
  const updated = reparentMindMapNode(state, 'nod-5', 'nod-3');
  assert.equal(updated.snapshot.mindMapNodes['nod-5'].parentId, 'nod-3');
});

test('createTextExcerpt and createRegionExcerpt assign sequential #N labels and support Undo/Redo', () => {
  let state = createInitialHistory(createSeedWorkspace());
  const startSeq = state.snapshot.nextCardSeqNo;

  const textRes = createTextExcerpt(state, {
    docId: 'doc-spatial-graph',
    pageIdx: 0,
    normRect: { x: 0.1, y: 0.2, width: 0.7, height: 0.1 },
    style: 'Highlight',
    color: 'Green',
    excerptText: 'Unit test excerpt text',
    parentNodeId: 'nod-1',
  });
  state = textRes.state;
  assert.equal(textRes.card.seqNo, startSeq);
  assert.ok(textRes.node);
  assert.equal(state.snapshot.nextCardSeqNo, startSeq + 1);

  const regionRes = createRegionExcerpt(state, {
    docId: 'doc-spatial-graph',
    pageIdx: 0,
    normRect: { x: 0.2, y: 0.5, width: 0.4, height: 0.2 },
    color: 'Blue',
    caption: 'Diagram crop',
    parentNodeId: textRes.node!.id,
  });
  state = regionRes.state;
  assert.equal(regionRes.card.seqNo, startSeq + 1);
  assert.equal(regionRes.anchor.payload.kind, 'Region');

  state = undoHistory(state);
  assert.equal(state.snapshot.cards[regionRes.card.id], undefined);
  state = redoHistory(state);
  assert.ok(state.snapshot.cards[regionRes.card.id]);
});

test('bidirectional links enforce uniqueness, reject self-links, and index O(1) outgoing/incoming', () => {
  let state = createInitialHistory(createSeedWorkspace());
  assert.throws(() => createCardLink(state, 'crd-1', 'crd-1'), /SelfLinkNotAllowed/);
  assert.throws(() => createCardLink(state, 'crd-5', 'crd-1'), /DuplicateLink/);

  const res = createCardLink(state, 'crd-1', 'crd-3', '衍生算法');
  state = res.state;
  const idx = buildLinkIndex(state.snapshot.cardLinks);
  assert.ok(idx.outgoing['crd-1'].some((l) => l.targetId === 'crd-3'));
  assert.ok(idx.incoming['crd-3'].some((l) => l.sourceId === 'crd-1'));
});

test('removeMindMapNode keeps card/anchor while deleteCardPermanently cascades cleanly', () => {
  const initial = createInitialHistory(createSeedWorkspace());

  const removedOnlyNode = removeMindMapNode(initial, 'nod-4');
  assert.equal(removedOnlyNode.snapshot.mindMapNodes['nod-4'], undefined);
  assert.ok(removedOnlyNode.snapshot.cards['crd-4']);
  assert.ok(removedOnlyNode.snapshot.anchors['anc-4']);

  const deletedCard = deleteCardPermanently(initial, 'crd-4');
  assert.equal(deletedCard.snapshot.cards['crd-4'], undefined);
  assert.equal(deletedCard.snapshot.mindMapNodes['nod-4'], undefined);
  assert.equal(deletedCard.snapshot.anchors['anc-4'], undefined);
  assert.equal(
    Object.values(deletedCard.snapshot.cardLinks).some(
      (l) => l.sourceId === 'crd-4' || l.targetId === 'crd-4'
    ),
    false
  );
});

test('updateCard syncs color to bound anchor and applyAutoTidyLayout produces valid positions', () => {
  let state = createInitialHistory(createSeedWorkspace());
  state = updateCard(state, 'crd-1', { color: 'Pink', noteMarkdown: 'Updated note' });
  assert.equal(state.snapshot.anchors['anc-1'].payload.color, 'Pink');

  state = applyAutoTidyLayout(state, true);
  assert.ok(Number.isFinite(state.snapshot.mindMapNodes['nod-1'].x));
  assert.ok(fuzzyMatchScore('锚点', '归一化坐标锚点') > 0);
  assert.equal(fuzzyMatchScore('不存在的词', '归一化坐标锚点'), 0);
});

test('computeCropViewportTransform preserves exact normalized crop geometry without distortion', () => {
  const clamped = clampNormRect({ x: -0.2, y: 0.9, width: 1.5, height: 0.4 });
  assert.equal(clamped.x, 0);
  assert.equal(clamped.width, 1);
  assert.ok(clamped.y + clamped.height <= 1.0001);

  const tx = computeCropViewportTransform({
    normRect: { x: 0.1, y: 0.25, width: 0.8, height: 0.2 },
    pageWidth: 640,
    pageHeight: 800,
    maxWidth: 200,
    maxHeight: 148,
  });
  // Crop is 512x160 -> scales by 200/512 = 0.390625 -> box 200x63
  assert.equal(tx.boxWidth, 200);
  assert.ok(tx.boxHeight >= 62 && tx.boxHeight <= 63);
  assert.ok(Math.abs(tx.translateX - -(0.1 * 640 * tx.scale)) < 0.01);
  assert.ok(Math.abs(tx.translateY - -(0.25 * 800 * tx.scale)) < 0.01);

  // Tall narrow crop should clamp cleanly to maxHeight
  const tallTx = computeCropViewportTransform({
    normRect: { x: 0.2, y: 0.1, width: 0.2, height: 0.8 },
    pageWidth: 640,
    pageHeight: 800,
    maxWidth: 200,
    maxHeight: 140,
  });
  assert.equal(tallTx.boxHeight, 140);
  assert.ok(tallTx.boxWidth <= 200);
});

test('createRegionExcerpt persists captured cropImageDataUrl and pageAspectRatio', () => {
  const initial = createInitialHistory(createSeedWorkspace());
  const sampleDataUrl = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=';
  const res = createRegionExcerpt(initial, {
    docId: 'doc-spatial-graph',
    pageIdx: 1,
    normRect: { x: 0.08, y: 0.2, width: 0.8, height: 0.25 },
    color: 'Green',
    previewLabel: '2. Deterministic Non-Overlapping',
    cropImageDataUrl: sampleDataUrl,
    pageAspectRatio: 1.25,
    caption: '',
    parentNodeId: 'nod-1',
  });
  assert.equal(res.anchor.payload.kind, 'Region');
  if (res.anchor.payload.kind === 'Region') {
    assert.equal(res.anchor.payload.cropImageDataUrl, sampleDataUrl);
    assert.equal(res.anchor.payload.pageAspectRatio, 1.25);
  }
  assert.equal(res.card.excerptText, '');
});

test('deleteDocument with keepCards: true preserves cards, detaches anchors (no jump-back), preserves screenshots, and supports Undo', () => {
  let state = createInitialHistory(createSeedWorkspace());
  const sampleDataUrl = 'data:image/png;base64,AAAA';
  const reg = createRegionExcerpt(state, {
    docId: 'doc-android-arch',
    pageIdx: 0,
    normRect: { x: 0.1, y: 0.1, width: 0.5, height: 0.2 },
    color: 'Pink',
    previewLabel: 'Android Screenshot',
    cropImageDataUrl: sampleDataUrl,
    caption: '',
    parentNodeId: 'nod-5',
  });
  state = reg.state;

  const boundBefore = getCardsBoundToDocument(state.snapshot, 'doc-android-arch');
  assert.equal(boundBefore.length, 2); // crd-5 + new region card

  const del = deleteDocument(state, 'doc-android-arch', { keepCards: true });
  state = del.state;

  assert.equal(state.snapshot.documents['doc-android-arch'], undefined);
  assert.equal(state.snapshot.anchors['anc-5'], undefined);
  assert.equal(del.removedCardIds.length, 0);
  assert.equal(del.affectedCardIds.length, 2);

  // crd-5 and its MindMapNode and bidirectional link remain, but jump-back anchor is detached!
  const retained5 = state.snapshot.cards['crd-5'];
  assert.ok(retained5);
  assert.equal(retained5.anchorId, null);
  assert.deepEqual(retained5.extraAnchorIds, []);
  assert.equal(cardResolvableSourceAnchor(state.snapshot, retained5), undefined);
  assert.ok(state.snapshot.mindMapNodes['nod-5']);
  assert.ok(state.snapshot.cardLinks['lnk-1']);

  // Region screenshot card retains its bitmap even after source document & anchor are removed
  const retainedRegion = state.snapshot.cards[reg.card.id];
  assert.ok(retainedRegion);
  assert.equal(retainedRegion.anchorId, null);
  assert.equal(retainedRegion.detachedImageDataUrl, sampleDataUrl);
  assert.equal(cardResolvableSourceAnchor(state.snapshot, retainedRegion), undefined);

  // Undo restores document and source jump-back anchor
  state = undoHistory(state);
  assert.ok(state.snapshot.documents['doc-android-arch']);
  assert.ok(cardResolvableSourceAnchor(state.snapshot, state.snapshot.cards['crd-5']));
});

test('deleteDocument with keepCards: false cascades deletion of bound cards, nodes, and links while keeping other documents intact', () => {
  let state = createInitialHistory(createSeedWorkspace());
  const del = deleteDocument(state, 'doc-android-arch', { keepCards: false });
  state = del.state;

  assert.equal(state.snapshot.documents['doc-android-arch'], undefined);
  assert.equal(state.snapshot.anchors['anc-5'], undefined);
  assert.equal(state.snapshot.cards['crd-5'], undefined);
  assert.equal(state.snapshot.mindMapNodes['nod-5'], undefined);
  assert.equal(state.snapshot.cardLinks['lnk-1'], undefined);

  // Other document's cards and links remain untouched
  assert.ok(state.snapshot.documents['doc-spatial-graph']);
  assert.ok(state.snapshot.cards['crd-1']);
  assert.ok(state.snapshot.cardLinks['lnk-2']);

  // Undo restores everything
  state = undoHistory(state);
  assert.ok(state.snapshot.documents['doc-android-arch']);
  assert.ok(state.snapshot.cards['crd-5']);
  assert.ok(state.snapshot.cardLinks['lnk-1']);
});

test('buildDocumentFromText splits Markdown into headings and paginated passages', () => {
  const doc = buildDocumentFromText({
    id: 'doc-md-test',
    fileName: 'notes.md',
    format: 'Markdown',
    fileSizeBytes: 512,
    rawText: '# Title\n\nParagraph 1\n\nParagraph 2\n\nParagraph 3\n\nParagraph 4\n\n## Page 2 Heading\n\nParagraph 6',
    nowMs: 12345,
  });
  assert.equal(doc.title, 'notes');
  assert.equal(doc.pageCount, 2);
  assert.equal(doc.pages[0].passages[0].heading, true);
  assert.equal(doc.pages[0].passages[0].text, 'Title');
  assert.equal(doc.pages[1].passages[0].heading, true);
  assert.equal(doc.pages[1].passages[0].text, 'Page 2 Heading');
});

test('createRegionExcerpt places newly cropped child card without overlapping existing region cards', () => {
  const initial = createInitialHistory(createSeedWorkspace());
  const res = createRegionExcerpt(initial, {
    docId: 'doc-spatial-graph',
    pageIdx: 0,
    normRect: { x: 0.12, y: 0.18, width: 0.6, height: 0.18 },
    color: 'Blue',
    previewLabel: 'Active reading workflows',
    parentNodeId: 'nod-1',
  });
  const snap = res.state.snapshot;
  const nodes = Object.values(snap.mindMapNodes);
  for (let i = 0; i < nodes.length; i++) {
    for (let j = i + 1; j < nodes.length; j++) {
      const a = nodes[i];
      const b = nodes[j];
      const cardA = snap.cards[a.cardId];
      const cardB = snap.cards[b.cardId];
      const sizeA = estimateNodeSize(
        cardA,
        Boolean(cardA?.anchorId && snap.anchors[cardA.anchorId]?.payload.kind === 'Region'),
        true
      );
      const sizeB = estimateNodeSize(
        cardB,
        Boolean(cardB?.anchorId && snap.anchors[cardB.anchorId]?.payload.kind === 'Region'),
        true
      );
      assert.equal(
        aabbsOverlap(a.x, a.y, sizeA, b.x, b.y, sizeB),
        false,
        `Nodes ${a.id} and ${b.id} must not overlap after region excerpt creation`
      );
    }
  }
});

test('hitTestRegionBox enforces strict Z-Order: corner handle (>=48px) > body > scroll', () => {
  const rect = { x: 0.2, y: 0.2, width: 0.4, height: 0.3 };
  // Near TopLeft corner inside body -> TopLeft corner handle MUST win
  assert.equal(
    hitTestRegionBox({
      touchXPx: 215,
      touchYPx: 215,
      selectedRect: rect,
      pageWidthPx: 1000,
      pageHeightPx: 1000,
      handleHitRadiusPx: 24,
    }),
    'TopLeft'
  );
  // Slightly outside BottomRight corner inside 48px invisible hit zone -> BottomRight wins
  assert.equal(
    hitTestRegionBox({
      touchXPx: 620,
      touchYPx: 520,
      selectedRect: rect,
      pageWidthPx: 1000,
      pageHeightPx: 1000,
      handleHitRadiusPx: 24,
    }),
    'BottomRight'
  );
  // Interior away from corners -> Body wins
  assert.equal(
    hitTestRegionBox({
      touchXPx: 400,
      touchYPx: 350,
      selectedRect: rect,
      pageWidthPx: 1000,
      pageHeightPx: 1000,
      handleHitRadiusPx: 24,
    }),
    'Body'
  );
  // Outside box -> None (scroll passthrough)
  assert.equal(
    hitTestRegionBox({
      touchXPx: 50,
      touchYPx: 50,
      selectedRect: rect,
      pageWidthPx: 1000,
      pageHeightPx: 1000,
      handleHitRadiusPx: 24,
    }),
    'None'
  );
});

test('moveRegionRect and resizeRegionRect strictly clamp within [0, 1] and preserve >= 24px min size', () => {
  const initial = { x: 0.2, y: 0.25, width: 0.3, height: 0.2 };
  const movedFar = moveRegionRect(initial, 10, 10);
  assert.ok(Math.abs(movedFar.x - 0.7) < 1e-6);
  assert.ok(Math.abs(movedFar.y - 0.8) < 1e-6);
  assert.ok(Math.abs(movedFar.width - 0.3) < 1e-6);
  assert.ok(Math.abs(movedFar.height - 0.2) < 1e-6);

  const { minNormWidth, minNormHeight } = computeMinNormalizedSize(480, 640, 24);
  const shrunk = resizeRegionRect(initial, 'BottomRight', -5, -5, minNormWidth, minNormHeight);
  assert.ok(shrunk.width >= minNormWidth - 1e-6);
  assert.ok(shrunk.height >= minNormHeight - 1e-6);
  assert.ok(shrunk.x >= 0 && shrunk.y >= 0);
  assert.ok(shrunk.x + shrunk.width <= 1 + 1e-6);
  assert.ok(shrunk.y + shrunk.height <= 1 + 1e-6);
});

test('updateRegionAnchor assigns versioned imageBlobHash and resolves local MindMap overlap when taller', () => {
  const initial = createInitialHistory(createSeedWorkspace());
  const beforeNod3Y = initial.snapshot.mindMapNodes['nod-3'].y;
  // Make anc-2 (nod-2, right above nod-3) very tall and narrow so its preview height grows substantially
  const updated = updateRegionAnchor(initial, {
    anchorId: 'anc-2',
    normRect: { x: 0.1, y: 0.1, width: 0.25, height: 0.65 },
    rev: 7,
    showNotes: true,
  });

  assert.equal(updated.anchor.payload.kind, 'Region');
  if (updated.anchor.payload.kind === 'Region') {
    assert.equal(updated.anchor.payload.imageBlobHash, buildVersionedBlobHash('crd-2', 7));
    assert.equal(updated.anchor.payload.normRect.height, 0.65);
  }
  // Verify nod-2 and nod-3 do not overlap after incremental reflow
  const snap = updated.state.snapshot;
  const n2 = snap.mindMapNodes['nod-2'];
  const n3 = snap.mindMapNodes['nod-3'];
  const anc2 = snap.anchors['anc-2'];
  const anc3 = snap.anchors['anc-3'];
  const s2 = estimateNodeSize(
    snap.cards['crd-2'],
    true,
    true,
    anc2.payload.kind === 'Region' ? anc2.payload.normRect : undefined
  );
  const s3 = estimateNodeSize(
    snap.cards['crd-3'],
    true,
    true,
    anc3.payload.kind === 'Region' ? anc3.payload.normRect : undefined
  );
  assert.equal(aabbsOverlap(n2.x, n2.y, s2, n3.x, n3.y, s3), false);
  assert.ok(n3.y >= beforeNod3Y, 'Sibling below taller card must stay at or move below original Y');
});

test('applyCentroidZoomAndPan keeps world point fixed at centroid and clamps 0.15x-4.0x', () => {
  const initial = { panX: 110, panY: -40, zoom: 1.0 };
  const cx = 420;
  const cy = 280;
  const worldBefore = screenToWorld(cx, cy, initial);
  const zoomed = applyCentroidZoomAndPan(initial, cx, cy, 2.2, 0, 0);
  const screenAfter = worldToScreen(worldBefore.x, worldBefore.y, zoomed);
  assert.ok(Math.abs(zoomed.zoom - 2.2) < 1e-6);
  assert.ok(Math.abs(screenAfter.x - cx) < 1e-4);
  assert.ok(Math.abs(screenAfter.y - cy) < 1e-4);

  assert.equal(applyCentroidZoomAndPan(initial, cx, cy, 0.01).zoom, MINDMAP_MIN_ZOOM);
  assert.equal(applyCentroidZoomAndPan(initial, cx, cy, 99).zoom, MINDMAP_MAX_ZOOM);

  // Two fingers -> one finger transition must suppress centroid jump
  const suppressed = safeCentroidDelta(400, 300, 180, 490, true);
  assert.deepEqual(suppressed, { dx: 0, dy: 0 });
  const normal = safeCentroidDelta(400, 300, 412, 290, false);
  assert.deepEqual(normal, { dx: 12, dy: -10 });
});

test('stepInertialFling decays velocity smoothly until below stop threshold', () => {
  let vx = 1400;
  let vy = -600;
  let totalX = 0;
  let steps = 0;
  let done = false;
  while (!done && steps < 300) {
    const res = stepInertialFling(vx, vy, 1 / 60);
    totalX += res.dx;
    vx = res.nextVx;
    vy = res.nextVy;
    done = res.done;
    steps += 1;
  }
  assert.equal(done, true);
  assert.ok(totalX > 150, 'Fling should glide meaningfully before stopping');
  assert.equal(vx, 0);
  assert.equal(vy, 0);
});

test('computeVisibleWorldRect and frustum culling filter offscreen nodes accurately', () => {
  const cam = { panX: 0, panY: 0, zoom: 1 };
  const visible = computeVisibleWorldRect(cam, 800, 600, 100);
  assert.equal(intersectsWorldViewport(100, 100, 240, 140, visible), true);
  assert.equal(intersectsWorldViewport(860, 200, 240, 140, visible), true);
  assert.equal(intersectsWorldViewport(1400, 200, 240, 140, visible), false);

  const fit = computeFitToViewCamera({ left: 0, top: 0, right: 600, bottom: 400 }, 1000, 800);
  const center = worldToScreen(300, 200, fit);
  assert.ok(Math.abs(center.x - 500) < 0.5);
  assert.ok(Math.abs(center.y - 400) < 0.5);
});

test('desktop split layout rules enforce 720px breakpoint, 25%-75% clamp, PDF freeze, and 20% tag dimming', () => {
  assert.equal(isLargeScreenDesktopLayout(719), false);
  assert.equal(isLargeScreenDesktopLayout(720), true);
  assert.equal(clampSplitRatio(0.1), 0.25);
  assert.equal(clampSplitRatio(0.9), 0.75);
  assert.equal(shouldSuspendPdfRerender(true, false), true);
  assert.equal(shouldSuspendPdfRerender(false, true), true);
  assert.equal(shouldSuspendPdfRerender(false, false), false);

  const seed = createSeedWorkspace();
  const card = seed.cards['crd-1'];
  assert.equal(nodeFilterAlpha(card, null), 1);
  assert.equal(nodeFilterAlpha(card, card.tags[0]), 1);
  assert.equal(nodeFilterAlpha(card, 'non-matching-tag'), 0.2);
});

test('moveMindMapNodeRelation reorders siblings and restores exact order on Undo', () => {
  const initial = createInitialHistory(createSeedWorkspace());
  // nod-2 and nod-3 are children of nod-1 in seed workspace
  const beforeOrder = orderedSiblings(initial.snapshot.mindMapNodes, 'nod-1').map((n) => n.id);
  assert.deepEqual(beforeOrder, ['nod-2', 'nod-3']);

  const moved = moveMindMapSiblingStep(initial, 'nod-3', -1);
  assert.ok(moved.result);
  assert.deepEqual(
    orderedSiblings(moved.state.snapshot.mindMapNodes, 'nod-1').map((n) => n.id),
    ['nod-3', 'nod-2']
  );
  assert.equal(moved.state.snapshot.mindMapNodes['nod-3'].orderIndex, 0);
  assert.equal(moved.state.snapshot.mindMapNodes['nod-2'].orderIndex, 1);

  const undone = undoHistory(moved.state);
  assert.deepEqual(
    orderedSiblings(undone.snapshot.mindMapNodes, 'nod-1').map((n) => n.id),
    ['nod-2', 'nod-3']
  );
});

test('moveMindMapNodeRelation rejects self, child, and grandchild cycles via DAG check', () => {
  // Seed tree: nod-1 -> nod-2 -> nod-4
  const initial = createInitialHistory(createSeedWorkspace());
  const subtree = collectSubtreeNodeIds(initial.snapshot.mindMapNodes, ['nod-1']);
  assert.equal(subtree.has('nod-1'), true);
  assert.equal(subtree.has('nod-2'), true);
  assert.equal(subtree.has('nod-4'), true);

  for (const target of ['nod-1', 'nod-2', 'nod-4']) {
    assert.throws(() => moveMindMapNodeRelation(initial, 'nod-1', target, 0), /CycleDetected/);
  }
});

test('moveMindMapNodeRelation auto-expands collapsed target parent and Undo restores collapsed state', () => {
  const initial = createInitialHistory(createSeedWorkspace());
  // Collapse nod-3, then reparent nod-4 under nod-3
  const collapsedState = toggleNodeCollapse(initial, 'nod-3');
  assert.equal(collapsedState.snapshot.mindMapNodes['nod-3'].collapsed, true);

  const moved = moveMindMapNodeRelation(collapsedState, 'nod-4', 'nod-3', 0);
  assert.equal(moved.result.expandedParentId, 'nod-3');
  assert.equal(moved.state.snapshot.mindMapNodes['nod-3'].collapsed, false);
  assert.equal(moved.state.snapshot.mindMapNodes['nod-4'].parentId, 'nod-3');

  const undone = undoHistory(moved.state);
  assert.equal(undone.snapshot.mindMapNodes['nod-4'].parentId, 'nod-2');
  assert.equal(undone.snapshot.mindMapNodes['nod-3'].collapsed, true);
});

test('indent, outdent, and detach adjust hierarchy cleanly with atomic Undo', () => {
  const initial = createInitialHistory(createSeedWorkspace());
  // Indent nod-3 -> becomes child of preceding sibling nod-2
  const indented = indentMindMapNode(initial, 'nod-3');
  assert.ok(indented.result);
  assert.equal(indented.state.snapshot.mindMapNodes['nod-3'].parentId, 'nod-2');

  // Outdent nod-3 -> becomes sibling immediately following nod-2 under nod-1
  const outdented = outdentMindMapNode(indented.state, 'nod-3');
  assert.ok(outdented.result);
  assert.equal(outdented.state.snapshot.mindMapNodes['nod-3'].parentId, 'nod-1');

  // Detach nod-3 -> independent root node
  const detached = detachMindMapNode(outdented.state, 'nod-3');
  assert.equal(detached.state.snapshot.mindMapNodes['nod-3'].parentId, null);

  const undone = undoHistory(detached.state);
  assert.equal(undone.snapshot.mindMapNodes['nod-3'].parentId, 'nod-1');
});

test('groupMindMapNodes and batchMoveMindMapNodes update atomically and support single-step Undo', () => {
  const initial = createInitialHistory(createSeedWorkspace());
  const cardCountBefore = Object.keys(initial.snapshot.cards).length;

  const grouped = groupMindMapNodes(initial, ['nod-2', 'nod-3'], '核心分组');
  assert.ok(grouped.result?.createdGroupNode);
  const groupNodeId = grouped.result!.createdGroupNode!.id;
  assert.equal(Object.keys(grouped.state.snapshot.cards).length, cardCountBefore + 1);
  assert.equal(grouped.state.snapshot.mindMapNodes[groupNodeId].parentId, 'nod-1');
  assert.equal(grouped.state.snapshot.mindMapNodes['nod-2'].parentId, groupNodeId);
  assert.equal(grouped.state.snapshot.mindMapNodes['nod-3'].parentId, groupNodeId);

  const undoneGroup = undoHistory(grouped.state);
  assert.equal(Object.keys(undoneGroup.snapshot.cards).length, cardCountBefore);
  assert.equal(undoneGroup.snapshot.mindMapNodes[groupNodeId], undefined);
  assert.equal(undoneGroup.snapshot.mindMapNodes['nod-2'].parentId, 'nod-1');

  // Batch detach nod-2 and nod-3
  const batchDetached = batchMoveMindMapNodes(initial, ['nod-2', 'nod-3'], null);
  assert.ok(batchDetached.result);
  assert.equal(batchDetached.state.snapshot.mindMapNodes['nod-2'].parentId, null);
  assert.equal(batchDetached.state.snapshot.mindMapNodes['nod-3'].parentId, null);
});

test('CardHoldDragStateMachine: short tap within 500ms and touchSlop selects card silently', () => {
  const sm = new CardHoldDragStateMachine();
  assert.equal(CARD_DRAG_HOLD_TIMEOUT_MS, 500);
  assert.equal(CARD_DRAG_FEEDBACK_DELAY_MS, 200);

  sm.onPrimaryDown('nod-1', 1, 100, 100, 320, 180, 0);
  const moveEff = sm.onPointerMove(1, 104, 103, 180, 1, 11);
  assert.equal(moveEff.kind, 'holdingProgress');
  if (moveEff.kind === 'holdingProgress') {
    assert.equal(moveEff.progress, 0);
  }

  const upEff = sm.onPointerUp(1);
  assert.deepEqual(upEff, { kind: 'tapSelect', nodeId: 'nod-1' });
  assert.equal(sm.phase.kind, 'idle');
});

test('CardHoldDragStateMachine: swipe beyond touchSlop before 500ms hands off to canvas pan', () => {
  const sm = new CardHoldDragStateMachine();
  sm.onPrimaryDown('nod-1', 1, 100, 100, 320, 180, 0);

  const eff = sm.onPointerMove(1, 118, 102, 250, 1, 11);
  assert.deepEqual(eff, { kind: 'handOffToCanvasPan', nodeId: 'nod-1' });
  assert.equal(sm.phase.kind, 'cancelledToCanvas');

  // Timer passing 500ms must not activate drag after canvas handoff
  assert.deepEqual(sm.onTimerTick(750), { kind: 'none' });
  assert.deepEqual(sm.onPointerUp(1), { kind: 'none' });
  assert.equal(sm.phase.kind, 'idle');
});

test('CardHoldDragStateMachine: second finger before 500ms hands off to canvas pinch', () => {
  const sm = new CardHoldDragStateMachine();
  sm.onPrimaryDown('nod-2', 1, 200, 200, 400, 120, 0);
  sm.onTimerTick(300);

  const pinchEff = sm.onAdditionalPointerDown();
  assert.deepEqual(pinchEff, { kind: 'handOffToCanvasPinch', nodeId: 'nod-2' });
  assert.equal(sm.phase.kind, 'cancelledToCanvas');
  assert.deepEqual(sm.onTimerTick(800), { kind: 'none' });
  assert.deepEqual(sm.onPointerUp(1), { kind: 'none' });
});

test('CardHoldDragStateMachine: 500ms hold with micro-jitter activates drag and commits on PointerUp', () => {
  const sm = new CardHoldDragStateMachine();
  sm.onPrimaryDown('nod-3', 1, 150, 220, 500, 300, 1000);

  assert.equal(computeCardHoldChargeProgress(150), 0);
  assert.equal(computeCardHoldChargeProgress(200), 0);
  assert.ok(Math.abs(computeCardHoldChargeProgress(350) - 0.5) < 1e-4);
  assert.equal(computeCardHoldChargeProgress(500), 1);

  // Micro-jitter inside 11px slop must NOT cancel hold
  const jitter = sm.onPointerMove(1, 156, 225, 1450, 2, 11);
  assert.equal(jitter.kind, 'holdingProgress');
  assert.equal(sm.phase.kind, 'holding');

  // Reach 500ms -> drag activated
  const act = sm.onTimerTick(1500);
  assert.deepEqual(act, { kind: 'dragActivated', nodeId: 'nod-3', origWorldX: 500, origWorldY: 300 });
  assert.equal((sm.phase as { kind: string }).kind, 'dragging');

  // Drag +80px screen X, +40px screen Y at zoom 2 -> +40, +20 world delta
  const moved = sm.onPointerMove(1, 236, 265, 1550, 2, 11);
  assert.deepEqual(moved, {
    kind: 'dragMoved',
    nodeId: 'nod-3',
    dragWorldDx: 40,
    dragWorldDy: 20,
    currentWorldX: 540,
    currentWorldY: 320,
  });

  const commit = sm.onPointerUp(1);
  assert.deepEqual(commit, {
    kind: 'commitMove',
    nodeId: 'nod-3',
    finalWorldX: 540,
    finalWorldY: 320,
  });
  assert.equal(sm.phase.kind, 'idle');
});

test('CardHoldDragStateMachine: PointerCancel during active drag rolls back losslessly', () => {
  const sm = new CardHoldDragStateMachine();
  sm.onPrimaryDown('nod-4', 9, 50, 50, 120, 240, 0);
  assert.equal(sm.onTimerTick(500).kind, 'dragActivated');
  sm.onPointerMove(9, 190, 110, 600, 1, 11);

  const rollback = sm.onPointerCancel();
  assert.deepEqual(rollback, {
    kind: 'rollback',
    nodeId: 'nod-4',
    origWorldX: 120,
    origWorldY: 240,
  });
  assert.equal(sm.phase.kind, 'idle');
});

test('validatePdfBytes rejects empty and non-PDF payloads and accepts %PDF- headers', () => {
  const emptyRes = validatePdfBytes(new Uint8Array(0), 'empty.pdf');
  assert.equal(emptyRes.valid, false);
  assert.match(emptyRes.reason ?? '', /0 字节/);

  const htmlBytes = new TextEncoder().encode('<html><body>Not a PDF</body></html>');
  const htmlRes = validatePdfBytes(htmlBytes, 'fake.pdf');
  assert.equal(htmlRes.valid, false);
  assert.match(htmlRes.reason ?? '', /%PDF-/);

  const validPdf = new TextEncoder().encode('%PDF-1.7\n1 0 obj\n<<>>\nendobj\n');
  assert.equal(validatePdfBytes(validPdf, 'real.pdf').valid, true);

  // Leading junk bytes within first 1024 bytes are allowed per PDF spec
  const padded = new Uint8Array(32);
  padded.set(new TextEncoder().encode('%PDF-1.4'), 12);
  assert.equal(validatePdfBytes(padded, 'padded.pdf').valid, true);
});

test('BoundedImageLruCache enforces byte budget and evicts least-recently-used pages', () => {
  assert.equal(PDF_LRU_CACHE_MAX_BYTES, 128 * 1024 * 1024);
  const cache = new BoundedImageLruCache<string>(1000);

  const mk = (id: string, bytes: number) => ({
    dataUrl: `data:image/png;base64,${id}`,
    widthPx: 10,
    heightPx: 10,
    estimatedBytes: bytes,
    durationMs: 4,
  });

  cache.set('doc:0', mk('p0', 400));
  cache.set('doc:1', mk('p1', 400));
  assert.equal(cache.currentBytes, 800);
  // Touch doc:0 so doc:1 becomes LRU
  assert.ok(cache.get('doc:0'));

  cache.set('doc:2', mk('p2', 400));
  assert.equal(cache.get('doc:1'), undefined);
  assert.ok(cache.get('doc:0'));
  assert.ok(cache.get('doc:2'));
  assert.equal(cache.currentBytes, 800);

  const removed = cache.deleteByPredicate((k) => k.startsWith('doc:'));
  assert.equal(removed, 2);
  assert.equal(cache.currentBytes, 0);
});

test('SerializedRenderQueue enforces strict mutual exclusion for concurrent page renders', async () => {
  const queue = new SerializedRenderQueue();
  let active = 0;
  let maxConcurrent = 0;
  const order: number[] = [];

  await Promise.all(
    [0, 1, 2, 3].map((pageIdx) =>
      queue.run(async () => {
        active += 1;
        maxConcurrent = Math.max(maxConcurrent, active);
        await new Promise((r) => setTimeout(r, 5));
        order.push(pageIdx);
        active -= 1;
      })
    )
  );

  assert.equal(maxConcurrent, 1);
  assert.deepEqual(order, [0, 1, 2, 3]);
});

test('computeSafePdfRenderDimensions preserves aspect ratio within 2048x3072 cap', () => {
  const normal = computeSafePdfRenderDimensions(612, 792, 640, 2);
  assert.equal(normal.widthPx, 1280);
  assert.ok(Math.abs(normal.heightPx / normal.widthPx - 792 / 612) < 0.01);

  const tall = computeSafePdfRenderDimensions(500, 2000, 1000, 2);
  assert.ok(tall.widthPx <= 2048);
  assert.ok(tall.heightPx <= 3072);
  assert.ok(Math.abs(tall.heightPx / tall.widthPx - 4) < 0.02);
});

test('documentImport.ts contains zero hardcoded PDF placeholder mock strings', () => {
  const srcPath = path.resolve(process.cwd(), 'android/preview/src/core/documentImport.ts');
  const source = fs.readFileSync(srcPath, 'utf8');
  assert.equal(source.includes('已导入 PDF 文档'), false);
  assert.equal(source.includes('共检测到'), false);
  assert.equal(source.includes('Android 原生端将通过系统 PdfRenderer'), false);
});

test('MindMap drag edge sync: incident tree & backlink endpoints match dragged card at 0.5x, 1.0x, and 2.0x zooms', () => {
  const zooms = [0.5, 1.0, 2.0];
  const parent = { id: 'nod-1', x: 40, y: 120, w: 240, h: 96 };
  const dragged = { id: 'nod-2', x: 360, y: 200, w: 260, h: 120 };
  const child = { id: 'nod-4', x: 700, y: 340, w: 240, h: 96 };
  const peer = { id: 'nod-3', x: 180, y: 500, w: 220, h: 88 };

  const screenDragDx = 120;
  const screenDragDy = -64;

  for (const zoom of zooms) {
    const camera = { panX: 72, panY: -28, zoom };
    const sm = new CardHoldDragStateMachine();
    sm.onPrimaryDown(dragged.id, 1, 200, 300, dragged.x, dragged.y, 0);
    assert.equal(sm.onTimerTick(CARD_DRAG_HOLD_TIMEOUT_MS).kind, 'dragActivated');

    const moved = sm.onPointerMove(1, 200 + screenDragDx, 300 + screenDragDy, 600, zoom, 11);
    assert.equal(moved.kind, 'dragMoved');
    if (moved.kind !== 'dragMoved') continue;

    assert.ok(Math.abs(moved.dragWorldDx - screenDragDx / zoom) < 1e-6);
    assert.ok(Math.abs(moved.dragWorldDy - screenDragDy / zoom) < 1e-6);

    const effParent = effectiveNodePosition(parent.id, parent.x, parent.y, dragged.id, moved.dragWorldDx, moved.dragWorldDy);
    const effDragged = effectiveNodePosition(dragged.id, dragged.x, dragged.y, dragged.id, moved.dragWorldDx, moved.dragWorldDy);
    const effChild = effectiveNodePosition(child.id, child.x, child.y, dragged.id, moved.dragWorldDx, moved.dragWorldDy);
    const effPeer = effectiveNodePosition(peer.id, peer.x, peer.y, dragged.id, moved.dragWorldDx, moved.dragWorldDy);

    // Parent -> dragged edge
    const parentCubic = computeTreeEdgeWorldCubic(effParent, parent.w, parent.h, effDragged, dragged.h);
    const edgeEndScreen = worldToScreen(parentCubic.endX, parentCubic.endY, camera);
    const cardLeftScreen = worldToScreen(effDragged.x, effDragged.y + dragged.h * 0.5, camera);
    assert.ok(Math.abs(edgeEndScreen.x - cardLeftScreen.x) < 1e-4);
    assert.ok(Math.abs(edgeEndScreen.y - cardLeftScreen.y) < 1e-4);

    // Dragged -> child edge
    const childCubic = computeTreeEdgeWorldCubic(effDragged, dragged.w, dragged.h, effChild, child.h);
    const edgeStartScreen = worldToScreen(childCubic.startX, childCubic.startY, camera);
    const cardRightScreen = worldToScreen(effDragged.x + dragged.w, effDragged.y + dragged.h * 0.5, camera);
    assert.ok(Math.abs(edgeStartScreen.x - cardRightScreen.x) < 1e-4);
    assert.ok(Math.abs(edgeStartScreen.y - cardRightScreen.y) < 1e-4);

    // Outgoing & incoming backlinks
    const outQuad = computeBacklinkWorldQuad(effDragged, dragged.w, dragged.h, effPeer, peer.w, peer.h);
    const inQuad = computeBacklinkWorldQuad(effPeer, peer.w, peer.h, effDragged, dragged.w, dragged.h);
    const cardCenterScreen = worldToScreen(effDragged.x + dragged.w * 0.5, effDragged.y + dragged.h * 0.5, camera);
    const outStartScreen = worldToScreen(outQuad.startX, outQuad.startY, camera);
    const inEndScreen = worldToScreen(inQuad.endX, inQuad.endY, camera);
    assert.ok(Math.abs(outStartScreen.x - cardCenterScreen.x) < 1e-4);
    assert.ok(Math.abs(outStartScreen.y - cardCenterScreen.y) < 1e-4);
    assert.ok(Math.abs(inEndScreen.x - cardCenterScreen.x) < 1e-4);
    assert.ok(Math.abs(inEndScreen.y - cardCenterScreen.y) < 1e-4);

    // Static vs dynamic edge partitioning
    assert.equal(isEdgeIncidentToNode(parent.id, dragged.id, dragged.id), true);
    assert.equal(isEdgeIncidentToNode(dragged.id, child.id, dragged.id), true);
    assert.equal(isEdgeIncidentToNode(peer.id, dragged.id, dragged.id), true);
    assert.equal(isEdgeIncidentToNode(parent.id, peer.id, dragged.id), false);
    assert.equal(isEdgeIncidentToNode(parent.id, dragged.id, null), false);

    // Cancel rolls back cleanly to original coordinates
    const rollback = sm.onPointerCancel();
    assert.deepEqual(rollback, {
      kind: 'rollback',
      nodeId: dragged.id,
      origWorldX: dragged.x,
      origWorldY: dragged.y,
    });
    const resetPos = effectiveNodePosition(dragged.id, dragged.x, dragged.y, null, 0, 0);
    assert.deepEqual(resetPos, { x: dragged.x, y: dragged.y });
  }
});





