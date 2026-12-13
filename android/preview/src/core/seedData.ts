import { GlossDocument, WorkspaceSnapshot } from './types';
import { computeForestLayoutWithSizes, estimateNodeSize } from './layout';

const SEED_TIME = 1765440000000;

export const SEED_DOCUMENTS: GlossDocument[] = [
  {
    id: 'doc-spatial-graph',
    title: 'Spatial Knowledge Graphs for Deep Reading',
    relativePath: 'papers/spatial-knowledge-graphs.pdf',
    format: 'Pdf',
    pageCount: 3,
    fileSizeBytes: 1_842_000,
    fingerprint: 'b3:9a4f8c1029d4',
    createdAtMs: SEED_TIME,
    pages: [
      {
        pageIdx: 0,
        headerNote: 'Journal of Personal Knowledge Systems · Vol. 14 · 2026',
        passages: [
          {
            id: 'p1-h1',
            heading: true,
            text: '1. Normalized Coordinate Anchors Across Heterogeneous Displays',
            normRect: { x: 0.08, y: 0.09, width: 0.84, height: 0.06 },
          },
          {
            id: 'p1-b1',
            text: 'Active reading workflows fail when excerpts detach from their original spatial context. By projecting every text quad and rectangular region into unit-square coordinates [0, 1] × [0, 1], source anchors remain pixel-invariant across high-DPI desktop monitors and Android handheld viewports.',
            normRect: { x: 0.08, y: 0.17, width: 0.84, height: 0.15 },
          },
          {
            id: 'p1-b2',
            text: 'In GlossGraph, each immutable Anchor binds directly to a document page frame and a content-addressed fingerprint (file size plus head/tail BLAKE3). When files are reorganized inside a Folder-First Vault, fingerprint matching repairs broken paths without losing historical excerpts.',
            normRect: { x: 0.08, y: 0.35, width: 0.84, height: 0.14 },
          },
          {
            id: 'p1-b3',
            text: 'Unlike linear note lists, separating Document, Anchor, Card, and MindMapNode enables a single knowledge card to reference multiple source passages (1 Card : N Anchors) while appearing in arbitrary structural hierarchies.',
            normRect: { x: 0.08, y: 0.78, width: 0.84, height: 0.12 },
          },
        ],
        diagrams: [
          {
            id: 'fig-1',
            title: 'Figure 1 · Three-Layer Entity Topology',
            subtitle: 'Document (1) → Anchor (N) ↔ Card (1) → MindMapNode (Forest) + Bidirectional Edges',
            normRect: { x: 0.08, y: 0.52, width: 0.84, height: 0.22 },
            accentHex: '#5AA2E6',
          },
        ],
      },
      {
        pageIdx: 1,
        headerNote: 'Section 2 · Mind Map Forest Layout & Cycle Safety',
        passages: [
          {
            id: 'p2-h1',
            heading: true,
            text: '2. Deterministic Non-Overlapping Forest Layout',
            normRect: { x: 0.08, y: 0.09, width: 0.84, height: 0.06 },
          },
          {
            id: 'p2-b1',
            text: 'Real study canvases mix compact text highlights, tall cropped figure screenshots, and expanded Markdown commentary boxes. Uniform grid spacing causes sibling cards to collide whenever annotations grow.',
            normRect: { x: 0.08, y: 0.18, width: 0.84, height: 0.14 },
          },
          {
            id: 'p2-b2',
            text: 'A four-pass tidy algorithm measures each card bounding box bottom-up, partitions vertical bands strictly preserving >= 16pt minimum separation, centers parent cards on their first and last children, and advances column X per depth according to the widest card.',
            normRect: { x: 0.08, y: 0.35, width: 0.84, height: 0.16 },
          },
          {
            id: 'p2-b3',
            text: 'Before any reparent operation commits, an O(depth) ancestor walk rejects illegal cycles so the forest remains a strict directed acyclic tree collection at all times.',
            normRect: { x: 0.08, y: 0.55, width: 0.84, height: 0.12 },
          },
          {
            id: 'p2-b4',
            text: 'On touch devices, dragging a node adjusts free canvas coordinates optimistically in memory while debouncing SQLite WAL writes by 300ms to sustain 60 FPS scrolling and zero frame drops.',
            normRect: { x: 0.08, y: 0.71, width: 0.84, height: 0.14 },
          },
        ],
      },
      {
        pageIdx: 2,
        headerNote: 'Section 3 · O(1) Bidirectional Links & Local-First Storage',
        passages: [
          {
            id: 'p3-h1',
            heading: true,
            text: '3. Cross-Branch Bidirectional Knowledge Links',
            normRect: { x: 0.08, y: 0.09, width: 0.84, height: 0.06 },
          },
          {
            id: 'p3-b1',
            text: 'Tree hierarchies express argument outline, whereas cross-branch semantic links capture synthesis across papers. Maintaining dual in-memory adjacency lists (outgoing and incoming) provides O(1) backlink queries during inspection.',
            normRect: { x: 0.08, y: 0.18, width: 0.84, height: 0.15 },
          },
          {
            id: 'p3-b2',
            text: 'Schema v4 stores documents, anchors, cards, card_anchors, mindmap_nodes, and card_links in a single portable SQLite WAL database under .glossgraph/glossgraph.db, allowing seamless vault interoperability between desktop Rust and Android Room clients.',
            normRect: { x: 0.08, y: 0.37, width: 0.84, height: 0.16 },
          },
        ],
      },
    ],
  },
  {
    id: 'doc-android-arch',
    title: 'GlossGraph Android 架构与触控交互规范',
    relativePath: 'notes/android-architecture.md',
    format: 'Markdown',
    pageCount: 2,
    fileSizeBytes: 28_400,
    fingerprint: 'b3:7e21aa9901f2',
    createdAtMs: SEED_TIME + 1000,
    pages: [
      {
        pageIdx: 0,
        headerNote: 'android-architecture.md · 虚拟分页 1 / 2',
        passages: [
          {
            id: 'md1-h1',
            heading: true,
            text: 'GlossGraph Android 端核心架构边界',
            normRect: { x: 0.08, y: 0.09, width: 0.84, height: 0.06 },
          },
          {
            id: 'md1-b1',
            text: 'GlossGraph Android 端（main 分支 android/ 目录）基于 Kotlin + Jetpack Compose + Material 3 + Room SQLite 构建，与桌面端共享 Schema v4 表结构（documents / anchors / cards / card_anchors / mindmap_nodes / card_links），严格保持 Local-First 零云端依赖。',
            normRect: { x: 0.08, y: 0.18, width: 0.84, height: 0.16 },
          },
          {
            id: 'md1-b2',
            text: '移动端 PDF 光栅化采用系统原生 PdfRenderer 搭配 128MB 有界 LruCache 瓦片缓存，全部磁盘 I/O 与区域截图裁剪运行于 Dispatchers.IO / Default 协程池，确保主线程 60 FPS 零阻塞。',
            normRect: { x: 0.08, y: 0.38, width: 0.84, height: 0.16 },
          },
          {
            id: 'md1-b3',
            text: '触控交互遵循拇指可达区原则：手机端底部四栏导航（精读 / 脑图 / 卡片 / 文档），详情与双向链接面板通过 ModalBottomSheet 上滑唤出；平板端自动切换 NavigationRail + 左右分栏精读脑图联动。',
            normRect: { x: 0.08, y: 0.58, width: 0.84, height: 0.16 },
          },
        ],
      },
      {
        pageIdx: 1,
        headerNote: 'android-architecture.md · 虚拟分页 2 / 2',
        passages: [
          {
            id: 'md2-h1',
            heading: true,
            text: '非目标功能与轻量化约束',
            normRect: { x: 0.08, y: 0.09, width: 0.84, height: 0.06 },
          },
          {
            id: 'md2-b1',
            text: '严格继承 GlossGraph 边界红线：不引入手写笔迹墨水引擎、不内置词典翻译与内嵌浏览器、不强制云同步账号系统。聚焦精读摘录、脑图整理与卡片双链三大核心闭环。',
            normRect: { x: 0.08, y: 0.18, width: 0.84, height: 0.16 },
          },
        ],
      },
    ],
  },
  {
    id: 'doc-vault-spec',
    title: 'Folder-First Vault 数据目录结构图',
    relativePath: 'diagrams/vault-layout.png',
    format: 'Image',
    pageCount: 1,
    fileSizeBytes: 512_000,
    fingerprint: 'b3:4c88de312a0b',
    createdAtMs: SEED_TIME + 2000,
    pages: [
      {
        pageIdx: 0,
        headerNote: 'vault-layout.png · 单页图像资产',
        passages: [
          {
            id: 'img1-h1',
            heading: true,
            text: 'Folder-First Vault 跨端自包含目录拓扑',
            normRect: { x: 0.08, y: 0.09, width: 0.84, height: 0.06 },
          },
          {
            id: 'img1-b1',
            text: 'Android 通过 Storage Access Framework (SAF) 授权本地文件夹，直接读取 .glossgraph/glossgraph.db 与 .glossgraph/assets/ 中的内容寻址 PNG 截图，实现与 PC 端工作区无缝互通。',
            normRect: { x: 0.08, y: 0.72, width: 0.84, height: 0.15 },
          },
        ],
        diagrams: [
          {
            id: 'fig-vault',
            title: 'Vault Directory · .glossgraph/',
            subtitle: 'glossgraph.db (SQLite WAL v4) · assets/<blake3>.png · papers/*.pdf · notes/*.md',
            normRect: { x: 0.08, y: 0.22, width: 0.84, height: 0.42 },
            accentHex: '#5EB87A',
          },
        ],
      },
    ],
  },
];

