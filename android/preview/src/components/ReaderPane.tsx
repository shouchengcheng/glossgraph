import React, { useEffect, useRef, useState } from 'react';
import {
  Crop,
  Plus,
  X,
  FileText,
  Upload,
  AlertTriangle,
  RotateCw,
  Loader2,
} from 'lucide-react';
import {
  ANNOTATION_COLORS,
  ANNOTATION_COLOR_LIST,
  AnnotationColor,
  Card,
  FORMAT_BADGE,
  GlossDocument,
  NormRect,
  WorkspaceSnapshot,
  cardAllAnchorIds,
  cardDisplayLabel,
} from '../core/types';
import { capturePageRegionDataUrl } from '../core/regionCrop';
import {
  RegionGestureTarget,
  computeMinNormalizedSize,
  moveRegionRect,
  resizeRegionRect,
} from '../core/regionGeometry';
import { importFileToDocument } from '../core/documentImport';
import {
  CachedPdfPageBitmap,
  peekCachedPdfPage,
  renderPdfPageToBitmap,
} from '../core/pdfRenderer';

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
  onImportError?: (message: string) => void;
  onCreateRegionExcerpt: (params: {
    docId: string;
    pageIdx: number;
    normRect: NormRect;
    color: AnnotationColor;
    previewLabel: string;
    cropImageDataUrl?: string;
    pageAspectRatio?: number;
  }) => void;
  onLiveAdjustRegion?: (anchorId: string, normRect: NormRect) => void;
  onCommitAdjustRegion?: (params: {
    anchorId: string;
    normRect: NormRect;
    cropImageDataUrl?: string;
    pageAspectRatio?: number;
  }) => void;
  onCancelAdjustRegion?: (anchorId: string) => void;
  onLocateCardInMindMap: (cardId: string) => void;
  onInspectCard: (cardId: string) => void;
  hideDocTabs?: boolean;
  suspendPdfRerender?: boolean;
}

interface PdfPageRasterViewProps {
  docId: string;
  docTitle: string;
  pageIdx: number;
  totalPages: number;
  aspectRatio: number;
  targetWidthPx: number;
  suspendRerender: boolean;
  onRequestReimport: () => void;
}

