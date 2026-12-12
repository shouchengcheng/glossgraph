import React, { useEffect, useRef, useState } from 'react';
import {
  Crop,
  Highlighter,
  Underline,
  LocateFixed,
  Plus,
  X,
  FileText,
  Edit3,
  Upload,
} from 'lucide-react';
import {
  ANNOTATION_COLORS,
  ANNOTATION_COLOR_LIST,
  Anchor,
  AnnotationColor,
  AnnotationStyleKind,
  Card,
  DocumentPassage,
  FORMAT_BADGE,
  GlossDocument,
  NormRect,
  WorkspaceSnapshot,
  cardAllAnchorIds,
  cardDisplayLabel,
} from '../core/types';
import { capturePageRegionDataUrl } from '../core/regionCrop';
import { importFileToDocument } from '../core/documentImport';

interface ReaderPaneProps {
  snapshot: WorkspaceSnapshot;
  activeDoc: GlossDocument | null;
  openDocIds: string[];
  focusedAnchorId: string | null;
  jumpRequestSeq: number;
  pulseAnchorId: string | null;
  onSelectDoc: (docId: string) => void;
  onCloseDocTab: (docId: string) => void;
  onImportDocument: (doc: GlossDocument) => void;
  onCreateTextExcerpt: (params: {
    docId: string;
    pageIdx: number;
    passageId: string;
    normRect: NormRect;
    style: AnnotationStyleKind;
    color: AnnotationColor;
    excerptText: string;
  }) => void;
  onCreateRegionExcerpt: (params: {
    docId: string;
    pageIdx: number;
    normRect: NormRect;
    color: AnnotationColor;
    previewLabel: string;
    cropImageDataUrl?: string;
    pageAspectRatio?: number;
  }) => void;
  onLocateCardInMindMap: (cardId: string) => void;
  onInspectCard: (cardId: string) => void;
}

interface PendingSelection {
  docId: string;
  pageIdx: number;
  passage: DocumentPassage;
}

interface DragCropState {
  pageIdx: number;
  startX: number;
  startY: number;
  curX: number;
  curY: number;
}

