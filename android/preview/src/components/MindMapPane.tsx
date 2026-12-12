import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  LayoutGrid,
  Maximize2,
  GitBranch,
  FileText,
  Plus,
  ChevronRight,
  ChevronDown,
  BookOpen,
  Link2,
  Eye,
  EyeOff,
  Trash2,
  Target,
  Edit3,
} from 'lucide-react';
import {
  ANNOTATION_COLORS,
  MindMapNode,
  WorkspaceSnapshot,
  cardAllAnchorIds,
  cardCustomTitleTrimmed,
  cardResolvableSourceAnchor,
  cardSeqLabel,
} from '../core/types';
import {
  buildForestIndex,
  buildLinkIndex,
  computeVisibleNodeIds,
  estimateNodeSize,
} from '../core/layout';
import { MarkdownRenderer } from './MarkdownRenderer';
import { RegionCropPreview } from './RegionCropPreview';

interface MindMapPaneProps {
  snapshot: WorkspaceSnapshot;
  selectedNodeId: string | null;
  pulseNodeId: string | null;
  locateRequestSeq: number;
  showBacklinks: boolean;
  showNotes: boolean;
  hoistRootId: string | null;
  onSelectNode: (nodeId: string | null) => void;
  onMoveNode: (nodeId: string, x: number, y: number, commitUndo: boolean) => void;
  onToggleCollapse: (nodeId: string) => void;
  onToggleBacklinks: () => void;
  onToggleNotes: () => void;
  onToggleHoist: (nodeId: string | null) => void;
  onAutoTidyLayout: () => void;
  onAddChildNode: (parentNodeId: string | null) => void;
  onJumpToSource: (cardId: string) => void;
  onInspectCard: (cardId: string) => void;
  onRemoveNodeFromMindMap: (nodeId: string) => void;
}