export function createSeedWorkspace(): WorkspaceSnapshot {
  const documents = Object.fromEntries(SEED_DOCUMENTS.map((d) => [d.id, d]));

  const anchors: WorkspaceSnapshot['anchors'] = {
    'anc-1': {
      id: 'anc-1',
      docId: 'doc-spatial-graph',
      pageIdx: 0,
      payload: {
        kind: 'Region',
        normRect: { x: 0.06, y: 0.16, width: 0.88, height: 0.18 },
        imageBlobHash: 'b3-p1-normalized-coords',
        previewLabel: '1. Normalized Coordinate Anchors',
        color: 'Yellow',
      },
      createdAtMs: SEED_TIME + 100,
    },
    'anc-2': {
      id: 'anc-2',
      docId: 'doc-spatial-graph',
      pageIdx: 0,
      payload: {
        kind: 'Region',
        normRect: { x: 0.05, y: 0.71, width: 0.9, height: 0.25 },
        imageBlobHash: 'b3-fig1-topology',
        previewLabel: 'Figure 1 · Three-Layer Entity Topology',
        color: 'Blue',
      },
      createdAtMs: SEED_TIME + 200,
    },
    'anc-3': {
      id: 'anc-3',
      docId: 'doc-spatial-graph',
      pageIdx: 1,
      payload: {
        kind: 'Region',
        normRect: { x: 0.06, y: 0.34, width: 0.88, height: 0.20 },
        imageBlobHash: 'b3-p2-forest-layout',
        previewLabel: '2. Four-Pass Non-Overlapping Layout',
        color: 'Green',
      },
      createdAtMs: SEED_TIME + 300,
    },
    'anc-4': {
      id: 'anc-4',
      docId: 'doc-spatial-graph',
      pageIdx: 2,
      payload: {
        kind: 'Region',
        normRect: { x: 0.06, y: 0.17, width: 0.88, height: 0.20 },
        imageBlobHash: 'b3-p3-backlinks',
        previewLabel: '3. O(1) Bidirectional Links',
        color: 'Purple',
      },
      createdAtMs: SEED_TIME + 400,
    },
    'anc-5': {
      id: 'anc-5',
      docId: 'doc-android-arch',
      pageIdx: 0,
      payload: {
        kind: 'Region',
        normRect: { x: 0.06, y: 0.36, width: 0.88, height: 0.20 },
        imageBlobHash: 'b3-md1-pdfrenderer',
        previewLabel: 'Android PdfRenderer & LruCache',
        color: 'Pink',
      },
      createdAtMs: SEED_TIME + 500,
    },
  };

  const cards: WorkspaceSnapshot['cards'] = {
    'crd-1': {
      id: 'crd-1',
      seqNo: 1,
      anchorId: 'anc-1',
      extraAnchorIds: [],
      customTitle: '归一化坐标锚点',
      color: 'Yellow',
      excerptText:
        'By projecting every text quad and rectangular region into unit-square coordinates [0, 1] × [0, 1], source anchors remain pixel-invariant across desktop monitors and Android viewports.',
      noteMarkdown: '**核心不变量**：跨设备缩放与 DPI 变化时，锚点坐标 `0.0 ~ 1.0` 零漂移。',
      tags: ['坐标系', '核心架构'],
      createdAtMs: SEED_TIME + 100,
      updatedAtMs: SEED_TIME + 100,
    },
    'crd-2': {
      id: 'crd-2',
      seqNo: 2,
      anchorId: 'anc-2',
      extraAnchorIds: [],
      customTitle: null,
      color: 'Blue',
      excerptText: 'Document → Anchor ↔ Card → MindMapNode 三层解耦实体拓扑。',
      noteMarkdown: '- 支持 `1 Card : N Anchors` 合并摘录\n- 移出脑图不销毁底层卡片',
      tags: ['区域截图', '数据模型'],
      createdAtMs: SEED_TIME + 200,
      updatedAtMs: SEED_TIME + 200,
    },
    'crd-3': {
      id: 'crd-3',
      seqNo: 3,
      anchorId: 'anc-3',
      extraAnchorIds: [],
      customTitle: '四遍无重叠脑图排版',
      color: 'Green',
      excerptText:
        'A four-pass tidy algorithm measures each card bounding box bottom-up, strictly preserving >= 16pt minimum separation and dynamic column X per depth.',
      noteMarkdown: '截图卡与批注卡混排时自动计算真实包围盒，彻底消除卡片遮挡。',
      tags: ['布局算法'],
      createdAtMs: SEED_TIME + 300,
      updatedAtMs: SEED_TIME + 300,
    },
    'crd-4': {
      id: 'crd-4',
      seqNo: 4,
      anchorId: 'anc-4',
      extraAnchorIds: [],
      customTitle: 'O(1) 双向链接索引',
      color: 'Purple',
      excerptText:
        'Maintaining dual in-memory adjacency lists (outgoing and incoming) provides O(1) backlink queries during inspection.',
      noteMarkdown: '> 树形结构承载大纲，跨分支虚线承载知识综合。',
      tags: ['双向链接'],
      createdAtMs: SEED_TIME + 400,
      updatedAtMs: SEED_TIME + 400,
    },
    'crd-5': {
      id: 'crd-5',
      seqNo: 5,
      anchorId: 'anc-5',
      extraAnchorIds: [],
      customTitle: 'Android PdfRenderer 管线',
      color: 'Pink',
      excerptText:
        '移动端 PDF 光栅化采用系统原生 PdfRenderer 搭配 128MB 有界 LruCache 瓦片缓存，主线程 60 FPS 零阻塞。',
      noteMarkdown: '与桌面端 `Room SQLite Schema v4` 保持同构。',
      tags: ['Android', '性能'],
      createdAtMs: SEED_TIME + 500,
      updatedAtMs: SEED_TIME + 500,
    },
  };

  const mindMapNodes: WorkspaceSnapshot['mindMapNodes'] = {
    'nod-1': { id: 'nod-1', cardId: 'crd-1', parentId: null, x: 48, y: 48, collapsed: false, orderIndex: 0 },
    'nod-2': { id: 'nod-2', cardId: 'crd-2', parentId: 'nod-1', x: 352, y: 48, collapsed: false, orderIndex: 0 },
    'nod-3': { id: 'nod-3', cardId: 'crd-3', parentId: 'nod-1', x: 352, y: 220, collapsed: false, orderIndex: 1 },
    'nod-4': { id: 'nod-4', cardId: 'crd-4', parentId: 'nod-2', x: 676, y: 48, collapsed: false, orderIndex: 0 },
    'nod-5': { id: 'nod-5', cardId: 'crd-5', parentId: null, x: 48, y: 380, collapsed: false, orderIndex: 1 },
  };

  const cardLinks: WorkspaceSnapshot['cardLinks'] = {
    'lnk-1': {
      id: 'lnk-1',
      sourceId: 'crd-5',
      targetId: 'crd-1',
      label: '坐标兼容',
      createdAtMs: SEED_TIME + 600,
    },
    'lnk-2': {
      id: 'lnk-2',
      sourceId: 'crd-3',
      targetId: 'crd-4',
      label: '图谱联动',
      createdAtMs: SEED_TIME + 650,
    },
  };

  const baseSnapshot: WorkspaceSnapshot = {
    documents,
    anchors,
    cards,
    mindMapNodes,
    cardLinks,
    nextCardSeqNo: 6,
  };

  // Run initial deterministic tidy layout so seed nodes start with zero overlap
  const sizes: Record<string, { width: number; height: number }> = {};
  for (const node of Object.values(baseSnapshot.mindMapNodes)) {
    const card = baseSnapshot.cards[node.cardId];
    const anc = card?.anchorId ? baseSnapshot.anchors[card.anchorId] : undefined;
    sizes[node.id] = estimateNodeSize(card, anc?.payload.kind === 'Region', true);
  }
  const laidOut = computeForestLayoutWithSizes(baseSnapshot, undefined, sizes);
  for (const p of laidOut) {
    baseSnapshot.mindMapNodes[p.id] = { ...baseSnapshot.mindMapNodes[p.id], x: p.x, y: p.y };
  }

  return baseSnapshot;
}