export const ReaderPane: React.FC<ReaderPaneProps> = ({
  snapshot,
  activeDoc,
  openDocIds,
  focusedAnchorId,
  jumpRequestSeq,
  pulseAnchorId,
  onSelectDoc,
  onCloseDocTab,
  onImportDocument,
  onCreateTextExcerpt,
  onCreateRegionExcerpt,
  onLocateCardInMindMap,
  onInspectCard,
}) => {
  const [regionMode, setRegionMode] = useState(false);
  const [activeColor, setActiveColor] = useState<AnnotationColor>('Yellow');
  const [activeStyle, setActiveStyle] = useState<AnnotationStyleKind>('Highlight');
  const [pendingSelection, setPendingSelection] = useState<PendingSelection | null>(null);
  const [selectedAnchorId, setSelectedAnchorId] = useState<string | null>(null);
  const [dragCrop, setDragCrop] = useState<DragCropState | null>(null);
  const [zoomPercent, setZoomPercent] = useState(100);

  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const pageRefs = useRef<Record<number, HTMLElement | null>>({});
  const anchorRefs = useRef<Record<string, HTMLElement | null>>({});
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const handleImportFiles = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const files = e.target.files ? Array.from(e.target.files) : [];
    for (const file of files) {
      const doc = await importFileToDocument(file);
      onImportDocument(doc);
    }
    e.target.value = '';
  };

  useEffect(() => {
    if (!focusedAnchorId || jumpRequestSeq === 0) return;
    const anchor = snapshot.anchors[focusedAnchorId];
    if (!anchor || anchor.docId !== activeDoc?.id) return;
    setSelectedAnchorId(focusedAnchorId);

    let raf2 = 0;
    const raf1 = window.requestAnimationFrame(() => {
      raf2 = window.requestAnimationFrame(() => {
        const container = scrollContainerRef.current;
        if (!container || container.clientHeight === 0) return;
        const target = anchorRefs.current[focusedAnchorId] ?? pageRefs.current[anchor.pageIdx];
        if (!target) return;
        const containerRect = container.getBoundingClientRect();
        const targetRect = target.getBoundingClientRect();
        const desiredTop =
          container.scrollTop +
          (targetRect.top - containerRect.top) -
          Math.max(48, (containerRect.height - targetRect.height) * 0.35);
        container.scrollTo({
          top: Math.max(0, Math.round(desiredTop)),
          behavior: 'smooth',
        });
      });
    });

    return () => {
      window.cancelAnimationFrame(raf1);
      if (raf2) window.cancelAnimationFrame(raf2);
    };
  }, [focusedAnchorId, jumpRequestSeq, activeDoc?.id, snapshot.anchors]);

  // Clear stale pending selection when switching documents
  useEffect(() => {
    setPendingSelection(null);
    setDragCrop(null);
  }, [activeDoc?.id]);

  const anchorsForDoc = activeDoc
    ? Object.values(snapshot.anchors).filter((a) => a.docId === activeDoc.id)
    : [];

  const findCardForAnchor = (anchorId: string): Card | undefined =>
    Object.values(snapshot.cards).find((c) => cardAllAnchorIds(c).includes(anchorId));

  const handleCropPointerDown = (
    e: React.PointerEvent<HTMLElement>,
    pageIdx: number
  ) => {
    if (!regionMode) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const nx = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
    const ny = Math.min(1, Math.max(0, (e.clientY - rect.top) / rect.height));
    e.currentTarget.setPointerCapture(e.pointerId);
    setDragCrop({ pageIdx, startX: nx, startY: ny, curX: nx, curY: ny });
  };

  const handleCropPointerMove = (e: React.PointerEvent<HTMLElement>) => {
    if (!dragCrop) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const nx = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
    const ny = Math.min(1, Math.max(0, (e.clientY - rect.top) / rect.height));
    setDragCrop((prev) => (prev ? { ...prev, curX: nx, curY: ny } : null));
  };

  const handleCropPointerUp = async (e: React.PointerEvent<HTMLElement>) => {
    if (!dragCrop || !activeDoc) return;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    const pageEl = pageRefs.current[dragCrop.pageIdx] ?? e.currentTarget;
    const minX = Math.min(dragCrop.startX, dragCrop.curX);
    const minY = Math.min(dragCrop.startY, dragCrop.curY);
    const width = Math.abs(dragCrop.curX - dragCrop.startX);
    const height = Math.abs(dragCrop.curY - dragCrop.startY);
    const pageIdx = dragCrop.pageIdx;
    const docId = activeDoc.id;
    const docTitle = activeDoc.title;
    const page = activeDoc.pages[pageIdx];
    const normRect: NormRect = { x: minX, y: minY, width, height };
    setDragCrop(null);

    if (width >= 0.04 && height >= 0.03) {
      const captured = pageEl ? await capturePageRegionDataUrl(pageEl, normRect) : null;

      // Determine the most accurate label based on what actually lies inside the crop box
      let previewLabel: string | undefined;
      if (pageEl) {
        const pageRect = pageEl.getBoundingClientRect();
        const cropLeft = pageRect.left + minX * pageRect.width;
        const cropTop = pageRect.top + minY * pageRect.height;
        const cropRight = cropLeft + width * pageRect.width;
        const cropBottom = cropTop + height * pageRect.height;

        const diagEls = Array.from(pageEl.querySelectorAll<HTMLElement>('[data-diagram-title]'));
        for (const el of diagEls) {
          const r = el.getBoundingClientRect();
          if (cropLeft < r.right && r.left < cropRight && cropTop < r.bottom && r.top < cropBottom) {
            previewLabel = el.dataset.diagramTitle;
            break;
          }
        }
        if (!previewLabel) {
          const passageEls = Array.from(pageEl.querySelectorAll<HTMLElement>('[data-passage-text]'));
          for (const el of passageEls) {
            const r = el.getBoundingClientRect();
            if (cropLeft < r.right && r.left < cropRight && cropTop < r.bottom && r.top < cropBottom) {
              const txt = el.dataset.passageText?.trim();
              if (txt) {
                previewLabel = txt.length > 26 ? `${txt.slice(0, 26)}…` : txt;
                break;
              }
            }
          }
        }
      }

      if (!previewLabel) {
        const matchedDiagram = page?.diagrams?.find(
          (d) =>
            minX < d.normRect.x + d.normRect.width &&
            d.normRect.x < minX + width &&
            minY < d.normRect.y + d.normRect.height &&
            d.normRect.y < minY + height
        );
        previewLabel =
          matchedDiagram?.title ??
          `${docTitle.slice(0, 18)} · 第 ${pageIdx + 1} 页区域截图`;
      }

      onCreateRegionExcerpt({
        docId,
        pageIdx,
        normRect,
        color: activeColor,
        previewLabel,
        cropImageDataUrl: captured?.dataUrl,
        pageAspectRatio: captured?.pageAspectRatio,
      });
      setRegionMode(false);
    }
  };

  if (!activeDoc) {
    return (
      <div className="flex h-full flex-col items-center justify-center bg-[#16171A] px-6 text-center">
        <input
          ref={fileInputRef}
          type="file"
          multiple
          accept=".pdf,.md,.markdown,.txt,.png,.jpg,.jpeg,.webp,.epub"
          onChange={handleImportFiles}
          className="hidden"
        />
        <FileText className="mb-3 h-8 w-8 text-[#6B7280]" />
        <h2 className="text-base font-semibold text-[#ECEEF2]">未打开文档</h2>
        <p className="mt-1 max-w-xs text-sm text-[#9CA3AF]">
          从左侧或底部「文档」库选择已有文档，或直接导入本地 PDF、Markdown、TXT、图片开始精读。
        </p>
        <button
          type="button"
          onClick={() => fileInputRef.current?.click()}
          className="mt-4 inline-flex min-h-[40px] items-center gap-1.5 rounded-xl bg-[#0A84FF] px-4 text-xs font-medium text-white hover:bg-[#0070E0]"
        >
          <Upload className="h-3.5 w-3.5" />
          <span>导入本地文档</span>
        </button>
      </div>
    );
  }

  return (
    <section
      aria-label="文档精读视图"
      className="flex h-full flex-col bg-[#16171A] overflow-hidden"
    >
      <input
        ref={fileInputRef}
        type="file"
        multiple
        accept=".pdf,.md,.markdown,.txt,.png,.jpg,.jpeg,.webp,.epub"
        onChange={handleImportFiles}
        className="hidden"
      />
      {/* Opened Document Tabs + Reader Toolbar */}
      <div className="flex flex-col border-b border-white/[0.08] bg-[#1D1F23]">
        {openDocIds.length > 0 && (
          <div className="flex items-center gap-1 overflow-x-auto px-2 pt-1.5 border-b border-white/[0.06]">
            {openDocIds.map((id) => {
              const doc = snapshot.documents[id];
              if (!doc) return null;
              const isActive = doc.id === activeDoc.id;
              return (
                <div
                  key={doc.id}
                  className={`group flex items-center gap-1.5 rounded-t-lg px-2.5 py-1.5 text-xs transition-colors shrink-0 ${
                    isActive
                      ? 'bg-[#25282E] text-[#ECEEF2] border-t border-x border-white/10'
                      : 'text-[#9CA3AF] hover:text-[#ECEEF2] hover:bg-white/[0.04]'
                  }`}
                >
                  <button
                    type="button"
                    onClick={() => onSelectDoc(doc.id)}
                    className="flex items-center gap-1.5 whitespace-nowrap max-w-[160px] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0A84FF] rounded"
                  >
                    <span className="font-mono-tabular text-[10px] text-[#9CA3AF]">
                      {FORMAT_BADGE[doc.format]}
                    </span>
                    <span className="truncate font-medium">{doc.title}</span>
                  </button>
                  {openDocIds.length > 1 && (
                    <button
                      type="button"
                      aria-label={`关闭标签 ${doc.title}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        onCloseDocTab(doc.id);
                      }}
                      className="rounded p-0.5 text-[#6B7280] hover:bg-white/10 hover:text-[#ECEEF2]"
                    >
                      <X className="h-3 w-3" />
                    </button>
                  )}
                </div>
              );
            })}
            <button
              type="button"
              aria-label="导入新文档"
              title="导入本地文档（PDF / MD / TXT / 图片）"
              onClick={() => fileInputRef.current?.click()}
              className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2] mb-1"
            >
              <Plus className="h-3.5 w-3.5" />
            </button>
          </div>
        )}

        <div className="flex items-center justify-between gap-2 px-3 py-2">
          <div className="flex min-w-0 flex-1 items-center gap-1.5 overflow-x-auto">
            <button
              type="button"
              onClick={() => {
                setRegionMode(false);
                setActiveStyle('Highlight');
              }}
              aria-pressed={!regionMode && activeStyle === 'Highlight'}
              className={`inline-flex min-h-[36px] items-center gap-1.5 rounded-lg px-2.5 text-xs font-medium whitespace-nowrap shrink-0 transition-colors ${
                !regionMode && activeStyle === 'Highlight'
                  ? 'bg-[#0A84FF]/20 text-[#ECEEF2] border border-[#0A84FF]/60'
                  : 'bg-[#25282E] text-[#9CA3AF] hover:text-[#ECEEF2] border border-white/[0.08]'
              }`}
            >
              <Highlighter className="h-3.5 w-3.5" />
              <span>文本高亮</span>
            </button>
            <button
              type="button"
              onClick={() => {
                setRegionMode(false);
                setActiveStyle('Underline');
              }}
              aria-pressed={!regionMode && activeStyle === 'Underline'}
              className={`inline-flex min-h-[36px] items-center gap-1.5 rounded-lg px-2.5 text-xs font-medium whitespace-nowrap shrink-0 transition-colors ${
                !regionMode && activeStyle === 'Underline'
                  ? 'bg-[#0A84FF]/20 text-[#ECEEF2] border border-[#0A84FF]/60'
                  : 'bg-[#25282E] text-[#9CA3AF] hover:text-[#ECEEF2] border border-white/[0.08]'
              }`}
            >
              <Underline className="h-3.5 w-3.5" />
              <span>下划线</span>
            </button>
            <button
              type="button"
              onClick={() => {
                setRegionMode((prev) => !prev);
                setPendingSelection(null);
              }}
              aria-pressed={regionMode}
              className={`inline-flex min-h-[36px] items-center gap-1.5 rounded-lg px-2.5 text-xs font-medium whitespace-nowrap shrink-0 transition-colors ${
                regionMode
                  ? 'bg-[#0A84FF] text-white'
                  : 'bg-[#25282E] text-[#9CA3AF] hover:text-[#ECEEF2] border border-white/[0.08]'
              }`}
            >
              <Crop className="h-3.5 w-3.5" />
              <span>{regionMode ? '拖拽框选区域中' : '框选截图'}</span>
            </button>

            <div className="ml-1 flex items-center gap-1.5 pl-2 border-l border-white/10">
              {ANNOTATION_COLOR_LIST.map((col) => {
                const meta = ANNOTATION_COLORS[col];
                const selected = activeColor === col;
                return (
                  <button
                    key={col}
                    type="button"
                    aria-label={`选择批注颜色 ${meta.nameZh}`}
                    onClick={() => setActiveColor(col)}
                    className={`h-6 w-6 rounded-full flex items-center justify-center transition-transform ${
                      selected ? 'ring-2 ring-white ring-offset-2 ring-offset-[#1D1F23] scale-105' : 'opacity-80 hover:opacity-100'
                    }`}
                    style={{ backgroundColor: meta.hex }}
                  />
                );
              })}
            </div>
          </div>

          <div className="hidden xl:flex items-center gap-1 shrink-0 text-xs text-[#9CA3AF]">
            <button
              type="button"
              aria-label="缩小页面"
              onClick={() => setZoomPercent((z) => Math.max(75, z - 10))}
              className="rounded px-2 py-1 hover:bg-white/10 hover:text-[#ECEEF2]"
            >
              −
            </button>
            <span className="font-mono-tabular w-10 text-center">{zoomPercent}%</span>
            <button
              type="button"
              aria-label="放大页面"
              onClick={() => setZoomPercent((z) => Math.min(130, z + 10))}
              className="rounded px-2 py-1 hover:bg-white/10 hover:text-[#ECEEF2]"
            >
              +
            </button>
          </div>
        </div>
      </div>

      {/* Continuous Virtual Scroll Paper Pages */}
      <div
        ref={scrollContainerRef}
        data-testid="reader-scroll-container"
        className="flex-1 overflow-y-auto px-3 py-4 sm:px-6 sm:py-6"
        onClick={() => {
          setPendingSelection(null);
          setSelectedAnchorId(null);
        }}
      >
        <div
          className="mx-auto flex flex-col gap-5 transition-all duration-150"
          style={{ maxWidth: `${Math.round(640 * (zoomPercent / 100))}px` }}
        >
          {activeDoc.pages.map((page) => {
            const pageAnchors = anchorsForDoc.filter((a) => a.pageIdx === page.pageIdx);
            const regionAnchors = pageAnchors.filter((a) => a.payload.kind === 'Region');

            return (
              <article
                key={page.pageIdx}
                ref={(el) => {
                  pageRefs.current[page.pageIdx] = el;
                }}
                aria-label={`${activeDoc.title} 第 ${page.pageIdx + 1} 页`}
                className={`relative rounded-xl bg-white text-[#181B20] shadow-[0_6px_24px_rgba(0,0,0,0.4)] border border-[#D0D5DD] overflow-hidden select-none ${
                  regionMode ? 'cursor-crosshair touch-none' : ''
                }`}
                onPointerDown={(e) => handleCropPointerDown(e, page.pageIdx)}
                onPointerMove={handleCropPointerMove}
                onPointerUp={handleCropPointerUp}
              >
                {/* Page Header Metadata */}
                <div className="flex items-center justify-between border-b border-[#EAECF0] px-5 py-3 text-[11px] text-[#667085] sm:px-8">
                  <span className="truncate">{page.headerNote ?? activeDoc.title}</span>
                  <span className="font-mono-tabular shrink-0 ml-3">
                    {page.pageIdx + 1} / {activeDoc.pageCount}
                  </span>
                </div>

                {/* Page Body */}
                <div className="relative px-5 py-6 sm:px-8 sm:py-7 space-y-4 font-serif-reader">
                  {page.imageDataUrl && (
                    <div className="overflow-hidden rounded-lg border border-[#E4E7EC] bg-[#F9FAFB]">
                      <img
                        src={page.imageDataUrl}
                        alt={activeDoc.title}
                        referrerPolicy="no-referrer"
                        className="w-full h-auto object-contain max-h-[420px]"
                      />
                    </div>
                  )}

                  {page.passages.map((passage) => {
                    const boundAnchor = pageAnchors.find(
                      (a) => a.payload.kind === 'Text' && a.payload.passageId === passage.id
                    );
                    const boundCard = boundAnchor ? findCardForAnchor(boundAnchor.id) : undefined;
                    const isSelectedPassage =
                      pendingSelection?.docId === activeDoc.id &&
                      pendingSelection?.passage.id === passage.id;
                    const isPulsing = boundAnchor && pulseAnchorId === boundAnchor.id;
                    const isAnchorFocused = boundAnchor && selectedAnchorId === boundAnchor.id;
                    const anchorColorMeta =
                      boundAnchor && ANNOTATION_COLORS[boundAnchor.payload.color];
                    const isUnderline =
                      boundAnchor?.payload.kind === 'Text' &&
                      boundAnchor.payload.style === 'Underline';

                    return (
                      <div
                        key={passage.id}
                        ref={(el) => {
                          if (boundAnchor) {
                            anchorRefs.current[boundAnchor.id] = el;
                          }
                        }}
                        className="relative"
                      >
                        <button
                          type="button"
                          disabled={regionMode}
                          data-passage-text={passage.text}
                          onClick={(e) => {
                            e.stopPropagation();
                            if (regionMode) return;
                            if (boundAnchor) {
                              setPendingSelection(null);
                              setSelectedAnchorId(boundAnchor.id);
                            } else {
                              setSelectedAnchorId(null);
                              setPendingSelection({
                                docId: activeDoc.id,
                                pageIdx: page.pageIdx,
                                passage,
                              });
                            }
                          }}
                          className={`w-full text-left rounded-md px-2 py-1.5 transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0A84FF] ${
                            passage.heading
                              ? 'text-[17px] sm:text-[19px] font-semibold tracking-tight text-[#101828]'
                              : 'text-[15px] leading-[1.72] text-[#24292F]'
                          } ${
                            !boundAnchor && !regionMode
                              ? 'hover:bg-[#0A84FF]/[0.07]'
                              : ''
                          } ${
                            isSelectedPassage
                              ? 'ring-2 ring-[#0A84FF] bg-[#0A84FF]/10'
                              : ''
                          } ${isPulsing ? 'animate-anchor-pulse ring-2 ring-[#0A84FF]' : ''}`}
                          style={
                            boundAnchor && anchorColorMeta
                              ? isUnderline
                                ? {
                                    borderBottom: `2.5px solid ${anchorColorMeta.hex}`,
                                    borderRadius: '2px',
                                    backgroundColor: isAnchorFocused
                                      ? anchorColorMeta.fillRgba
                                      : 'transparent',
                                  }
                                : {
                                    backgroundColor: anchorColorMeta.fillRgba,
                                  }
                              : undefined
                          }
                        >
                          {passage.text}
                        </button>

                        {/* Compact Floating Action Popover for New Excerpt (positioned outside passage) */}
                        {isSelectedPassage && (
                          <div
                            onClick={(e) => e.stopPropagation()}
                            className="relative z-30 mt-2 flex flex-wrap items-center justify-between gap-2 rounded-xl bg-[#25282E] px-3 py-2 text-xs text-[#ECEEF2] shadow-lg border border-white/15"
                          >
                            <div className="flex items-center gap-1.5">
                              {ANNOTATION_COLOR_LIST.map((col) => {
                                const m = ANNOTATION_COLORS[col];
                                return (
                                  <button
                                    key={col}
                                    type="button"
                                    aria-label={`摘录颜色 ${m.nameZh}`}
                                    onClick={() => setActiveColor(col)}
                                    className={`h-6 w-6 rounded-full ${
                                      activeColor === col
                                        ? 'ring-2 ring-white ring-offset-2 ring-offset-[#25282E]'
                                        : 'opacity-80'
                                    }`}
                                    style={{ backgroundColor: m.hex }}
                                  />
                                );
                              })}
                            </div>
                            <div className="flex items-center gap-1.5">
                              <button
                                type="button"
                                onClick={() => {
                                  onCreateTextExcerpt({
                                    docId: activeDoc.id,
                                    pageIdx: page.pageIdx,
                                    passageId: passage.id,
                                    normRect: passage.normRect,
                                    style: activeStyle,
                                    color: activeColor,
                                    excerptText: passage.text,
                                  });
                                  setPendingSelection(null);
                                }}
                                className="inline-flex min-h-[36px] items-center gap-1.5 rounded-lg bg-[#0A84FF] px-3 text-xs font-medium text-white hover:bg-[#0070E0] whitespace-nowrap"
                              >
                                <Plus className="h-3.5 w-3.5" />
                                <span>摘录入图</span>
                              </button>
                              <button
                                type="button"
                                aria-label="取消选择"
                                onClick={() => setPendingSelection(null)}
                                className="inline-flex min-h-[36px] items-center justify-center rounded-lg px-2 text-[#9CA3AF] hover:bg-white/10 hover:text-white"
                              >
                                <X className="h-3.5 w-3.5" />
                              </button>
                            </div>
                          </div>
                        )}

                        {/* Compact Floating Popover for Existing Anchor -> Locate in MindMap */}
                        {isAnchorFocused && boundCard && (
                          <div
                            onClick={(e) => e.stopPropagation()}
                            className="relative z-30 mt-2 flex flex-wrap items-center justify-between gap-2 rounded-xl bg-[#25282E] px-3 py-2 text-xs text-[#ECEEF2] shadow-lg border border-white/15"
                          >
                            <span className="truncate font-medium text-[#D1D5DB]">
                              已关联卡片 {cardDisplayLabel(boundCard)}
                            </span>
                            <div className="flex items-center gap-1.5">
                              <button
                                type="button"
                                onClick={() => {
                                  onLocateCardInMindMap(boundCard.id);
                                  setSelectedAnchorId(null);
                                }}
                                className="inline-flex min-h-[36px] items-center gap-1.5 rounded-lg bg-[#0A84FF] px-3 text-xs font-medium text-white hover:bg-[#0070E0] whitespace-nowrap"
                              >
                                <LocateFixed className="h-3.5 w-3.5" />
                                <span>定位脑图</span>
                              </button>
                              <button
                                type="button"
                                onClick={() => {
                                  onInspectCard(boundCard.id);
                                  setSelectedAnchorId(null);
                                }}
                                className="inline-flex min-h-[36px] items-center gap-1 rounded-lg bg-white/10 px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/15 whitespace-nowrap"
                              >
                                <Edit3 className="h-3.5 w-3.5" />
                                <span>详情</span>
                              </button>
                            </div>
                          </div>
                        )}
                      </div>
                    );
                  })}

                  {/* Embedded Academic Figure Diagrams (selectable by Region Crop) */}
                  {page.diagrams?.map((diag) => (
                    <div
                      key={diag.id}
                      data-diagram-title={diag.title}
                      className="rounded-lg border border-[#D0D5DD] bg-[#F8FAFC] p-4 font-sans"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-xs font-semibold text-[#1D2939]">
                          {diag.title}
                        </span>
                        <span className="font-mono-tabular text-[11px] text-[#667085]">
                          Normalized Vector Diagram
                        </span>
                      </div>
                      <svg
                        viewBox="0 0 520 96"
                        className="mt-3 w-full h-24 rounded bg-white border border-[#EAECF0]"
                        role="img"
                        aria-label={diag.title}
                      >
                        <defs>
                          <marker
                            id={`arrow-${diag.id}`}
                            markerWidth="8"
                            markerHeight="8"
                            refX="6"
                            refY="3"
                            orient="auto"
                          >
                            <path d="M0,0 L0,6 L6,3 z" fill={diag.accentHex} />
                          </marker>
                        </defs>
                        <rect x="16" y="24" width="102" height="48" rx="8" fill="#F1F5F9" stroke={diag.accentHex} strokeWidth="1.5" />
                        <text x="67" y="45" textAnchor="middle" fontSize="11" fontWeight="600" fill="#1E293B">Document</text>
                        <text x="67" y="60" textAnchor="middle" fontSize="9" fill="#64748B">PDF / MD / IMG</text>

                        <line x1="118" y1="48" x2="150" y2="48" stroke={diag.accentHex} strokeWidth="1.5" markerEnd={`url(#arrow-${diag.id})`} />

                        <rect x="152" y="24" width="102" height="48" rx="8" fill="#EFF6FF" stroke={diag.accentHex} strokeWidth="1.5" />
                        <text x="203" y="45" textAnchor="middle" fontSize="11" fontWeight="600" fill="#1E293B">Anchor</text>
                        <text x="203" y="60" textAnchor="middle" fontSize="9" fill="#64748B">[0,1] × [0,1]</text>

                        <line x1="254" y1="48" x2="286" y2="48" stroke={diag.accentHex} strokeWidth="1.5" markerEnd={`url(#arrow-${diag.id})`} />

                        <rect x="288" y="24" width="96" height="48" rx="8" fill="#F0FDF4" stroke="#5EB87A" strokeWidth="1.5" />
                        <text x="336" y="45" textAnchor="middle" fontSize="11" fontWeight="600" fill="#1E293B">Card</text>
                        <text x="336" y="60" textAnchor="middle" fontSize="9" fill="#64748B">1 : N Anchors</text>

                        <line x1="384" y1="48" x2="414" y2="48" stroke="#5EB87A" strokeWidth="1.5" markerEnd={`url(#arrow-${diag.id})`} />

                        <rect x="416" y="24" width="88" height="48" rx="8" fill="#FAF5FF" stroke="#A484D9" strokeWidth="1.5" />
                        <text x="460" y="45" textAnchor="middle" fontSize="11" fontWeight="600" fill="#1E293B">Forest</text>
                        <text x="460" y="60" textAnchor="middle" fontSize="9" fill="#64748B">MindMap + Links</text>
                      </svg>
                      <p className="mt-2 text-xs text-[#475467]">{diag.subtitle}</p>
                    </div>
                  ))}
                </div>

                {/* Normalized Region Excerpt Overlays */}
                {regionAnchors.map((anc) => {
                  if (anc.payload.kind !== 'Region') return null;
                  const meta = ANNOTATION_COLORS[anc.payload.color];
                  const boundCard = findCardForAnchor(anc.id);
                  const isPulsing = pulseAnchorId === anc.id;
                  const r = anc.payload.normRect;
                  return (
                    <button
                      key={anc.id}
                      data-crop-ignore="true"
                      ref={(el) => {
                        anchorRefs.current[anc.id] = el;
                      }}
                      type="button"
                      aria-label={`区域摘录 ${boundCard ? cardDisplayLabel(boundCard) : anc.id}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        if (boundCard) onLocateCardInMindMap(boundCard.id);
                      }}
                      className={`absolute rounded-md transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0A84FF] ${
                        isPulsing ? 'animate-anchor-pulse' : ''
                      }`}
                      style={{
                        left: `${r.x * 100}%`,
                        top: `${r.y * 100}%`,
                        width: `${r.width * 100}%`,
                        height: `${r.height * 100}%`,
                        border: `2px solid ${meta.hex}`,
                        backgroundColor: meta.fillRgba,
                      }}
                    >
                      <span
                        className="absolute -top-6 left-0 rounded bg-[#25282E] px-2 py-0.5 text-[11px] font-medium text-[#ECEEF2] shadow whitespace-nowrap"
                      >
                        区域摘录 {boundCard ? cardDisplayLabel(boundCard) : ''} · 定位脑图
                      </span>
                    </button>
                  );
                })}

                {/* Active Drag Crop Preview */}
                {dragCrop && dragCrop.pageIdx === page.pageIdx && (
                  <div
                    data-crop-ignore="true"
                    className="pointer-events-none absolute rounded border-2 border-[#0A84FF] bg-[#0A84FF]/20"
                    style={{
                      left: `${Math.min(dragCrop.startX, dragCrop.curX) * 100}%`,
                      top: `${Math.min(dragCrop.startY, dragCrop.curY) * 100}%`,
                      width: `${Math.abs(dragCrop.curX - dragCrop.startX) * 100}%`,
                      height: `${Math.abs(dragCrop.curY - dragCrop.startY) * 100}%`,
                    }}
                  />
                )}
              </article>
            );
          })}
        </div>
      </div>
    </section>
  );
};
