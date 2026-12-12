import test from 'node:test';
import assert from 'node:assert/strict';
import {
  applyAutoTidyLayout,
  createCardLink,
  createInitialHistory,
  createRegionExcerpt,
  createTextExcerpt,
  deleteCardPermanently,
  deleteDocument,
  fuzzyMatchScore,
  getCardsBoundToDocument,
  redoHistory,
  removeMindMapNode,
  reparentMindMapNode,
  undoHistory,
  updateCard,
} from './engine';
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
