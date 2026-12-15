import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  BookOpen,
  FolderOpen,
  GitFork,
  HelpCircle,
  Layers,
  PanelRight,
  Plus,
  Redo2,
  Search,
  Undo2,
  X,
} from 'lucide-react';
import {
  AnnotationColor,
  FORMAT_BADGE,
  GlossDocument,
  NormRect,
  WorkspaceSnapshot,
  cardResolvableSourceAnchor,
} from './core/types';
import {
  HistoryState,
  addCardToMindMap,
  applyAutoTidyLayout,
  batchMoveMindMapNodes,
  createCardLink,
  createInitialHistory,
  createRegionExcerpt,
  createStandaloneCard,
  deleteCardPermanently,
  deleteDocument,
  detachMindMapNode,
  expandAncestorsForNode,
  groupMindMapNodes,
  indentMindMapNode,
  moveMindMapNode,
  moveMindMapNodeRelation,
  moveMindMapSiblingStep,
  outdentMindMapNode,
  redoHistory,
  registerDocument,
  removeCardLink,
  removeMindMapNode,
  toggleNodeCollapse,
  undoHistory,
  updateCard,
  updateRegionAnchor,
} from './core/engine';
import { orderedSiblings } from './core/mindmapRelations';
import {
  DESKTOP_BREAKPOINT_PX,
  SPLIT_ANIM_DURATION_MS,
  clampSplitRatio,
  shouldSuspendPdfRerender,
} from './core/mindmapCamera';
import { createSeedWorkspace } from './core/seedData';
import { importFileToDocument } from './core/documentImport';
import { evictPdfSession } from './core/pdfRenderer';
import { ReaderPane } from './components/ReaderPane';
import { MindMapPane, ReparentPlacement } from './components/MindMapPane';
import { CardInspectorSheet } from './components/CardInspectorSheet';
import { InspectorSidebar, InspectorTabId } from './components/InspectorSidebar';
import { LibraryPane } from './components/LibraryPane';
import { CommandPaletteModal } from './components/CommandPaletteModal';

const STORAGE_KEY = 'glossgraph_android_workspace_v4';

type DesktopLayoutMode = 'reader' | 'split' | 'mindmap';
type MobileTab = 'reader' | 'mindmap' | 'cards' | 'documents';

interface ToastState {
  message: string;
  undoable?: boolean;
}

function loadPersistedSnapshot(): WorkspaceSnapshot {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return createSeedWorkspace();
    const parsed = JSON.parse(raw) as WorkspaceSnapshot;
    if (parsed && parsed.documents && parsed.cards && parsed.mindMapNodes) {
      return parsed;
    }
  } catch {
    // Fallback to deterministic seed workspace
  }
  return createSeedWorkspace();
}