const PdfPageRasterView: React.FC<PdfPageRasterViewProps> = ({
  docId,
  docTitle,
  pageIdx,
  totalPages,
  aspectRatio,
  targetWidthPx,
  suspendRerender,
  onRequestReimport,
}) => {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [isVisible, setIsVisible] = useState<boolean>(pageIdx === 0);
  const [measuredWidthPx, setMeasuredWidthPx] = useState<number>(targetWidthPx);
  const [retryNonce, setRetryNonce] = useState<number>(0);
  const [bitmap, setBitmap] = useState<CachedPdfPageBitmap | null>(() =>
    peekCachedPdfPage(docId, pageIdx, targetWidthPx) ?? null
  );
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  useEffect(() => {
    setBitmap(peekCachedPdfPage(docId, pageIdx, targetWidthPx) ?? null);
    setErrorMsg(null);
    setIsVisible(pageIdx === 0);
  }, [docId, pageIdx]);

  useEffect(() => {
    const el = hostRef.current;
    if (!el) return;
    if (typeof IntersectionObserver === 'undefined') {
      setIsVisible(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setIsVisible(true);
        }
      },
      { rootMargin: '420px 0px' }
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [docId, pageIdx]);

  useEffect(() => {
    const el = hostRef.current;
    if (!el || suspendRerender) return;
    const syncWidth = () => {
      const w = Math.round(el.getBoundingClientRect().width);
      if (w > 0) {
        setMeasuredWidthPx(w);
      }
    };
    syncWidth();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(syncWidth);
    ro.observe(el);
    return () => ro.disconnect();
  }, [suspendRerender, targetWidthPx]);

  useEffect(() => {
    if (!isVisible || suspendRerender) return;
    const effectiveWidth = measuredWidthPx > 0 ? measuredWidthPx : targetWidthPx;
    if (effectiveWidth <= 0) return;

    let cancelled = false;
    setErrorMsg(null);

    renderPdfPageToBitmap(docId, pageIdx, effectiveWidth)
      .then((rendered) => {
        if (!cancelled) {
          setBitmap(rendered);
          setErrorMsg(null);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          const reason = err instanceof Error ? err.message : String(err);
          setErrorMsg(reason || `第 ${pageIdx + 1} 页渲染失败`);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [docId, pageIdx, isVisible, measuredWidthPx, targetWidthPx, suspendRerender, retryNonce]);

  return (
    <div
      ref={hostRef}
      data-testid={`pdf-page-canvas-${pageIdx}`}
      className="relative w-full bg-white rounded-b-xl overflow-hidden"
    >
      {bitmap ? (
        <img
          src={bitmap.dataUrl}
          alt={`${docTitle} 第 ${pageIdx + 1} 页`}
          data-testid={`pdf-rendered-img-${pageIdx}`}
          data-render-width={bitmap.widthPx}
          data-render-height={bitmap.heightPx}
          draggable={false}
          className="block w-full h-auto select-none bg-white"
        />
      ) : errorMsg ? (
        <div
          role="alert"
          data-testid={`pdf-render-error-${pageIdx}`}
          className="flex flex-col items-start gap-3 bg-white px-6 py-8 text-left"
          style={{ minHeight: '260px' }}
        >
          <div className="flex items-center gap-2 text-[#B91C1C]">
            <AlertTriangle className="h-4 w-4 shrink-0" />
            <span className="text-sm font-semibold">第 {pageIdx + 1} / {totalPages} 页渲染失败</span>
          </div>
          <p className="text-xs leading-relaxed text-[#991B1B] break-words">
            {errorMsg}
          </p>
          <div className="flex flex-wrap items-center gap-2 pt-1">
            <button
              type="button"
              onClick={() => setRetryNonce((n) => n + 1)}
              className="inline-flex min-h-[36px] items-center gap-1.5 rounded-lg border border-[#D0D5DD] bg-white px-3 text-xs font-medium text-[#1D2939] hover:bg-[#F9FAFB]"
            >
              <RotateCw className="h-3.5 w-3.5" />
              <span>重试渲染</span>
            </button>
            <button
              type="button"
              onClick={onRequestReimport}
              className="inline-flex min-h-[36px] items-center gap-1.5 rounded-lg bg-[#0A84FF] px-3 text-xs font-medium text-white hover:bg-[#0070E0]"
            >
              <Upload className="h-3.5 w-3.5" />
              <span>重新导入 PDF</span>
            </button>
          </div>
        </div>
      ) : (
        <div
          className="flex w-full flex-col items-center justify-center gap-2 bg-white text-[#667085]"
          style={{ aspectRatio: `${1 / Math.max(0.35, aspectRatio)}`, minHeight: '320px' }}
        >
          <Loader2 className="h-6 w-6 animate-spin text-[#0A84FF]" />
          <span className="text-xs">
            正在光栅化第 {pageIdx + 1} / {totalPages} 页…
          </span>
        </div>
      )}
    </div>
  );
};

interface DragCropState {
  pageIdx: number;
  startX: number;
  startY: number;
  curX: number;
  curY: number;
}

interface BoxAdjustState {
  anchorId: string;
  pageIdx: number;
  handle: Exclude<RegionGestureTarget, 'None'>;
  startClientX: number;
  startClientY: number;
  origRect: NormRect;
  draftRect: NormRect;
  moved: boolean;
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
  onImportError,
  onCreateRegionExcerpt,
  onLiveAdjustRegion,
  onCommitAdjustRegion,
  onCancelAdjustRegion,
  onLocateCardInMindMap,
  onInspectCard,
  hideDocTabs = false,
  suspendPdfRerender = false,
}) => {
  const [regionMode, setRegionMode] = useState(false);
  const [activeColor, setActiveColor] = useState<AnnotationColor>('Blue');
  const [dragCrop, setDragCrop] = useState<DragCropState | null>(null);
  const [selectedAnchorId, setSelectedAnchorId] = useState<string | null>(null);
  const [boxAdjust, setBoxAdjust] = useState<BoxAdjustState | null>(null);
  const [zoomPercent, setZoomPercent] = useState(100);

  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const pageRefs = useRef<Record<number, HTMLElement | null>>({});
  const anchorRefs = useRef<Record<string, HTMLElement | null>>({});
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const rafThrottleRef = useRef<number>(0);
  const pendingLiveRectRef = useRef<{ anchorId: string; rect: NormRect } | null>(null);
  const adjustDraftRef = useRef<{ anchorId: string; rect: NormRect; moved: boolean } | null>(null);

  const handleImportFiles = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const files = e.target.files ? Array.from(e.target.files) : [];
    for (const file of files) {
      try {
        const doc = await importFileToDocument(file);
        onImportDocument(doc);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        onImportError?.(msg || `导入《${file.name}》失败`);
      }
    }
    e.target.value = '';
  };

  useEffect(() => {
    if (!focusedAnchorId || jumpRequestSeq === 0) return;
    const anchor = snapshot.anchors[focusedAnchorId];
    if (!anchor || anchor.docId !== activeDoc?.id) return;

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

  // Clear stale drag crop & box selection when switching documents
  useEffect(() => {
    setDragCrop(null);
    setBoxAdjust(null);
    setSelectedAnchorId(null);
  }, [activeDoc?.id]);

  // Auto-select region anchor when jumped to from MindMap
  useEffect(() => {
    if (focusedAnchorId && snapshot.anchors[focusedAnchorId]?.payload.kind === 'Region') {
      setSelectedAnchorId(focusedAnchorId);
    }
  }, [focusedAnchorId, jumpRequestSeq, snapshot.anchors]);

  // Global window pointer listeners for smooth corner resize & body drag without losing capture
  useEffect(() => {
    if (!boxAdjust) return;
    const currentAdjust = boxAdjust;
    const pageEl = pageRefs.current[currentAdjust.pageIdx];
    if (!pageEl) return;

    const handleWindowMove = (ev: PointerEvent) => {
      const rect = pageEl.getBoundingClientRect();
      if (rect.width <= 1 || rect.height <= 1) return;
      const dxPx = ev.clientX - currentAdjust.startClientX;
      const dyPx = ev.clientY - currentAdjust.startClientY;
      const dxNorm = dxPx / rect.width;
      const dyNorm = dyPx / rect.height;
      const { minNormWidth, minNormHeight } = computeMinNormalizedSize(rect.width, rect.height, 24);
      const nextRect =
        currentAdjust.handle === 'Body'
          ? moveRegionRect(currentAdjust.origRect, dxNorm, dyNorm)
          : resizeRegionRect(
              currentAdjust.origRect,
              currentAdjust.handle,
              dxNorm,
              dyNorm,
              minNormWidth,
              minNormHeight
            );

      const prevMoved = adjustDraftRef.current?.moved ?? currentAdjust.moved;
      const hasMoved = prevMoved || Math.abs(dxPx) > 2 || Math.abs(dyPx) > 2;
      adjustDraftRef.current = {
        anchorId: currentAdjust.anchorId,
        rect: nextRect,
        moved: hasMoved,
      };
      setBoxAdjust((prev) =>
        prev && prev.anchorId === currentAdjust.anchorId
          ? { ...prev, draftRect: nextRect, moved: hasMoved }
          : prev
      );

      // Zero-encode ~60FPS rAF-throttled live sync to MindMap
      if (hasMoved && onLiveAdjustRegion) {
        pendingLiveRectRef.current = { anchorId: currentAdjust.anchorId, rect: nextRect };
        if (!rafThrottleRef.current) {
          rafThrottleRef.current = window.requestAnimationFrame(() => {
            rafThrottleRef.current = 0;
            const pending = pendingLiveRectRef.current;
            if (pending) {
              onLiveAdjustRegion(pending.anchorId, pending.rect);
            }
          });
        }
      }
    };

    const handleWindowUp = async () => {
      if (rafThrottleRef.current) {
        window.cancelAnimationFrame(rafThrottleRef.current);
        rafThrottleRef.current = 0;
      }
      const pending = pendingLiveRectRef.current;
      pendingLiveRectRef.current = null;
      const draft = adjustDraftRef.current;
      adjustDraftRef.current = null;

      setBoxAdjust(null);

      const finalRect = draft?.rect ?? pending?.rect ?? null;
      const didMove = Boolean(draft?.moved);
      if (didMove && finalRect && onCommitAdjustRegion) {
        // Optimistically commit new normRect + captured bitmap after PointerUp
        const captured = await capturePageRegionDataUrl(pageEl, finalRect);
        onCommitAdjustRegion({
          anchorId: currentAdjust.anchorId,
          normRect: finalRect,
          cropImageDataUrl: captured?.dataUrl,
          pageAspectRatio: captured?.pageAspectRatio,
        });
      } else {
        onCancelAdjustRegion?.(currentAdjust.anchorId);
      }
    };

    window.addEventListener('pointermove', handleWindowMove);
    window.addEventListener('pointerup', handleWindowUp);
    window.addEventListener('pointercancel', handleWindowUp);
    return () => {
      window.removeEventListener('pointermove', handleWindowMove);
      window.removeEventListener('pointerup', handleWindowUp);
      window.removeEventListener('pointercancel', handleWindowUp);
    };
  }, [boxAdjust?.anchorId, boxAdjust?.handle, boxAdjust?.startClientX, boxAdjust?.startClientY]);

  const anchorsForDoc = activeDoc
    ? Object.values(snapshot.anchors).filter((a) => a.docId === activeDoc.id)
    : [];

  const findCardForAnchor = (anchorId: string): Card | undefined =>
    Object.values(snapshot.cards).find((c) => cardAllAnchorIds(c).includes(anchorId));

  const handleCropPointerDown = (
    e: React.PointerEvent<HTMLElement>,
    pageIdx: number
  ) => {
    if (!regionMode) {
      if (selectedAnchorId) {
        setSelectedAnchorId(null);
      }
      return;
    }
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
      data-pdf-rerender-suspended={suspendPdfRerender ? 'true' : 'false'}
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
        {!hideDocTabs && openDocIds.length > 0 && (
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

        <div className="flex items-center justify-between gap-2 px-3 py-1.5">
          <div className="flex min-w-0 flex-1 items-center gap-2 overflow-x-auto">
            <button
              type="button"
              onClick={() => setRegionMode((prev) => !prev)}
              aria-pressed={regionMode}
              className={`inline-flex min-h-[40px] items-center gap-1.5 rounded-lg px-3 text-xs font-medium whitespace-nowrap shrink-0 transition-colors ${
                regionMode
                  ? 'bg-[#0A84FF] text-white'
                  : 'bg-[#25282E] text-[#ECEEF2] hover:bg-[#2E323A] border border-white/[0.1]'
              }`}
            >
              <Crop className="h-3.5 w-3.5" />
              <span>{regionMode ? '拖拽框选区域中' : '框选截图'}</span>
            </button>

            <div className="flex items-center gap-1.5 pl-2 border-l border-white/10">
              {ANNOTATION_COLOR_LIST.map((col) => {
                const meta = ANNOTATION_COLORS[col];
                const selected = activeColor === col;
                return (
                  <button
                    key={col}
                    type="button"
                    aria-label={`选择截图卡片颜色 ${meta.nameZh}`}
                    onClick={() => setActiveColor(col)}
                    className={`h-7 w-7 rounded-full flex items-center justify-center transition-transform ${
                      selected ? 'ring-2 ring-white ring-offset-2 ring-offset-[#1D1F23] scale-105' : 'opacity-80 hover:opacity-100'
                    }`}
                    style={{ backgroundColor: meta.hex }}
                  />
                );
              })}
            </div>

            <span className="hidden sm:inline text-[11px] text-[#8E96A4] whitespace-nowrap truncate">
              {regionMode ? '在文档页面上拖拽框选即可生成截图卡片' : '纯区域截图卡片模式'}
            </span>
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
                className={`relative rounded-xl bg-white text-[#181B20] shadow-[0_6px_24px_rgba(0,0,0,0.4)] border border-[#D0D5DD] overflow-visible select-none ${
                  regionMode ? 'cursor-crosshair touch-none' : ''
                }`}
                onPointerDown={(e) => handleCropPointerDown(e, page.pageIdx)}
                onPointerMove={handleCropPointerMove}
                onPointerUp={handleCropPointerUp}
              >
                {/* Page Header Metadata */}
                <div className="flex items-center justify-between rounded-t-xl border-b border-[#EAECF0] px-5 py-3 text-[11px] text-[#667085] sm:px-8">
                  <span className="truncate">{page.headerNote ?? activeDoc.title}</span>
                  <span className="font-mono-tabular shrink-0 ml-3">
                    {page.pageIdx + 1} / {activeDoc.pageCount}
                  </span>
                </div>

                {/* Page Body */}
                {activeDoc.format === 'Pdf' && activeDoc.isLivePdf ? (
                  <PdfPageRasterView
                    docId={activeDoc.id}
                    docTitle={activeDoc.title}
                    pageIdx={page.pageIdx}
                    totalPages={activeDoc.pageCount}
                    aspectRatio={page.aspectRatio ?? 1.414}
                    targetWidthPx={Math.round(640 * (zoomPercent / 100))}
                    suspendRerender={suspendPdfRerender}
                    onRequestReimport={() => fileInputRef.current?.click()}
                  />
                ) : (
                  <div className="relative px-5 py-6 sm:px-8 sm:py-7 space-y-4 font-serif-reader">
                    {page.imageDataUrl && (
                      <div className="overflow-hidden rounded-lg border border-[#E4E7EC] bg-[#F9FAFB]">
                        <img
                          src={page.imageDataUrl}
                          alt={activeDoc.title}
                          referrerPolicy="no-referrer"
                          className={`w-full h-auto block ${
                            page.passages.length === 0 ? 'object-contain' : 'object-contain max-h-[420px]'
                          }`}
                        />
                      </div>
                    )}

                  {page.passages.map((passage) => (
                    <p
                      key={passage.id}
                      data-passage-text={passage.text}
                      className={
                        passage.heading
                          ? 'text-[17px] sm:text-[19px] font-semibold tracking-tight text-[#101828]'
                          : 'text-[15px] leading-[1.72] text-[#24292F]'
                      }
                    >
                      {passage.text}
                    </p>
                  ))}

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
                )}

                {/* Normalized Region Excerpt Overlays (Tap to select -> 4-corner >=48px resize / body drag move) */}
                {regionAnchors.map((anc) => {
                  if (anc.payload.kind !== 'Region') return null;
                  const meta = ANNOTATION_COLORS[anc.payload.color];
                  const boundCard = findCardForAnchor(anc.id);
                  const isPulsing = pulseAnchorId === anc.id;
                  const isSelected = selectedAnchorId === anc.id;
                  const isAdjusting = boxAdjust?.anchorId === anc.id;
                  const r = isAdjusting && boxAdjust ? boxAdjust.draftRect : anc.payload.normRect;
                  const cornerHandles: Array<{
                    handle: Exclude<RegionGestureTarget, 'None' | 'Body'>;
                    label: string;
                    posStyle: React.CSSProperties;
                    cursorClass: string;
                  }> = [
                    {
                      handle: 'TopLeft',
                      label: '缩放左上角',
                      posStyle: { left: 0, top: 0, transform: 'translate(-50%, -50%)' },
                      cursorClass: 'cursor-nwse-resize',
                    },
                    {
                      handle: 'TopRight',
                      label: '缩放右上角',
                      posStyle: { left: '100%', top: 0, transform: 'translate(-50%, -50%)' },
                      cursorClass: 'cursor-nesw-resize',
                    },
                    {
                      handle: 'BottomLeft',
                      label: '缩放左下角',
                      posStyle: { left: 0, top: '100%', transform: 'translate(-50%, -50%)' },
                      cursorClass: 'cursor-nesw-resize',
                    },
                    {
                      handle: 'BottomRight',
                      label: '缩放右下角',
                      posStyle: { left: '100%', top: '100%', transform: 'translate(-50%, -50%)' },
                      cursorClass: 'cursor-nwse-resize',
                    },
                  ];

                  return (
                    <div
                      key={anc.id}
                      data-crop-ignore="true"
                      data-testid={`region-box-${anc.id}`}
                      data-region-selected={isSelected ? 'true' : 'false'}
                      ref={(el) => {
                        anchorRefs.current[anc.id] = el;
                      }}
                      role="group"
                      aria-label={`区域摘录 ${boundCard ? cardDisplayLabel(boundCard) : anc.id}`}
                      onPointerDown={(e) => {
                        if (regionMode) return;
                        if ((e.target as HTMLElement).closest('[data-region-handle="true"]')) return;
                        if ((e.target as HTMLElement).closest('[data-region-locate="true"]')) return;
                        e.stopPropagation();
                        if (!isSelected) {
                          setSelectedAnchorId(anc.id);
                          return;
                        }
                        // Priority 2 (Z-Order): Selected box body drag to translate position
                        e.preventDefault();
                        adjustDraftRef.current = {
                          anchorId: anc.id,
                          rect: anc.payload.normRect,
                          moved: false,
                        };
                        setBoxAdjust({
                          anchorId: anc.id,
                          pageIdx: page.pageIdx,
                          handle: 'Body',
                          startClientX: e.clientX,
                          startClientY: e.clientY,
                          origRect: anc.payload.normRect,
                          draftRect: anc.payload.normRect,
                          moved: false,
                        });
                      }}
                      className={`absolute rounded-md transition-shadow ${
                        isSelected ? 'z-20 cursor-move touch-none' : 'z-10 cursor-pointer'
                      } ${isPulsing ? 'animate-anchor-pulse' : ''}`}
                      style={{
                        left: `${r.x * 100}%`,
                        top: `${r.y * 100}%`,
                        width: `${r.width * 100}%`,
                        height: `${r.height * 100}%`,
                        border: isSelected ? '2px solid #0A84FF' : `2px solid ${meta.hex}`,
                        backgroundColor: isSelected ? 'rgba(10, 132, 255, 0.14)' : meta.fillRgba,
                        boxShadow: isSelected ? '0 0 0 2px rgba(10, 132, 255, 0.25)' : undefined,
                      }}
                    >
                      <button
                        type="button"
                        data-region-locate="true"
                        aria-label={`定位脑图 ${boundCard ? cardDisplayLabel(boundCard) : anc.id}`}
                        onPointerDown={(e) => e.stopPropagation()}
                        onClick={(e) => {
                          e.stopPropagation();
                          setSelectedAnchorId(anc.id);
                          if (boundCard) onLocateCardInMindMap(boundCard.id);
                        }}
                        className="absolute -top-6 left-0 rounded bg-[#25282E] px-2 py-0.5 text-[11px] font-medium text-[#ECEEF2] shadow whitespace-nowrap hover:bg-[#0A84FF]"
                      >
                        区域摘录 {boundCard ? cardDisplayLabel(boundCard) : ''}
                        {isSelected ? ' · 拖拽调节' : ' · 定位脑图'}
                      </button>

                      {/* Priority 1 (Z-Order): Four corner handles with >= 48px invisible hit zones */}
                      {isSelected &&
                        cornerHandles.map(({ handle, label, posStyle, cursorClass }) => (
                          <button
                            key={handle}
                            type="button"
                            data-region-handle="true"
                            data-testid={`region-handle-${anc.id}-${handle}`}
                            aria-label={`${label} ${boundCard ? cardDisplayLabel(boundCard) : anc.id}`}
                            onPointerDown={(e) => {
                              e.stopPropagation();
                              e.preventDefault();
                              adjustDraftRef.current = {
                                anchorId: anc.id,
                                rect: anc.payload.normRect,
                                moved: false,
                              };
                              setBoxAdjust({
                                anchorId: anc.id,
                                pageIdx: page.pageIdx,
                                handle,
                                startClientX: e.clientX,
                                startClientY: e.clientY,
                                origRect: anc.payload.normRect,
                                draftRect: anc.payload.normRect,
                                moved: false,
                              });
                            }}
                            style={posStyle}
                            className={`absolute z-30 flex h-12 w-12 items-center justify-center touch-none bg-transparent focus-visible:outline-none ${cursorClass}`}
                          >
                            <span className="pointer-events-none h-3 w-3 rounded-full border-2 border-white bg-[#0A84FF] shadow" />
                          </button>
                        ))}
                    </div>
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