export const MindMapPane: React.FC<MindMapPaneProps> = ({
  snapshot,
  selectedNodeId,
  pulseNodeId,
  locateRequestSeq,
  showBacklinks,
  showNotes,
  hoistRootId,
  onSelectNode,
  onMoveNode,
  onToggleCollapse,
  onToggleBacklinks,
  onToggleNotes,
  onToggleHoist,
  onAutoTidyLayout,
  onAddChildNode,
  onJumpToSource,
  onInspectCard,
  onRemoveNodeFromMindMap,
}) => {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [pan, setPan] = useState({ x: 32, y: 36 });
  const [zoom, setZoom] = useState(0.92);
  const [panning, setPanning] = useState<{ startX: number; startY: number; origX: number; origY: number } | null>(null);
  const [draggingNode, setDraggingNode] = useState<{
    nodeId: string;
    startClientX: number;
    startClientY: number;
    origX: number;
    origY: number;
    moved: boolean;
  } | null>(null);

  const forest = useMemo(() => buildForestIndex(snapshot), [snapshot]);
  const linkIndex = useMemo(() => buildLinkIndex(snapshot.cardLinks), [snapshot.cardLinks]);
  const visibleIds = useMemo(
    () => computeVisibleNodeIds(snapshot, hoistRootId),
    [snapshot, hoistRootId]
  );

  const visibleNodes = useMemo(
    () => Object.values(snapshot.mindMapNodes).filter((n) => visibleIds.has(n.id)),
    [snapshot.mindMapNodes, visibleIds]
  );

  const nodeSizes = useMemo(() => {
    const map: Record<string, { width: number; height: number }> = {};
    for (const n of visibleNodes) {
      const card = snapshot.cards[n.cardId];
      const primaryAnchor = card ? cardResolvableSourceAnchor(snapshot, card) : undefined;
      const hasVisualRegion =
        primaryAnchor?.payload.kind === 'Region' || Boolean(card?.detachedImageDataUrl);
      map[n.id] = estimateNodeSize(card, hasVisualRegion, showNotes);
    }
    return map;
  }, [visibleNodes, snapshot, showNotes]);

  const fitView = () => {
    const el = containerRef.current;
    if (!el || visibleNodes.length === 0) return;
    const rect = el.getBoundingClientRect();
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const n of visibleNodes) {
      const sz = nodeSizes[n.id] ?? { width: 236, height: 88 };
      minX = Math.min(minX, n.x);
      minY = Math.min(minY, n.y);
      maxX = Math.max(maxX, n.x + sz.width);
      maxY = Math.max(maxY, n.y + sz.height);
    }
    const contentW = Math.max(200, maxX - minX + 96);
    const contentH = Math.max(200, maxY - minY + 120);
    const nextZoom = Math.min(1.15, Math.max(0.45, Math.min(rect.width / contentW, rect.height / contentH)));
    const centerX = (minX + maxX) * 0.5;
    const centerY = (minY + maxY) * 0.5;
    setZoom(nextZoom);
    setPan({
      x: Math.round(rect.width * 0.5 - centerX * nextZoom),
      y: Math.round(rect.height * 0.5 - centerY * nextZoom),
    });
  };

  // Frame entire seed forest cleanly on first mount
  const didInitialFitRef = useRef(false);
  useEffect(() => {
    if (didInitialFitRef.current) return;
    didInitialFitRef.current = true;
    const raf = window.requestAnimationFrame(() => fitView());
    return () => window.cancelAnimationFrame(raf);
  }, []);

  // Center on located node when requested from Reader or Card Library
  useEffect(() => {
    if (locateRequestSeq === 0 || !selectedNodeId) return;
    const node = snapshot.mindMapNodes[selectedNodeId];
    const el = containerRef.current;
    if (!node || !el) return;
    const rect = el.getBoundingClientRect();
    const sz = nodeSizes[node.id] ?? { width: 236, height: 88 };
    const targetZoom = Math.max(zoom, 0.95);
    setZoom(targetZoom);
    setPan({
      x: Math.round(rect.width * 0.5 - (node.x + sz.width * 0.5) * targetZoom),
      y: Math.round(rect.height * 0.45 - (node.y + sz.height * 0.5) * targetZoom),
    });
  }, [locateRequestSeq]);

  const handleCanvasPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const target = e.target as HTMLElement;
    if (target.closest('[data-mindmap-node="true"]') || target.closest('[data-mindmap-ui="true"]')) {
      return;
    }
    e.currentTarget.setPointerCapture(e.pointerId);
    setPanning({
      startX: e.clientX,
      startY: e.clientY,
      origX: pan.x,
      origY: pan.y,
    });
    onSelectNode(null);
  };

  const handleCanvasPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (draggingNode) {
      const dx = (e.clientX - draggingNode.startClientX) / zoom;
      const dy = (e.clientY - draggingNode.startClientY) / zoom;
      if (Math.abs(dx) > 2 || Math.abs(dy) > 2) {
        setDraggingNode((prev) => (prev ? { ...prev, moved: true } : null));
      }
      onMoveNode(draggingNode.nodeId, Math.round(draggingNode.origX + dx), Math.round(draggingNode.origY + dy), false);
      return;
    }
    if (panning) {
      setPan({
        x: Math.round(panning.origX + (e.clientX - panning.startX)),
        y: Math.round(panning.origY + (e.clientY - panning.startY)),
      });
    }
  };

  const handleCanvasPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (draggingNode) {
      const dx = (e.clientX - draggingNode.startClientX) / zoom;
      const dy = (e.clientY - draggingNode.startClientY) / zoom;
      if (draggingNode.moved) {
        onMoveNode(
          draggingNode.nodeId,
          Math.round(draggingNode.origX + dx),
          Math.round(draggingNode.origY + dy),
          true
        );
      }
      setDraggingNode(null);
    }
    if (panning) {
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
      setPanning(null);
    }
  };

  const handleWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    const el = containerRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const pointerX = e.clientX - rect.left;
    const pointerY = e.clientY - rect.top;
    const factor = e.deltaY < 0 ? 1.09 : 0.92;
    const nextZoom = Math.min(2.2, Math.max(0.35, zoom * factor));
    const worldX = (pointerX - pan.x) / zoom;
    const worldY = (pointerY - pan.y) / zoom;
    setZoom(nextZoom);
    setPan({
      x: Math.round(pointerX - worldX * nextZoom),
      y: Math.round(pointerY - worldY * nextZoom),
    });
  };

  const nodeByCardId = useMemo(() => {
    const map: Record<string, MindMapNode> = {};
    for (const n of visibleNodes) {
      map[n.cardId] = n;
    }
    return map;
  }, [visibleNodes]);

  const selectedNode = selectedNodeId ? snapshot.mindMapNodes[selectedNodeId] : null;
  const selectedCard = selectedNode ? snapshot.cards[selectedNode.cardId] : null;

  return (
    <section
      aria-label="脑图森林画布"
      className="relative flex h-full flex-col bg-[#16171A] overflow-hidden"
    >
      {/* Compact Canvas Action Toolbar */}
      <div className="z-10 flex items-center justify-between gap-2 border-b border-white/[0.08] bg-[#1D1F23] px-3 py-2">
        <div className="flex min-w-0 flex-1 items-center gap-1.5 overflow-x-auto">
          <button
            type="button"
            onClick={onAutoTidyLayout}
            className="inline-flex min-h-[36px] items-center gap-1.5 rounded-lg bg-[#25282E] px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-[#2E323A] border border-white/[0.08] whitespace-nowrap shrink-0"
          >
            <LayoutGrid className="h-3.5 w-3.5 text-[#0A84FF]" />
            <span>自动排版</span>
          </button>
          <button
            type="button"
            onClick={fitView}
            className="inline-flex min-h-[36px] items-center gap-1.5 rounded-lg bg-[#25282E] px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-[#2E323A] border border-white/[0.08] whitespace-nowrap shrink-0"
          >
            <Maximize2 className="h-3.5 w-3.5" />
            <span>居中适图</span>
          </button>
          <button
            type="button"
            onClick={onToggleBacklinks}
            aria-pressed={showBacklinks}
            className={`inline-flex min-h-[36px] items-center gap-1.5 rounded-lg px-2.5 text-xs font-medium whitespace-nowrap shrink-0 border transition-colors ${
              showBacklinks
                ? 'bg-[#0A84FF]/15 text-[#ECEEF2] border-[#0A84FF]/50'
                : 'bg-[#25282E] text-[#9CA3AF] border-white/[0.08]'
            }`}
          >
            <GitBranch className="h-3.5 w-3.5" />
            <span>双链虚线</span>
          </button>
          <button
            type="button"
            onClick={onToggleNotes}
            aria-pressed={showNotes}
            className={`inline-flex min-h-[36px] items-center gap-1.5 rounded-lg px-2.5 text-xs font-medium whitespace-nowrap shrink-0 border transition-colors ${
              showNotes
                ? 'bg-[#0A84FF]/15 text-[#ECEEF2] border-[#0A84FF]/50'
                : 'bg-[#25282E] text-[#9CA3AF] border-white/[0.08]'
            }`}
          >
            {showNotes ? <Eye className="h-3.5 w-3.5" /> : <EyeOff className="h-3.5 w-3.5" />}
            <span>批注小框</span>
          </button>
          <button
            type="button"
            onClick={() => onAddChildNode(selectedNodeId)}
            className="inline-flex min-h-[36px] items-center gap-1.5 rounded-lg bg-[#0A84FF] px-2.5 text-xs font-medium text-white hover:bg-[#0070E0] whitespace-nowrap shrink-0"
          >
            <Plus className="h-3.5 w-3.5" />
            <span>{selectedNodeId ? '子节点' : '新卡片'}</span>
          </button>
        </div>

        <div className="hidden xl:flex items-center gap-1 shrink-0 text-xs text-[#9CA3AF]">
          <button
            type="button"
            aria-label="缩小画布"
            onClick={() => setZoom((z) => Math.max(0.35, Number((z - 0.1).toFixed(2))))}
            className="rounded px-2 py-1 hover:bg-white/10 hover:text-[#ECEEF2]"
          >
            −
          </button>
          <span className="font-mono-tabular w-11 text-center">{Math.round(zoom * 100)}%</span>
          <button
            type="button"
            aria-label="放大画布"
            onClick={() => setZoom((z) => Math.min(2.2, Number((z + 0.1).toFixed(2))))}
            className="rounded px-2 py-1 hover:bg-white/10 hover:text-[#ECEEF2]"
          >
            +
          </button>
        </div>
      </div>

      {/* Hoist Focus Banner */}
      {hoistRootId && snapshot.mindMapNodes[hoistRootId] && (
        <div className="z-10 flex items-center justify-between border-b border-[#0A84FF]/30 bg-[#0A84FF]/10 px-4 py-1.5 text-xs text-[#DCEBFF]">
          <span>分支专注模式：仅显示当前子树</span>
          <button
            type="button"
            onClick={() => onToggleHoist(null)}
            className="font-medium text-[#60A5FA] hover:underline"
          >
            退出专注
          </button>
        </div>
      )}

      {/* Infinite Dot-Grid Canvas */}
      <div
        ref={containerRef}
        data-testid="mindmap-canvas"
        onPointerDown={handleCanvasPointerDown}
        onPointerMove={handleCanvasPointerMove}
        onPointerUp={handleCanvasPointerUp}
        onWheel={handleWheel}
        className="relative flex-1 overflow-hidden touch-none cursor-grab active:cursor-grabbing"
        style={{
          backgroundImage: 'radial-gradient(rgba(255,255,255,0.11) 1px, transparent 1px)',
          backgroundSize: `${Math.max(14, Math.round(24 * zoom))}px ${Math.max(14, Math.round(24 * zoom))}px`,
          backgroundPosition: `${pan.x}px ${pan.y}px`,
        }}
      >
        {/* World Transform Layer */}
        <div
          className="absolute left-0 top-0 origin-top-left"
          style={{
            transform: `translate3d(${pan.x}px, ${pan.y}px, 0) scale(${zoom})`,
          }}
        >
          {/* SVG Edges Layer */}
          <svg
            className="pointer-events-none overflow-visible"
            width="1"
            height="1"
            style={{ position: 'absolute', left: 0, top: 0 }}
          >
            {/* Tree Parent-Child Bézier Curves */}
            {visibleNodes.map((node) => {
              if (!node.parentId || !visibleIds.has(node.parentId)) return null;
              const parent = snapshot.mindMapNodes[node.parentId];
              if (!parent) return null;
              const pSize = nodeSizes[parent.id] ?? { width: 236, height: 88 };
              const cSize = nodeSizes[node.id] ?? { width: 236, height: 88 };
              const x1 = parent.x + pSize.width;
              const y1 = parent.y + pSize.height * 0.5;
              const x2 = node.x;
              const y2 = node.y + cSize.height * 0.5;
              const midX = (x1 + x2) * 0.5;
              return (
                <path
                  key={`edge-${parent.id}-${node.id}`}
                  d={`M ${x1} ${y1} C ${midX} ${y1}, ${midX} ${y2}, ${x2} ${y2}`}
                  fill="none"
                  stroke="#70809A"
                  strokeWidth={2}
                  strokeLinecap="round"
                />
              );
            })}

            {/* Dashed Cross-Branch Bidirectional Links */}
            {showBacklinks &&
              Object.values(snapshot.cardLinks).map((link) => {
                const srcNode = nodeByCardId[link.sourceId];
                const dstNode = nodeByCardId[link.targetId];
                if (!srcNode || !dstNode) return null;
                const sSize = nodeSizes[srcNode.id] ?? { width: 236, height: 88 };
                const dSize = nodeSizes[dstNode.id] ?? { width: 236, height: 88 };
                const x1 = srcNode.x + sSize.width * 0.5;
                const y1 = srcNode.y + sSize.height * 0.5;
                const x2 = dstNode.x + dSize.width * 0.5;
                const y2 = dstNode.y + dSize.height * 0.5;
                const cx = (x1 + x2) * 0.5;
                const cy = Math.min(y1, y2) - 68;
                return (
                  <g key={link.id}>
                    <path
                      d={`M ${x1} ${y1} Q ${cx} ${cy} ${x2} ${y2}`}
                      fill="none"
                      stroke="#0A84FF"
                      strokeOpacity={0.72}
                      strokeWidth={1.75}
                      strokeDasharray="6 5"
                    />
                    {link.label && (
                      <text
                        x={cx}
                        y={cy + 26}
                        textAnchor="middle"
                        fontSize="11"
                        fill="#93C5FD"
                        className="select-none"
                      >
                        {link.label}
                      </text>
                    )}
                  </g>
                );
              })}
          </svg>

          {/* Draggable MindMap Cards */}
          {visibleNodes.map((node) => {
            const card = snapshot.cards[node.cardId];
            if (!card) return null;
            const customTitle = cardCustomTitleTrimmed(card);
            const resolvableAnchorIds = cardAllAnchorIds(card).filter((aid) => {
              const anc = snapshot.anchors[aid];
              return Boolean(anc && snapshot.documents[anc.docId]);
            });
            const primaryAnchor = cardResolvableSourceAnchor(snapshot, card);
            const isRegion = primaryAnchor?.payload.kind === 'Region';
            const colorMeta = card.color ? ANNOTATION_COLORS[card.color] : null;
            const isSelected = node.id === selectedNodeId;
            const isPulsing = node.id === pulseNodeId;
            const childIds = forest.childrenByParent[node.id] ?? [];
            const outCount = (linkIndex.outgoing[card.id] ?? []).length;
            const inCount = (linkIndex.incoming[card.id] ?? []).length;
            const linkCount = outCount + inCount;
            const sz = nodeSizes[node.id] ?? { width: 236, height: 88 };

            return (
              <div
                key={node.id}
                data-mindmap-node="true"
                data-testid={`mindmap-node-${card.seqNo}`}
                onPointerDown={(e) => {
                  e.stopPropagation();
                  if ((e.target as HTMLElement).closest('button')) return;
                  onSelectNode(node.id);
                  setDraggingNode({
                    nodeId: node.id,
                    startClientX: e.clientX,
                    startClientY: e.clientY,
                    origX: node.x,
                    origY: node.y,
                    moved: false,
                  });
                }}
                style={{
                  left: `${node.x}px`,
                  top: `${node.y}px`,
                  width: `${sz.width}px`,
                  borderColor: isSelected
                    ? '#0A84FF'
                    : colorMeta
                    ? colorMeta.borderRgba
                    : 'rgba(255,255,255,0.14)',
                }}
                className={`absolute rounded-xl bg-[#25282E] border transition-shadow select-none ${
                  isSelected
                    ? 'shadow-[0_0_0_2px_rgba(10,132,255,0.45),0_10px_28px_rgba(0,0,0,0.45)] z-20'
                    : 'shadow-[0_4px_14px_rgba(0,0,0,0.32)] hover:bg-[#292D34] z-10'
                } ${isPulsing ? 'animate-anchor-pulse' : ''}`}
              >
                <div className="p-3 space-y-2">
                  {/* Optional Custom Title (hidden when absent per GlossGraph design) */}
                  {customTitle && (
                    <div className="flex items-center justify-between gap-2">
                      <h3 className="text-[13px] font-semibold text-[#ECEEF2] truncate">
                        {customTitle}
                      </h3>
                      {colorMeta && (
                        <span
                          className="h-2.5 w-2.5 rounded-full shrink-0"
                          style={{ backgroundColor: colorMeta.hex }}
                          aria-label={colorMeta.nameZh}
                        />
                      )}
                    </div>
                  )}

                  {/* Real Region Screenshot Preview (or Preserved Screenshot after Source Doc Deleted) */}
                  {isRegion && primaryAnchor && primaryAnchor.payload.kind === 'Region' ? (
                    <RegionCropPreview
                      anchor={primaryAnchor}
                      document={snapshot.documents[primaryAnchor.docId]}
                      maxHeight={148}
                      fallbackWidth={212}
                    />
                  ) : card.detachedImageDataUrl ? (
                    <div className="relative overflow-hidden rounded-lg border border-white/[0.1] bg-[#16171A]">
                      <img
                        src={card.detachedImageDataUrl}
                        alt={card.detachedImageLabel ?? '已保留的截图摘录'}
                        className="block w-full h-auto object-contain bg-white"
                        style={{ maxHeight: 148 }}
                        draggable={false}
                      />
                    </div>
                  ) : null}

                  {/* Excerpt Body */}
                  {card.excerptText && (
                    <p className="text-[12.5px] leading-[1.52] text-[#D7DCE4] line-clamp-4">
                      {card.excerptText}
                    </p>
                  )}

                  {/* Inline Markdown Commentary Box */}
                  {showNotes && card.noteMarkdown.trim().length > 0 && (
                    <div className="rounded-lg bg-[#1D1F23] px-2.5 py-2 border border-white/[0.06]">
                      <MarkdownRenderer markdown={card.noteMarkdown} compact />
                    </div>
                  )}

                  {/* Quiet Unboxed Footer Metadata */}
                  <div className="flex items-center justify-between pt-0.5 text-[11px] text-[#8E96A4]">
                    <div className="flex items-center gap-1.5 font-mono-tabular">
                      <span>{cardSeqLabel(card)}</span>
                      {primaryAnchor ? (
                        <>
                          <span aria-hidden="true">·</span>
                          <span>P{primaryAnchor.pageIdx + 1}</span>
                        </>
                      ) : (
                        <>
                          <span aria-hidden="true">·</span>
                          <span className="text-[#6B7280]">无原文回溯</span>
                        </>
                      )}
                      {resolvableAnchorIds.length > 1 && (
                        <>
                          <span aria-hidden="true">·</span>
                          <span>{resolvableAnchorIds.length} 锚点</span>
                        </>
                      )}
                      {linkCount > 0 && (
                        <>
                          <span aria-hidden="true">·</span>
                          <span className="inline-flex items-center gap-0.5 text-[#93C5FD]">
                            <Link2 className="h-3 w-3" />
                            {linkCount}
                          </span>
                        </>
                      )}
                    </div>

                    <div className="flex items-center gap-1">
                      {primaryAnchor && (
                        <button
                          type="button"
                          aria-label={`回溯原文 ${cardSeqLabel(card)}`}
                          title={`回溯至第 ${primaryAnchor.pageIdx + 1} 页`}
                          onPointerDown={(e) => e.stopPropagation()}
                          onClick={(e) => {
                            e.stopPropagation();
                            onJumpToSource(card.id);
                          }}
                          className="inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-[11px] font-medium text-[#93C5FD] bg-[#0A84FF]/10 hover:bg-[#0A84FF]/25 hover:text-white transition-colors"
                        >
                          <BookOpen className="h-3 w-3" />
                          <span>回溯</span>
                        </button>
                      )}
                      <button
                        type="button"
                        aria-label={`编辑卡片 ${cardSeqLabel(card)}`}
                        title="编辑卡片详情"
                        onPointerDown={(e) => e.stopPropagation()}
                        onClick={(e) => {
                          e.stopPropagation();
                          onSelectNode(node.id);
                          onInspectCard(card.id);
                        }}
                        className="rounded p-1 text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2]"
                      >
                        <Edit3 className="h-3.5 w-3.5" />
                      </button>
                      {childIds.length > 0 && (
                        <button
                          type="button"
                          aria-label={node.collapsed ? `展开子节点 ${cardSeqLabel(card)}` : `折叠子节点 ${cardSeqLabel(card)}`}
                          onPointerDown={(e) => e.stopPropagation()}
                          onClick={(e) => {
                            e.stopPropagation();
                            onToggleCollapse(node.id);
                          }}
                          className="inline-flex items-center gap-0.5 rounded px-1 py-0.5 text-[10px] font-mono-tabular text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2]"
                        >
                          {node.collapsed ? (
                            <>
                              <ChevronRight className="h-3 w-3" />
                              <span>{childIds.length}</span>
                            </>
                          ) : (
                            <ChevronDown className="h-3 w-3" />
                          )}
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              </div>
            );
          })}
        </div>

        {/* Contextual Selection Action Dock (Thumb-Zone Ergonomic) */}
        {selectedNode && selectedCard && (
          <div
            data-mindmap-ui="true"
            onPointerDown={(e) => e.stopPropagation()}
            className="pointer-events-auto absolute bottom-3 left-1/2 z-30 flex -translate-x-1/2 items-center gap-1 rounded-2xl bg-[#25282E]/95 backdrop-blur-md px-2 py-1.5 shadow-xl border border-white/15 max-w-[94%] overflow-x-auto"
          >
            {Boolean(cardResolvableSourceAnchor(snapshot, selectedCard)) && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  onJumpToSource(selectedCard.id);
                }}
                className="inline-flex min-h-[38px] items-center gap-1.5 rounded-xl bg-[#0A84FF] px-3 text-xs font-medium text-white hover:bg-[#0070E0] whitespace-nowrap shrink-0"
              >
                <BookOpen className="h-3.5 w-3.5" />
                <span>回溯原文</span>
              </button>
            )}
            <button
              type="button"
              onClick={() => onInspectCard(selectedCard.id)}
              className="inline-flex min-h-[38px] items-center gap-1.5 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 whitespace-nowrap shrink-0"
            >
              <FileText className="h-3.5 w-3.5" />
              <span>批注与双链</span>
            </button>
            <button
              type="button"
              onClick={() => onAddChildNode(selectedNode.id)}
              className="inline-flex min-h-[38px] items-center gap-1.5 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 whitespace-nowrap shrink-0"
            >
              <Plus className="h-3.5 w-3.5" />
              <span>加子节点</span>
            </button>
            <button
              type="button"
              onClick={() =>
                onToggleHoist(hoistRootId === selectedNode.id ? null : selectedNode.id)
              }
              className="inline-flex min-h-[38px] items-center gap-1.5 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 whitespace-nowrap shrink-0"
            >
              <Target className="h-3.5 w-3.5" />
              <span>{hoistRootId === selectedNode.id ? '退出专注' : '专注分支'}</span>
            </button>
            <button
              type="button"
              aria-label="移出脑图"
              onClick={() => onRemoveNodeFromMindMap(selectedNode.id)}
              className="inline-flex min-h-[38px] items-center gap-1 rounded-xl px-2.5 text-xs font-medium text-[#F87171] hover:bg-[#E55353]/15 whitespace-nowrap shrink-0"
            >
              <Trash2 className="h-3.5 w-3.5" />
              <span>移出脑图</span>
            </button>
          </div>
        )}
      </div>
    </section>
  );
};
