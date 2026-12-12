import React, { useCallback, useEffect, useState } from 'react';
import {
  BookOpen,
  GitFork,
  Layers,
  FolderOpen,
  Undo2,
  Redo2,
  Search,
  Columns2,
} from 'lucide-react';
import {
  AnnotationColor,
  AnnotationStyleKind,
  GlossDocument,
  NormRect,
  WorkspaceSnapshot,
  cardResolvableSourceAnchor,
} from './core/types';
import {
  HistoryState,
  addCardToMindMap,
  applyAutoTidyLayout,
  createCardLink,
  createInitialHistory,
  createRegionExcerpt,
  createStandaloneCard,
  createTextExcerpt,
  deleteCardPermanently,
  deleteDocument,
  expandAncestorsForNode,
  moveMindMapNode,
  redoHistory,
  registerDocument,
  removeCardLink,
  removeMindMapNode,
  toggleNodeCollapse,
  undoHistory,
  updateCard,
} from './core/engine';
import { createSeedWorkspace } from './core/seedData';
import { ReaderPane } from './components/ReaderPane';
import { MindMapPane } from './components/MindMapPane';
import { CardInspectorSheet } from './components/CardInspectorSheet';
import { LibraryPane } from './components/LibraryPane';
import { CommandPaletteModal } from './components/CommandPaletteModal';

const STORAGE_KEY = 'glossgraph_android_workspace_v2';

type DesktopView = 'split' | 'reader' | 'mindmap' | 'cards' | 'documents';
type MobileTab = 'reader' | 'mindmap' | 'cards' | 'documents';