export function App() {
  const [history, setHistory] = useState<HistoryState>(() =>
    createInitialHistory(loadPersistedSnapshot())
  );
  const { snapshot } = history;

  const docIds = Object.keys(snapshot.documents);
  const [openDocIds, setOpenDocIds] = useState<string[]>(() => docIds.slice(0, 2));
  const [activeDocId, setActiveDocId] = useState<string | null>(() => docIds[0] ?? null);

  // Desktop (>= 720px) 1:1 Rust layout state
  const [isLargeScreen, setIsLargeScreen] = useState<boolean>(() =>
    typeof window !== 'undefined' ? window.innerWidth >= DESKTOP_BREAKPOINT_PX : true
  );
  const [layoutMode, setLayoutMode] = useState<DesktopLayoutMode>('split');
  const [splitRatio, setSplitRatio] = useState<number>(0.5);
  const [isDraggingDivider, setIsDraggingDivider] = useState<boolean>(false);
  const [isSplitAnimating, setIsSplitAnimating] = useState<boolean>(false);
  const [inspectorOpen, setInspectorOpen] = useState<boolean>(true);
  const [inspectorTab, setInspectorTab] = useState<InspectorTabId>('detail');

  // Phone (< 720px) single-pane switcher + Bottom Sheet state
  const [mobileTab, setMobileTab] = useState<MobileTab>('reader');
  const [mobileSheetOpen, setMobileSheetOpen] = useState<boolean>(false);

  const [selectedNodeId, setSelectedNodeId] = useState<string | null>('nod-1');
  const [multiSelectedNodeIds, setMultiSelectedNodeIds] = useState<string[]>([]);
  const [inspectedCardId, setInspectedCardId] = useState<string | null>('crd-1');

  const [showBacklinks, setShowBacklinks] = useState<boolean>(true);
  const [showNotes, setShowNotes] = useState<boolean>(true);
  const [selectedTagFilter, setSelectedTagFilter] = useState<string | null>(null);
  const [hoistRootId, setHoistRootId] = useState<string | null>(null);

  const [focusedAnchorId, setFocusedAnchorId] = useState<string | null>(null);
  const [jumpRequestSeq, setJumpRequestSeq] = useState<number>(0);
  const [pulseAnchorId, setPulseAnchorId] = useState<string | null>(null);
  const [pulseNodeId, setPulseNodeId] = useState<string | null>(null);
  const [locateRequestSeq, setLocateRequestSeq] = useState<number>(0);

  const [commandPaletteOpen, setCommandPaletteOpen] = useState<boolean>(false);
  const [helpDialogOpen, setHelpDialogOpen] = useState<boolean>(false);
  const [toast, setToast] = useState<ToastState | null>(null);
  const [liveRegionOverrides, setLiveRegionOverrides] = useState<Record<string, NormRect>>({});

  const topFileInputRef = useRef<HTMLInputElement | null>(null);
  const splitAnimTimerRef = useRef<number | null>(null);

  useEffect(() => {
    const onResize = () => setIsLargeScreen(window.innerWidth >= DESKTOP_BREAKPOINT_PX);
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  const showToast = useCallback((message: string, undoable = false) => {
    setToast({ message, undoable });
  }, []);

  useEffect(() => {
    if (!toast) return;
    const t = window.setTimeout(() => setToast(null), toast.undoable ? 4200 : 2400);
    return () => window.clearTimeout(t);
  }, [toast]);

  // Debounced localStorage persistence (300ms)
  useEffect(() => {
    const timer = window.setTimeout(() => {
      try {
        window.localStorage.setItem(STORAGE_KEY, JSON.stringify(snapshot));
      } catch {
        // Ignore quota errors
      }
    }, 300);
    return () => window.clearTimeout(timer);
  }, [snapshot]);

  // Global keyboard shortcuts (Ctrl/Cmd + K, Ctrl/Cmd + Z)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setCommandPaletteOpen((open) => !open);
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'z') {
        const tag = (e.target as HTMLElement)?.tagName;
        if (tag === 'INPUT' || tag === 'TEXTAREA') return;
        e.preventDefault();
        setHistory((h) => (e.shiftKey ? redoHistory(h) : undoHistory(h)));
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const triggerSplitTransitionFreeze = useCallback(() => {
    setIsSplitAnimating(true);
    if (splitAnimTimerRef.current) window.clearTimeout(splitAnimTimerRef.current);
    splitAnimTimerRef.current = window.setTimeout(() => {
      setIsSplitAnimating(false);
    }, SPLIT_ANIM_DURATION_MS + 20);
  }, []);

  const handleSetLayoutMode = (mode: DesktopLayoutMode) => {
    if (mode !== layoutMode) {
      triggerSplitTransitionFreeze();
      setLayoutMode(mode);
    }
  };

  const triggerPulseAnchor = (anchorId: string) => {
    setPulseAnchorId(anchorId);
    window.setTimeout(() => {
      setPulseAnchorId((cur) => (cur === anchorId ? null : cur));
    }, 1250);
  };

  const triggerPulseNode = (nodeId: string) => {
    setPulseNodeId(nodeId);
    window.setTimeout(() => {
      setPulseNodeId((cur) => (cur === nodeId ? null : cur));
    }, 1250);
  };

  const handleOpenDocument = (docId: string) => {
    if (!snapshot.documents[docId]) return;
    setOpenDocIds((prev) => (prev.includes(docId) ? prev : [...prev, docId]));
    setActiveDocId(docId);
    setMobileTab('reader');
    if (layoutMode === 'mindmap') {
      handleSetLayoutMode('split');
    }
  };

  const handleCloseDocTab = (docId: string) => {
    setOpenDocIds((prev) => {
      const next = prev.filter((id) => id !== docId);
      if (activeDocId === docId) {
        setActiveDocId(next[next.length - 1] ?? null);
      }
      return next;
    });
  };

  const handleImportDocument = (doc: GlossDocument) => {
    setHistory((h) => registerDocument(h, doc));
    setOpenDocIds((prev) => (prev.includes(doc.id) ? prev : [...prev, doc.id]));
    setActiveDocId(doc.id);
    setMobileTab('reader');
    if (layoutMode === 'mindmap') handleSetLayoutMode('split');
    showToast(`已导入文档《${doc.title}》`);
  };

  const handleImportError = useCallback(
    (message: string) => {
      showToast(`导入失败：${message}`);
    },
    [showToast]
  );

  const handleTopImportFiles = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const files = e.target.files ? Array.from(e.target.files) : [];
    for (const file of files) {
      try {
        const doc = await importFileToDocument(file);
        handleImportDocument(doc);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        handleImportError(msg || `导入《${file.name}》失败`);
      }
    }
    e.target.value = '';
  };

  const handleDeleteDocument = (docId: string, keepCards: boolean) => {
    evictPdfSession(docId);
    const docTitle = snapshot.documents[docId]?.title ?? '文档';
    const res = deleteDocument(history, docId, { keepCards });
    setHistory(res.state);

    const remainingDocs = Object.keys(res.state.snapshot.documents);
    const nextOpenDocIds = openDocIds.filter(
      (id) => id !== docId && res.state.snapshot.documents[id]
    );
    setOpenDocIds(nextOpenDocIds);
    if (activeDocId === docId) {
      const nextActive = nextOpenDocIds[nextOpenDocIds.length - 1] ?? remainingDocs[0] ?? null;
      setActiveDocId(nextActive);
      if (nextActive && !nextOpenDocIds.includes(nextActive)) {
        setOpenDocIds([...nextOpenDocIds, nextActive]);
      }
    }

    if (focusedAnchorId && !res.state.snapshot.anchors[focusedAnchorId]) {
      setFocusedAnchorId(null);
      setPulseAnchorId(null);
    }

    if (!keepCards) {
      if (inspectedCardId && !res.state.snapshot.cards[inspectedCardId]) {
        setMobileSheetOpen(false);
        setInspectedCardId(null);
      }
      if (selectedNodeId && !res.state.snapshot.mindMapNodes[selectedNodeId]) {
        setSelectedNodeId(null);
      }
      if (hoistRootId && !res.state.snapshot.mindMapNodes[hoistRootId]) {
        setHoistRootId(null);
      }
    }

    if (keepCards && res.affectedCardIds.length > 0) {
      showToast(`已删除《${docTitle}》，保留 ${res.affectedCardIds.length} 张卡片（已移除回溯）`, true);
    } else if (!keepCards && res.removedCardIds.length > 0) {
      showToast(`已删除《${docTitle}》及关联的 ${res.removedCardIds.length} 张卡片`, true);
    } else {
      showToast(`已删除《${docTitle}》`, true);
    }
  };

  const handleCreateRegionExcerpt = (params: {
    docId: string;
    pageIdx: number;
    normRect: NormRect;
    color: AnnotationColor;
    previewLabel: string;
    cropImageDataUrl?: string;
    pageAspectRatio?: number;
  }) => {
    const parentNodeId =
      selectedNodeId && snapshot.mindMapNodes[selectedNodeId]
        ? selectedNodeId
        : Object.keys(snapshot.mindMapNodes)[0] ?? null;

    const res = createRegionExcerpt(history, {
      ...params,
      parentNodeId,
      caption: '',
    });
    setHistory(res.state);
    setSelectedNodeId(res.node.id);
    setInspectedCardId(res.card.id);
    setInspectorTab('detail');
    triggerPulseNode(res.node.id);
    showToast(`区域截图已入图 #${res.card.seqNo}`, true);
  };

  const handleLiveAdjustRegion = useCallback((anchorId: string, normRect: NormRect) => {
    setLiveRegionOverrides((prev) => ({ ...prev, [anchorId]: normRect }));
  }, []);

  const handleCancelAdjustRegion = useCallback((anchorId: string) => {
    setLiveRegionOverrides((prev) => {
      if (!prev[anchorId]) return prev;
      const next = { ...prev };
      delete next[anchorId];
      return next;
    });
  }, []);

  const handleCommitAdjustRegion = useCallback(
    (params: {
      anchorId: string;
      normRect: NormRect;
      cropImageDataUrl?: string;
      pageAspectRatio?: number;
    }) => {
      setLiveRegionOverrides((prev) => {
        if (!prev[params.anchorId]) return prev;
        const next = { ...prev };
        delete next[params.anchorId];
        return next;
      });
      setHistory((prev) => {
        try {
          const updated = updateRegionAnchor(prev, {
            anchorId: params.anchorId,
            normRect: params.normRect,
            cropImageDataUrl: params.cropImageDataUrl,
            pageAspectRatio: params.pageAspectRatio,
            showNotes,
            recordUndo: true,
          });
          return updated.state;
        } catch {
          return prev;
        }
      });
      showToast('已更新截图选区并同步脑图', true);
    },
    [showNotes, showToast]
  );

  const handleSelectNode = (nodeId: string | null) => {
    setSelectedNodeId(nodeId);
    if (nodeId) {
      const node = snapshot.mindMapNodes[nodeId];
      if (node) {
        setInspectedCardId(node.cardId);
        if (isLargeScreen) {
          setInspectorTab('detail');
        }
      }
    }
  };

  const handleLocateCardInMindMap = (cardId: string) => {
    let targetNode = Object.values(snapshot.mindMapNodes).find((n) => n.cardId === cardId);
    if (!targetNode) {
      const added = addCardToMindMap(history, cardId, selectedNodeId);
      setHistory(added.state);
      targetNode = added.node;
      showToast('已将卡片重新加入脑图');
    } else {
      setHistory((h) => expandAncestorsForNode(h, targetNode!.id));
    }
    if (hoistRootId && targetNode.id !== hoistRootId) {
      setHoistRootId(null);
    }
    setSelectedNodeId(targetNode.id);
    setInspectedCardId(cardId);
    setLocateRequestSeq((n) => n + 1);
    triggerPulseNode(targetNode.id);
    setMobileTab('mindmap');
    if (layoutMode === 'reader') {
      handleSetLayoutMode('split');
    }
  };

  const handleJumpToSource = (cardId: string) => {
    const card = snapshot.cards[cardId];
    if (!card) return;
    const anchor = cardResolvableSourceAnchor(snapshot, card);
    if (!anchor) {
      showToast('该卡片未关联原文或原文档已删除');
      return;
    }
    const targetDoc = snapshot.documents[anchor.docId];
    handleOpenDocument(anchor.docId);
    setFocusedAnchorId(anchor.id);
    setJumpRequestSeq((n) => n + 1);
    triggerPulseAnchor(anchor.id);
    setMobileTab('reader');
    if (layoutMode === 'mindmap') {
      handleSetLayoutMode('split');
    }
    setMobileSheetOpen(false);
    if (targetDoc) {
      showToast(`已回溯至《${targetDoc.title}》第 ${anchor.pageIdx + 1} 页`);
    }
  };

  const handleInspectCard = (cardId: string) => {
    setInspectedCardId(cardId);
    if (isLargeScreen) {
      setInspectorOpen(true);
      setInspectorTab('detail');
    } else {
      setMobileSheetOpen(true);
    }
  };

  const handleAddChildNode = (parentNodeId: string | null) => {
    const res = createStandaloneCard(history, {
      customTitle: null,
      excerptText: '新知识卡片：在右侧详情面板编辑标题、批注与双链。',
      color: 'Blue',
      parentNodeId,
    });
    setHistory(res.state);
    setSelectedNodeId(res.node.id);
    setInspectedCardId(res.card.id);
    if (isLargeScreen) {
      setInspectorOpen(true);
      setInspectorTab('detail');
    } else {
      setMobileSheetOpen(true);
    }
    triggerPulseNode(res.node.id);
  };

  // Dual-Track MindMap Node Relation Actions (with Undo Snackbar)
  const handleStepMoveNode = (nodeId: string, delta: -1 | 1) => {
    const res = moveMindMapSiblingStep(history, nodeId, delta, showNotes);
    if (!res.result) return;
    setHistory(res.state);
    triggerPulseNode(nodeId);
    showToast(delta < 0 ? '已上移节点' : '已下移节点', true);
  };

  const handleIndentNode = (nodeId: string) => {
    const res = indentMindMapNode(history, nodeId, showNotes);
    if (!res.result) return;
    setHistory(res.state);
    triggerPulseNode(nodeId);
    showToast('已降级为前兄弟子节点', true);
  };

  const handleOutdentNode = (nodeId: string) => {
    const res = outdentMindMapNode(history, nodeId, showNotes);
    if (!res.result) return;
    setHistory(res.state);
    triggerPulseNode(nodeId);
    showToast('已升级为同级兄弟节点', true);
  };

  const handleDetachNode = (nodeId: string) => {
    const res = detachMindMapNode(history, nodeId, showNotes);
    setHistory(res.state);
    triggerPulseNode(nodeId);
    showToast('已设为独立根节点', true);
  };

  const handleCommitReparent = (
    sourceNodeIds: string[],
    targetNodeId: string | null,
    placement: ReparentPlacement | 'root'
  ) => {
    try {
      if (placement === 'root' || targetNodeId === null) {
        if (sourceNodeIds.length === 1) {
          const res = detachMindMapNode(history, sourceNodeIds[0], showNotes);
          setHistory(res.state);
          triggerPulseNode(sourceNodeIds[0]);
          showToast('已设为独立根节点', true);
        } else {
          const res = batchMoveMindMapNodes(history, sourceNodeIds, null, undefined, showNotes);
          if (res.result) {
            setHistory(res.state);
            setMultiSelectedNodeIds([]);
            triggerPulseNode(sourceNodeIds[0]);
            showToast(res.result.label, true);
          }
        }
        return;
      }

      const targetNode = snapshot.mindMapNodes[targetNodeId];
      if (!targetNode) return;
      let newParentId: string | null = targetNodeId;
      let targetIndex: number | undefined;
      if (placement === 'asChild') {
        newParentId = targetNodeId;
        targetIndex = orderedSiblings(snapshot.mindMapNodes, targetNodeId).length;
      } else {
        newParentId = targetNode.parentId;
        const sibs = orderedSiblings(snapshot.mindMapNodes, targetNode.parentId);
        const idx = Math.max(0, sibs.findIndex((s) => s.id === targetNodeId));
        targetIndex = placement === 'insertBefore' ? idx : idx + 1;
      }

      if (sourceNodeIds.length === 1) {
        const res = moveMindMapNodeRelation(
          history,
          sourceNodeIds[0],
          newParentId,
          targetIndex,
          showNotes
        );
        setHistory(res.state);
        setSelectedNodeId(sourceNodeIds[0]);
        triggerPulseNode(sourceNodeIds[0]);
        const suffix = res.result.expandedParentId ? '（已自动展开目标节点）' : '';
        showToast(`${res.result.label}${suffix}`, true);
      } else {
        const res = batchMoveMindMapNodes(
          history,
          sourceNodeIds,
          newParentId,
          targetIndex,
          showNotes
        );
        if (res.result) {
          setHistory(res.state);
          setMultiSelectedNodeIds([]);
          setSelectedNodeId(sourceNodeIds[0]);
          triggerPulseNode(sourceNodeIds[0]);
          const suffix = res.result.expandedParentId ? '（已自动展开目标节点）' : '';
          showToast(`${res.result.label}${suffix}`, true);
        }
      }
    } catch {
      showToast('无法重挂：禁止挂载至自身或后代节点');
    }
  };

  const handleGroupNodes = (nodeIds: string[]) => {
    const res = groupMindMapNodes(history, nodeIds, '分组主题', showNotes);
    if (!res.result) return;
    setHistory(res.state);
    setMultiSelectedNodeIds([]);
    if (res.result.createdGroupNode) {
      setSelectedNodeId(res.result.createdGroupNode.id);
      setInspectedCardId(res.result.createdGroupNode.cardId);
      triggerPulseNode(res.result.createdGroupNode.id);
    }
    showToast(res.result.label, true);
  };

  const handleBatchDetachNodes = (nodeIds: string[]) => {
    const res = batchMoveMindMapNodes(history, nodeIds, null, undefined, showNotes);
    if (!res.result) return;
    setHistory(res.state);
    setMultiSelectedNodeIds([]);
    if (nodeIds[0]) triggerPulseNode(nodeIds[0]);
    showToast(res.result.label, true);
  };

  const handleDividerPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const parent = e.currentTarget.parentElement;
    if (!parent) return;
    setIsDraggingDivider(true);
    const rect = parent.getBoundingClientRect();
    const onMove = (ev: PointerEvent) => {
      const ratio = (ev.clientX - rect.left) / rect.width;
      setSplitRatio(clampSplitRatio(ratio));
    };
    const onUp = () => {
      setIsDraggingDivider(false);
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  };

  const suspendPdfRerender = shouldSuspendPdfRerender(isDraggingDivider, isSplitAnimating);
  const activeDoc = activeDocId ? snapshot.documents[activeDocId] ?? null : null;
  const inspectedCard = inspectedCardId ? snapshot.cards[inspectedCardId] ?? null : null;

  const readerElement = (
    <ReaderPane
      snapshot={snapshot}
      activeDoc={activeDoc}
      openDocIds={openDocIds}
      focusedAnchorId={focusedAnchorId}
      jumpRequestSeq={jumpRequestSeq}
      pulseAnchorId={pulseAnchorId}
      hideDocTabs={isLargeScreen}
      suspendPdfRerender={suspendPdfRerender}
      onSelectDoc={handleOpenDocument}
      onCloseDocTab={handleCloseDocTab}
      onImportDocument={handleImportDocument}
      onImportError={handleImportError}
      onCreateRegionExcerpt={handleCreateRegionExcerpt}
      onLiveAdjustRegion={handleLiveAdjustRegion}
      onCommitAdjustRegion={handleCommitAdjustRegion}
      onCancelAdjustRegion={handleCancelAdjustRegion}
      onLocateCardInMindMap={handleLocateCardInMindMap}
      onInspectCard={handleInspectCard}
    />
  );

  const mindMapElement = (
    <MindMapPane
      snapshot={snapshot}
      selectedNodeId={selectedNodeId}
      multiSelectedNodeIds={multiSelectedNodeIds}
      pulseNodeId={pulseNodeId}
      locateRequestSeq={locateRequestSeq}
      showBacklinks={showBacklinks}
      showNotes={showNotes}
      selectedTagFilter={selectedTagFilter}
      hoistRootId={hoistRootId}
      liveRegionOverrides={liveRegionOverrides}
      onSelectNode={handleSelectNode}
      onToggleMultiSelectNode={(nodeId) => {
        setMultiSelectedNodeIds((prev) =>
          prev.includes(nodeId) ? prev.filter((id) => id !== nodeId) : [...prev, nodeId]
        );
      }}
      onClearMultiSelect={() => setMultiSelectedNodeIds([])}
      onMoveNode={(nodeId, x, y, commitUndo) =>
        setHistory((h) => moveMindMapNode(h, nodeId, x, y, commitUndo))
      }
      onToggleCollapse={(nodeId) => setHistory((h) => toggleNodeCollapse(h, nodeId))}
      onToggleBacklinks={() => setShowBacklinks((v) => !v)}
      onToggleNotes={() => setShowNotes((v) => !v)}
      onSelectTagFilter={setSelectedTagFilter}
      onToggleHoist={setHoistRootId}
      onAutoTidyLayout={() => {
        setHistory((h) => applyAutoTidyLayout(h, showNotes, true));
        showToast('已完成无重叠自动排版', true);
      }}
      onAddChildNode={handleAddChildNode}
      onJumpToSource={handleJumpToSource}
      onInspectCard={handleInspectCard}
      onStepMoveNode={handleStepMoveNode}
      onIndentNode={handleIndentNode}
      onOutdentNode={handleOutdentNode}
      onDetachNode={handleDetachNode}
      onCommitReparent={handleCommitReparent}
      onGroupNodes={handleGroupNodes}
      onBatchDetachNodes={handleBatchDetachNodes}
    />
  );

  const readerWidthPct =
    layoutMode === 'reader' ? 100 : layoutMode === 'mindmap' ? 0 : Math.round(splitRatio * 100);

  return (
    <div className="flex h-[100dvh] w-full flex-col bg-[#16171A] text-[#ECEEF2] overflow-hidden">
      <input
        ref={topFileInputRef}
        type="file"
        multiple
        accept=".pdf,.md,.markdown,.txt,.png,.jpg,.jpeg,.webp,.epub"
        onChange={handleTopImportFiles}
        className="hidden"
      />

      {isLargeScreen ? (
        /* Large-Screen (>= 720px) Minimal Top Bar Aligned 1:1 with Rust Desktop */
        <header
          data-testid="desktop-top-bar"
          className="h-[48px] shrink-0 grid grid-cols-[1fr_auto_1fr] items-center gap-3 border-b border-white/[0.08] bg-[#1D1F23] px-3"
        >
          {/* Left: Open Document Tabs (`×` close + `+` import) */}
          <div className="flex min-w-0 items-center gap-1 overflow-x-auto">
            {openDocIds.map((id) => {
              const doc = snapshot.documents[id];
              if (!doc) return null;
              const isActive = doc.id === activeDocId;
              return (
                <div
                  key={doc.id}
                  className={`flex items-center gap-1 rounded-lg px-2 py-1 text-xs shrink-0 max-w-[190px] border transition-colors ${
                    isActive
                      ? 'bg-[#25282E] text-[#ECEEF2] border-white/12'
                      : 'bg-transparent text-[#9CA3AF] border-transparent hover:bg-white/[0.05] hover:text-[#ECEEF2]'
                  }`}
                >
                  <button
                    type="button"
                    onClick={() => handleOpenDocument(doc.id)}
                    className="flex min-w-0 items-center gap-1.5 truncate"
                  >
                    <span className="font-mono-tabular text-[10px] text-[#8E96A4]">
                      {FORMAT_BADGE[doc.format]}
                    </span>
                    <span className="truncate font-medium">{doc.title}</span>
                  </button>
                  <button
                    type="button"
                    aria-label={`关闭文档标签 ${doc.title}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      handleCloseDocTab(doc.id);
                    }}
                    className="rounded p-0.5 text-[#6B7280] hover:bg-white/10 hover:text-white shrink-0"
                  >
                    <X className="h-3 w-3" />
                  </button>
                </div>
              );
            })}
            <button
              type="button"
              aria-label="导入新文档"
              onClick={() => topFileInputRef.current?.click()}
              className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2]"
            >
              <Plus className="h-3.5 w-3.5" />
            </button>
          </div>

          {/* Center: 3-Segment View Switcher (`文档 | 分栏 | 脑图`) */}
          <nav
            aria-label="视图模式切换"
            data-testid="mode-switcher"
            className="inline-flex items-center rounded-xl border border-white/[0.08] bg-[#16171A] p-0.5"
          >
            {(
              [
                { id: 'reader', label: '文档' },
                { id: 'split', label: '分栏' },
                { id: 'mindmap', label: '脑图' },
              ] as const
            ).map((seg) => {
              const active = layoutMode === seg.id;
              return (
                <button
                  key={seg.id}
                  type="button"
                  aria-pressed={active}
                  onClick={() => handleSetLayoutMode(seg.id)}
                  className={`min-h-[32px] min-w-[54px] rounded-lg px-3 text-xs font-medium transition-colors ${
                    active
                      ? 'bg-[#0A84FF] text-white shadow'
                      : 'text-[#9CA3AF] hover:text-[#ECEEF2]'
                  }`}
                >
                  {seg.label}
                </button>
              );
            })}
          </nav>

          {/* Right: Undo/Redo, Search, Inspector Toggle, Help */}
          <div className="flex items-center justify-end gap-1 shrink-0">
            <button
              type="button"
              aria-label="撤销"
              disabled={history.undoStack.length === 0}
              onClick={() => setHistory((h) => undoHistory(h))}
              className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2] disabled:opacity-35"
            >
              <Undo2 className="h-4 w-4" />
            </button>
            <button
              type="button"
              aria-label="重做"
              disabled={history.redoStack.length === 0}
              onClick={() => setHistory((h) => redoHistory(h))}
              className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2] disabled:opacity-35"
            >
              <Redo2 className="h-4 w-4" />
            </button>
            <button
              type="button"
              aria-label="全局搜索"
              onClick={() => setCommandPaletteOpen(true)}
              className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-white/10 bg-[#25282E] px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-[#2E323A]"
            >
              <Search className="h-3.5 w-3.5 text-[#9CA3AF]" />
              <span>搜索</span>
            </button>
            <button
              type="button"
              aria-label={inspectorOpen ? '收起检查器' : '展开检查器'}
              aria-pressed={inspectorOpen}
              onClick={() => setInspectorOpen((v) => !v)}
              className={`inline-flex h-8 w-8 items-center justify-center rounded-lg transition-colors ${
                inspectorOpen
                  ? 'bg-[#0A84FF]/20 text-[#60A5FA]'
                  : 'text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2]'
              }`}
            >
              <PanelRight className="h-4 w-4" />
            </button>
            <button
              type="button"
              aria-label="帮助与快捷键"
              onClick={() => setHelpDialogOpen(true)}
              className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2]"
            >
              <HelpCircle className="h-4 w-4" />
            </button>
          </div>
        </header>
      ) : (
        /* Phone (< 720px) Compact Top Bar */
        <header className="h-[48px] shrink-0 flex items-center justify-between gap-2 border-b border-white/[0.08] bg-[#1D1F23] px-3">
          <span className="truncate text-sm font-bold tracking-tight text-[#ECEEF2]">
            {mobileTab === 'reader'
              ? activeDoc?.title ?? 'GlossGraph'
              : mobileTab === 'mindmap'
              ? '脑图画布'
              : mobileTab === 'cards'
              ? '卡片库'
              : '文档库'}
          </span>
          <div className="flex items-center gap-1 shrink-0">
            <button
              type="button"
              aria-label="撤销"
              disabled={history.undoStack.length === 0}
              onClick={() => setHistory((h) => undoHistory(h))}
              className="inline-flex h-9 w-9 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10 disabled:opacity-35"
            >
              <Undo2 className="h-4 w-4" />
            </button>
            <button
              type="button"
              aria-label="重做"
              disabled={history.redoStack.length === 0}
              onClick={() => setHistory((h) => redoHistory(h))}
              className="inline-flex h-9 w-9 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10 disabled:opacity-35"
            >
              <Redo2 className="h-4 w-4" />
            </button>
            <button
              type="button"
              aria-label="全局搜索"
              onClick={() => setCommandPaletteOpen(true)}
              className="inline-flex h-9 w-9 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10"
            >
              <Search className="h-4 w-4" />
            </button>
          </div>
        </header>
      )}

      {/* Main Adaptive Workspace Body */}
      <div className="flex flex-1 min-h-0 overflow-hidden">
        {isLargeScreen ? (
          <>
            {/* Desktop Main Split Surface + 24px Touch Divider + 220ms Animated Transition */}
            <main className="flex flex-1 min-w-0 h-full overflow-hidden">
              {readerWidthPct > 0 && (
                <div
                  data-testid="desktop-reader-pane"
                  style={{ width: `${readerWidthPct}%` }}
                  className={`h-full min-w-0 shrink-0 ${
                    isDraggingDivider ? '' : 'transition-[width] duration-[220ms] ease-out'
                  }`}
                >
                  {readerElement}
                </div>
              )}

              {layoutMode === 'split' && (
                <div
                  role="separator"
                  aria-orientation="vertical"
                  aria-label="拖拽调整分栏占比，双击复位 50%"
                  data-testid="split-divider"
                  data-split-percent={Math.round(splitRatio * 100)}
                  onPointerDown={handleDividerPointerDown}
                  onDoubleClick={() => {
                    triggerSplitTransitionFreeze();
                    setSplitRatio(0.5);
                  }}
                  className="group relative z-20 flex h-full w-[24px] -mx-[11.5px] shrink-0 cursor-col-resize items-center justify-center touch-none"
                >
                  <div
                    className={`h-full transition-colors ${
                      isDraggingDivider
                        ? 'w-[2px] bg-[#0A84FF]'
                        : 'w-[1px] bg-white/12 group-hover:w-[2px] group-hover:bg-[#0A84FF]'
                    }`}
                  />
                </div>
              )}

              {layoutMode !== 'reader' && (
                <div data-testid="desktop-mindmap-pane" className="flex-1 h-full min-w-0">
                  {mindMapElement}
                </div>
              )}
            </main>

            {/* Right Fixed 340px Collapsible Inspector */}
            {inspectorOpen && (
              <InspectorSidebar
                snapshot={snapshot}
                activeTab={inspectorTab}
                activeDocId={activeDocId}
                selectedCardId={inspectedCardId}
                selectedTagFilter={selectedTagFilter}
                onSelectTab={setInspectorTab}
                onOpenDocument={handleOpenDocument}
                onImportDocument={handleImportDocument}
                onImportError={handleImportError}
                onDeleteDocument={handleDeleteDocument}
                onSelectCard={(cardId) => setInspectedCardId(cardId)}
                onSelectTagFilter={setSelectedTagFilter}
                onUpdateCard={(cardId, patch) => {
                  setHistory((h) => updateCard(h, cardId, patch));
                  showToast('已保存卡片修改');
                }}
                onJumpToSource={handleJumpToSource}
                onLocateInMindMap={handleLocateCardInMindMap}
                onAddLink={(sourceId, targetId, label) => {
                  try {
                    const res = createCardLink(history, sourceId, targetId, label);
                    setHistory(res.state);
                    showToast('已建立双向链接', true);
                  } catch {
                    showToast('该双向链接已存在');
                  }
                }}
                onRemoveLink={(linkId) => {
                  setHistory((h) => removeCardLink(h, linkId));
                  showToast('已移除双向链接', true);
                }}
                onDeleteCardPermanently={(cardId) => {
                  setHistory((h) => deleteCardPermanently(h, cardId));
                  setInspectedCardId(null);
                  setSelectedNodeId(null);
                  showToast('已彻底删除卡片', true);
                }}
              />
            )}
          </>
        ) : (
          /* Phone (< 720px) Single-Pane Surface + Bottom Sheet */
          <>
            <main className="flex flex-1 min-w-0 min-h-0 overflow-hidden">
              {mobileTab === 'reader' && <div className="flex-1 min-w-0 h-full">{readerElement}</div>}
              {mobileTab === 'mindmap' && (
                <div className="flex-1 min-w-0 h-full">{mindMapElement}</div>
              )}
              {mobileTab === 'cards' && (
                <div className="flex-1 min-w-0 h-full">
                  <LibraryPane
                    mode="cards"
                    snapshot={snapshot}
                    activeDocId={activeDocId}
                    onOpenDocument={handleOpenDocument}
                    onImportDocument={handleImportDocument}
                    onImportError={handleImportError}
                    onDeleteDocument={handleDeleteDocument}
                    onInspectCard={handleInspectCard}
                    onLocateCardInMindMap={handleLocateCardInMindMap}
                    onJumpToSource={handleJumpToSource}
                    onCreateStandaloneCard={() => handleAddChildNode(null)}
                  />
                </div>
              )}
              {mobileTab === 'documents' && (
                <div className="flex-1 min-w-0 h-full">
                  <LibraryPane
                    mode="documents"
                    snapshot={snapshot}
                    activeDocId={activeDocId}
                    onOpenDocument={handleOpenDocument}
                    onImportDocument={handleImportDocument}
                    onImportError={handleImportError}
                    onDeleteDocument={handleDeleteDocument}
                    onInspectCard={handleInspectCard}
                    onLocateCardInMindMap={handleLocateCardInMindMap}
                    onJumpToSource={handleJumpToSource}
                    onCreateStandaloneCard={() => handleAddChildNode(null)}
                  />
                </div>
              )}
            </main>

            <CardInspectorSheet
              snapshot={snapshot}
              card={inspectedCard}
              open={mobileSheetOpen}
              onClose={() => setMobileSheetOpen(false)}
              onUpdateCard={(cardId, patch) => {
                setHistory((h) => updateCard(h, cardId, patch));
                showToast('已保存卡片修改');
              }}
              onJumpToSource={handleJumpToSource}
              onLocateInMindMap={handleLocateCardInMindMap}
              onAddLink={(sourceId, targetId, label) => {
                try {
                  const res = createCardLink(history, sourceId, targetId, label);
                  setHistory(res.state);
                  showToast('已建立双向链接', true);
                } catch {
                  showToast('该双向链接已存在');
                }
              }}
              onRemoveLink={(linkId) => {
                setHistory((h) => removeCardLink(h, linkId));
                showToast('已移除双向链接', true);
              }}
              onSelectOtherCard={(cardId) => setInspectedCardId(cardId)}
              onRemoveFromMindMap={(cardId) => {
                const node = Object.values(snapshot.mindMapNodes).find((n) => n.cardId === cardId);
                if (node) {
                  setHistory((h) => removeMindMapNode(h, node.id));
                  if (selectedNodeId === node.id) setSelectedNodeId(null);
                  showToast('已移出脑图', true);
                }
              }}
              onDeletePermanently={(cardId) => {
                setHistory((h) => deleteCardPermanently(h, cardId));
                setMobileSheetOpen(false);
                setInspectedCardId(null);
                setSelectedNodeId(null);
                showToast('已彻底删除卡片', true);
              }}
            />
          </>
        )}
      </div>

      {/* Phone (< 720px) Bottom Navigation Bar */}
      {!isLargeScreen && (
        <nav
          aria-label="底部主导航"
          className="h-[60px] shrink-0 grid grid-cols-4 items-center border-t border-white/[0.08] bg-[#1D1F23]/95 backdrop-blur-md"
        >
          {(
            [
              { id: 'reader', label: '精读', Icon: BookOpen },
              { id: 'mindmap', label: '脑图', Icon: GitFork },
              { id: 'cards', label: '卡片', Icon: Layers },
              { id: 'documents', label: '文档', Icon: FolderOpen },
            ] as const
          ).map(({ id, label, Icon }) => {
            const active = mobileTab === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => setMobileTab(id)}
                aria-current={active ? 'page' : undefined}
                className={`flex h-full min-h-[44px] flex-col items-center justify-center gap-0.5 text-[11px] font-medium ${
                  active ? 'text-[#0A84FF]' : 'text-[#9CA3AF]'
                }`}
              >
                <Icon className="h-5 w-5" />
                <span>{label}</span>
              </button>
            );
          })}
        </nav>
      )}

      {/* Global Search Command Palette */}
      <CommandPaletteModal
        open={commandPaletteOpen}
        snapshot={snapshot}
        onClose={() => setCommandPaletteOpen(false)}
        onOpenDocument={handleOpenDocument}
        onSelectCard={(cardId) => {
          handleLocateCardInMindMap(cardId);
          handleInspectCard(cardId);
        }}
        onAutoTidyLayout={() => {
          setHistory((h) => applyAutoTidyLayout(h, showNotes, true));
          showToast('已完成无重叠自动排版', true);
        }}
      />

      {/* Help & Shortcuts Modal */}
      {helpDialogOpen && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
          onClick={() => setHelpDialogOpen(false)}
        >
          <div
            role="dialog"
            aria-label="帮助与快捷键"
            onClick={(e) => e.stopPropagation()}
            className="w-full max-w-md rounded-2xl border border-white/15 bg-[#25282E] p-5 shadow-2xl space-y-3"
          >
            <div className="flex items-center justify-between">
              <h2 className="text-sm font-semibold text-[#ECEEF2]">触控手势与快捷键</h2>
              <button
                type="button"
                aria-label="关闭帮助"
                onClick={() => setHelpDialogOpen(false)}
                className="rounded p-1 text-[#9CA3AF] hover:text-white"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <ul className="space-y-1.5 text-xs leading-relaxed text-[#D1D5DB]">
              <li>• 单指拖拽平移脑图（从卡片上快速滑动亦可平滑平移画布），轻扫松手平滑惯性滑行</li>
              <li>• 双指以中点为锚点捏合缩放（15%–400%），单击缩放百分比复位 100%</li>
              <li>• 按住卡片停留 0.5 秒解锁浮起拖拽；松手提交坐标，中断自动回滚原位</li>
              <li>• 选中节点后使用底部单步微调条（↑/↓/→/←/脱离/多选），点击「重挂」进入点选重挂模式</li>
              <li>• 拖拽中缝调整分栏占比（25%–75%），双击复位 50%/50%</li>
              <li>• 外接键盘：Alt+↑/↓ 同级排序 · Tab 降级 · Shift+Tab 升级 · Shift+点击多选 · Esc 取消</li>
            </ul>
          </div>
        </div>
      )}

      {/* Non-Blocking Snackbar / Toast with One-Click [撤销] */}
      {toast && (
        <div
          role="status"
          aria-live="polite"
          data-testid="undo-snackbar"
          className="fixed bottom-[72px] min-[720px]:top-[58px] min-[720px]:bottom-auto left-1/2 z-50 flex -translate-x-1/2 items-center gap-3 rounded-xl border border-white/15 bg-[#25282E]/95 backdrop-blur-md px-4 py-2 text-xs font-medium text-[#ECEEF2] shadow-2xl whitespace-nowrap"
        >
          <span>{toast.message}</span>
          {toast.undoable && history.undoStack.length > 0 && (
            <button
              type="button"
              data-testid="undo-snackbar-btn"
              onClick={() => {
                setHistory((h) => undoHistory(h));
                setToast(null);
              }}
              className="rounded-lg bg-[#0A84FF] px-2.5 py-1 text-xs font-semibold text-white hover:bg-[#0070E0]"
            >
              撤销
            </button>
          )}
        </div>
      )}
    </div>
  );
}

export default App;