function loadPersistedSnapshot(): WorkspaceSnapshot {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return createSeedWorkspace();
    const parsed = JSON.parse(raw) as WorkspaceSnapshot;
    if (parsed && parsed.documents && parsed.cards && parsed.mindMapNodes) {
      return parsed;
    }
  } catch {
    // Fallback to clean deterministic seed data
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

  const [desktopView, setDesktopView] = useState<DesktopView>('split');
  const [mobileTab, setMobileTab] = useState<MobileTab>('reader');
  const [splitPercent, setSplitPercent] = useState<number>(48);

  const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);
  const [inspectedCardId, setInspectedCardId] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState<boolean>(false);

  const [showBacklinks, setShowBacklinks] = useState<boolean>(true);
  const [showNotes, setShowNotes] = useState<boolean>(true);
  const [hoistRootId, setHoistRootId] = useState<string | null>(null);

  const [focusedAnchorId, setFocusedAnchorId] = useState<string | null>(null);
  const [jumpRequestSeq, setJumpRequestSeq] = useState<number>(0);
  const [pulseAnchorId, setPulseAnchorId] = useState<string | null>(null);
  const [pulseNodeId, setPulseNodeId] = useState<string | null>(null);
  const [locateRequestSeq, setLocateRequestSeq] = useState<number>(0);

  const [commandPaletteOpen, setCommandPaletteOpen] = useState<boolean>(false);
  const [toastMessage, setToastMessage] = useState<string | null>(null);

  const showToast = useCallback((msg: string) => {
    setToastMessage(msg);
  }, []);

  useEffect(() => {
    if (!toastMessage) return;
    const t = window.setTimeout(() => setToastMessage(null), 2400);
    return () => window.clearTimeout(t);
  }, [toastMessage]);

  // Debounced localStorage persistence (300ms window matching GlossGraph storage design)
  useEffect(() => {
    const timer = window.setTimeout(() => {
      try {
        window.localStorage.setItem(STORAGE_KEY, JSON.stringify(snapshot));
      } catch {
        // Ignore storage quota issues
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
        if ((e.target as HTMLElement)?.tagName === 'INPUT' || (e.target as HTMLElement)?.tagName === 'TEXTAREA') {
          return;
        }
        e.preventDefault();
        if (e.shiftKey) {
          setHistory((h) => redoHistory(h));
        } else {
          setHistory((h) => undoHistory(h));
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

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
    if (desktopView === 'documents' || desktopView === 'cards') {
      setDesktopView('split');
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
    if (desktopView === 'documents') setDesktopView('split');
    showToast(`已导入文档《${doc.title}》`);
  };

  const handleDeleteDocument = (docId: string, keepCards: boolean) => {
    const docTitle = snapshot.documents[docId]?.title ?? '文档';
    const res = deleteDocument(history, docId, { keepCards });
    setHistory(res.state);

    const remainingDocs = Object.keys(res.state.snapshot.documents);
    const nextOpenDocIds = openDocIds.filter((id) => id !== docId && res.state.snapshot.documents[id]);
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
        setInspectorOpen(false);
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
      showToast(`已删除《${docTitle}》，保留 ${res.affectedCardIds.length} 张卡片（已移除原文回溯）`);
    } else if (!keepCards && res.removedCardIds.length > 0) {
      showToast(`已删除《${docTitle}》及关联的 ${res.removedCardIds.length} 张卡片`);
    } else {
      showToast(`已删除《${docTitle}》`);
    }
  };

  const handleCreateTextExcerpt = (params: {
    docId: string;
    pageIdx: number;
    passageId: string;
    normRect: NormRect;
    style: AnnotationStyleKind;
    color: AnnotationColor;
    excerptText: string;
  }) => {
    const parentNodeId =
      selectedNodeId && snapshot.mindMapNodes[selectedNodeId]
        ? selectedNodeId
        : Object.keys(snapshot.mindMapNodes)[0] ?? null;

    const res = createTextExcerpt(history, {
      ...params,
      parentNodeId,
      addToMindMap: true,
    });
    setHistory(res.state);
    if (res.node) {
      setSelectedNodeId(res.node.id);
      triggerPulseNode(res.node.id);
    }
    setInspectedCardId(res.card.id);
    showToast(`已摘录并创建卡片 #${res.card.seqNo}`);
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
    triggerPulseNode(res.node.id);
    showToast(`区域截图已入图 #${res.card.seqNo}`);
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
    setLocateRequestSeq((n) => n + 1);
    triggerPulseNode(targetNode.id);
    setMobileTab('mindmap');
    if (desktopView === 'reader' || desktopView === 'cards' || desktopView === 'documents') {
      setDesktopView('split');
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
    if (desktopView === 'mindmap' || desktopView === 'cards' || desktopView === 'documents') {
      setDesktopView('split');
    }
    setInspectorOpen(false);
    if (targetDoc) {
      showToast(`已回溯至《${targetDoc.title}》第 ${anchor.pageIdx + 1} 页`);
    }
  };

  const handleInspectCard = (cardId: string) => {
    setInspectedCardId(cardId);
    setInspectorOpen(true);
  };

  const handleAddChildNode = (parentNodeId: string | null) => {
    const res = createStandaloneCard(history, {
      customTitle: null,
      excerptText: '新知识卡片：点击「批注与双链」编辑内容与链接。',
      color: 'Blue',
      parentNodeId,
    });
    setHistory(res.state);
    setSelectedNodeId(res.node.id);
    setInspectedCardId(res.card.id);
    setInspectorOpen(true);
    triggerPulseNode(res.node.id);
  };

  const handleDividerPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const parent = e.currentTarget.parentElement;
    if (!parent) return;
    const rect = parent.getBoundingClientRect();
    const onMove = (ev: PointerEvent) => {
      const pct = ((ev.clientX - rect.left) / rect.width) * 100;
      setSplitPercent(Math.min(78, Math.max(24, Math.round(pct))));
    };
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  };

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
      onSelectDoc={handleOpenDocument}
      onCloseDocTab={handleCloseDocTab}
      onImportDocument={handleImportDocument}
      onCreateTextExcerpt={handleCreateTextExcerpt}
      onCreateRegionExcerpt={handleCreateRegionExcerpt}
      onLocateCardInMindMap={handleLocateCardInMindMap}
      onInspectCard={handleInspectCard}
    />
  );

  const mindMapElement = (
    <MindMapPane
      snapshot={snapshot}
      selectedNodeId={selectedNodeId}
      pulseNodeId={pulseNodeId}
      locateRequestSeq={locateRequestSeq}
      showBacklinks={showBacklinks}
      showNotes={showNotes}
      hoistRootId={hoistRootId}
      onSelectNode={setSelectedNodeId}
      onMoveNode={(nodeId, x, y, commitUndo) =>
        setHistory((h) => moveMindMapNode(h, nodeId, x, y, commitUndo))
      }
      onToggleCollapse={(nodeId) => setHistory((h) => toggleNodeCollapse(h, nodeId))}
      onToggleBacklinks={() => setShowBacklinks((v) => !v)}
      onToggleNotes={() => setShowNotes((v) => !v)}
      onToggleHoist={setHoistRootId}
      onAutoTidyLayout={() => {
        setHistory((h) => applyAutoTidyLayout(h, showNotes, true));
        showToast('已完成无重叠自动排版');
      }}
      onAddChildNode={handleAddChildNode}
      onJumpToSource={handleJumpToSource}
      onInspectCard={handleInspectCard}
      onRemoveNodeFromMindMap={(nodeId) => {
        setHistory((h) => removeMindMapNode(h, nodeId));
        setSelectedNodeId(null);
        showToast('已移出脑图（卡片与原文锚点仍保留）');
      }}
    />
  );

  return (
    <div className="flex h-[100dvh] w-full flex-col bg-[#16171A] text-[#ECEEF2] overflow-hidden">
      {/* Compact Top App Bar (52px height — respects mobile 15% sticky cap with bottom nav) */}
      <header className="h-[52px] shrink-0 flex items-center justify-between gap-8 border-b border-white/[0.08] bg-[#1D1F23] px-3 sm:px-5">
        <span className="text-[15px] font-bold tracking-tight text-[#ECEEF2] whitespace-nowrap shrink-0">
          GlossGraph
        </span>

        {/* Desktop Workspace Mode Navigation Links (Clean Typography) */}
        <nav aria-label="视图切换" className="hidden lg:flex items-center gap-5 text-[13px] font-medium">
          {(
            [
              { id: 'split', label: '分栏精读' },
              { id: 'reader', label: '全屏文档' },
              { id: 'mindmap', label: '全屏脑图' },
              { id: 'cards', label: '卡片库' },
              { id: 'documents', label: '文档库' },
            ] as const
          ).map((item) => (
            <button
              key={item.id}
              type="button"
              onClick={() => setDesktopView(item.id)}
              className={`whitespace-nowrap shrink-0 py-1 transition-colors border-b-2 ${
                desktopView === item.id
                  ? 'border-[#0A84FF] text-[#ECEEF2]'
                  : 'border-transparent text-[#9CA3AF] hover:text-[#ECEEF2]'
              }`}
            >
              {item.label}
            </button>
          ))}
        </nav>

        {/* Primary Action Cluster */}
        <div className="flex items-center gap-1 shrink-0">
          <button
            type="button"
            aria-label="撤销"
            disabled={history.undoStack.length === 0}
            onClick={() => setHistory((h) => undoHistory(h))}
            className="inline-flex h-10 w-10 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2] disabled:opacity-35"
          >
            <Undo2 className="h-4 w-4" />
          </button>
          <button
            type="button"
            aria-label="重做"
            disabled={history.redoStack.length === 0}
            onClick={() => setHistory((h) => redoHistory(h))}
            className="inline-flex h-10 w-10 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2] disabled:opacity-35"
          >
            <Redo2 className="h-4 w-4" />
          </button>
          <button
            type="button"
            aria-label="全局检索"
            onClick={() => setCommandPaletteOpen(true)}
            className="inline-flex min-h-[38px] items-center gap-1.5 rounded-lg bg-[#25282E] px-3 text-xs font-medium text-[#ECEEF2] hover:bg-[#2E323A] border border-white/10 whitespace-nowrap shrink-0"
          >
            <Search className="h-3.5 w-3.5 text-[#9CA3AF]" />
            <span className="hidden sm:inline">检索</span>
          </button>
        </div>
      </header>

      {/* Main Adaptive Workspace Body */}
      <div className="flex flex-1 min-h-0 overflow-hidden">
        {/* Desktop Material 3 NavigationRail */}
        <aside
          aria-label="主导航栏"
          className="hidden lg:flex w-[64px] shrink-0 flex-col items-center gap-2 border-r border-white/[0.08] bg-[#1D1F23] py-3"
        >
          {(
            [
              { id: 'split', label: '分栏', Icon: Columns2 },
              { id: 'reader', label: '精读', Icon: BookOpen },
              { id: 'mindmap', label: '脑图', Icon: GitFork },
              { id: 'cards', label: '卡片', Icon: Layers },
              { id: 'documents', label: '文档', Icon: FolderOpen },
            ] as const
          ).map(({ id, label, Icon }) => {
            const active = desktopView === id;
            return (
              <button
                key={id}
                type="button"
                aria-label={label}
                onClick={() => setDesktopView(id)}
                className={`flex w-12 flex-col items-center justify-center gap-1 rounded-xl py-2 text-[11px] font-medium transition-colors ${
                  active
                    ? 'bg-[#0A84FF]/18 text-[#ECEEF2]'
                    : 'text-[#9CA3AF] hover:bg-white/[0.06] hover:text-[#ECEEF2]'
                }`}
              >
                <Icon className={`h-4 w-4 ${active ? 'text-[#0A84FF]' : ''}`} />
                <span>{label}</span>
              </button>
            );
          })}
        </aside>

        {/* Desktop Content Surface */}
        <main className="hidden lg:flex flex-1 min-w-0 min-h-0 overflow-hidden">
          {desktopView === 'split' && (
            <div className="flex flex-1 min-w-0 h-full overflow-hidden">
              <div style={{ width: `${splitPercent}%` }} className="h-full min-w-0">
                {readerElement}
              </div>
              <div
                role="separator"
                aria-orientation="vertical"
                aria-label="调整分栏宽度"
                onPointerDown={handleDividerPointerDown}
                onDoubleClick={() => setSplitPercent(50)}
                className="group relative w-[10px] -mx-[4px] z-20 cursor-col-resize flex items-center justify-center shrink-0"
              >
                <div className="h-full w-[1px] bg-white/10 group-hover:w-[2px] group-hover:bg-[#0A84FF] transition-all" />
              </div>
              <div className="flex-1 h-full min-w-0">{mindMapElement}</div>
            </div>
          )}
          {desktopView === 'reader' && <div className="flex-1 min-w-0 h-full">{readerElement}</div>}
          {desktopView === 'mindmap' && <div className="flex-1 min-w-0 h-full">{mindMapElement}</div>}
          {desktopView === 'cards' && (
            <div className="flex-1 min-w-0 h-full">
              <LibraryPane
                mode="cards"
                snapshot={snapshot}
                activeDocId={activeDocId}
                onOpenDocument={handleOpenDocument}
                onImportDocument={handleImportDocument}
                onDeleteDocument={handleDeleteDocument}
                onInspectCard={handleInspectCard}
                onLocateCardInMindMap={handleLocateCardInMindMap}
                onJumpToSource={handleJumpToSource}
                onCreateStandaloneCard={() => handleAddChildNode(null)}
              />
            </div>
          )}
          {desktopView === 'documents' && (
            <div className="flex-1 min-w-0 h-full">
              <LibraryPane
                mode="documents"
                snapshot={snapshot}
                activeDocId={activeDocId}
                onOpenDocument={handleOpenDocument}
                onImportDocument={handleImportDocument}
                onDeleteDocument={handleDeleteDocument}
                onInspectCard={handleInspectCard}
                onLocateCardInMindMap={handleLocateCardInMindMap}
                onJumpToSource={handleJumpToSource}
                onCreateStandaloneCard={() => handleAddChildNode(null)}
              />
            </div>
          )}
        </main>

        {/* Mobile Content Surface */}
        <main className="flex lg:hidden flex-1 min-w-0 min-h-0 overflow-hidden">
          {mobileTab === 'reader' && <div className="flex-1 min-w-0 h-full">{readerElement}</div>}
          {mobileTab === 'mindmap' && <div className="flex-1 min-w-0 h-full">{mindMapElement}</div>}
          {mobileTab === 'cards' && (
            <div className="flex-1 min-w-0 h-full">
              <LibraryPane
                mode="cards"
                snapshot={snapshot}
                activeDocId={activeDocId}
                onOpenDocument={handleOpenDocument}
                onImportDocument={handleImportDocument}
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
                onDeleteDocument={handleDeleteDocument}
                onInspectCard={handleInspectCard}
                onLocateCardInMindMap={handleLocateCardInMindMap}
                onJumpToSource={handleJumpToSource}
                onCreateStandaloneCard={() => handleAddChildNode(null)}
              />
            </div>
          )}
        </main>

        {/* Adaptive Card Inspector (Desktop 340px Drawer / Mobile Bottom Sheet) */}
        <CardInspectorSheet
          snapshot={snapshot}
          card={inspectedCard}
          open={inspectorOpen}
          onClose={() => setInspectorOpen(false)}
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
              showToast('已建立双向链接');
            } catch {
              showToast('该双向链接已存在');
            }
          }}
          onRemoveLink={(linkId) => {
            setHistory((h) => removeCardLink(h, linkId));
            showToast('已移除双向链接');
          }}
          onSelectOtherCard={(cardId) => setInspectedCardId(cardId)}
          onRemoveFromMindMap={(cardId) => {
            const node = Object.values(snapshot.mindMapNodes).find((n) => n.cardId === cardId);
            if (node) {
              setHistory((h) => removeMindMapNode(h, node.id));
              if (selectedNodeId === node.id) setSelectedNodeId(null);
              showToast('已移出脑图（保留卡片与原文锚点）');
            }
          }}
          onDeletePermanently={(cardId) => {
            setHistory((h) => deleteCardPermanently(h, cardId));
            setInspectorOpen(false);
            setInspectedCardId(null);
            setSelectedNodeId(null);
            showToast('已彻底删除卡片（可 Ctrl+Z 撤销）');
          }}
        />
      </div>

      {/* Mobile Material 3 Bottom Navigation Bar (60px height; total sticky 112px <= 13.3% of 844px) */}
      <nav
        aria-label="底部主导航"
        className="lg:hidden h-[60px] shrink-0 grid grid-cols-4 items-center border-t border-white/[0.08] bg-[#1D1F23]/95 backdrop-blur-md"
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
              className={`flex h-full min-h-[44px] flex-col items-center justify-center gap-0.5 text-[11px] font-medium transition-colors ${
                active ? 'text-[#0A84FF]' : 'text-[#9CA3AF]'
              }`}
            >
              <Icon className="h-5 w-5" />
              <span>{label}</span>
            </button>
          );
        })}
      </nav>

      {/* Command Palette Modal */}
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
          showToast('已完成无重叠自动排版');
        }}
      />

      {/* Quiet Transient Toast */}
      {toastMessage && (
        <div
          role="status"
          aria-live="polite"
          className="pointer-events-none fixed bottom-[72px] lg:bottom-5 left-1/2 z-50 -translate-x-1/2 rounded-xl bg-[#25282E] px-4 py-2 text-xs font-medium text-[#ECEEF2] shadow-xl border border-white/15 whitespace-nowrap"
        >
          {toastMessage}
        </div>
      )}
    </div>
  );
}

export default App;
