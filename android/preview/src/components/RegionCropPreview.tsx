import React, { useLayoutEffect, useRef, useState } from 'react';
import { Anchor, GlossDocument, NormRect } from '../core/types';
import { computeCropViewportTransform } from '../core/regionCrop';

interface RegionCropPreviewProps {
  anchor: Anchor;
  document?: GlossDocument;
  liveNormRect?: NormRect;
  maxHeight?: number;
  fallbackWidth?: number;
  showHeader?: boolean;
}

const CANONICAL_PAGE_WIDTH = 640;

/**
 * Renders the actual cropped content of a Region anchor:
 * 1. Uses the real captured bitmap (`cropImageDataUrl`) when present.
 * 2. Seamlessly falls back to a pixel-aligned cropped projection of the source
 *    document page at `anchor.payload.normRect` so pre-existing saved region cards
 *    (e.g. seed cards or cards created before bitmap capture) also display their
 *    exact cropped source content instead of a static placeholder.
 */
export const RegionCropPreview: React.FC<RegionCropPreviewProps> = ({
  anchor,
  document,
  liveNormRect,
  maxHeight = 148,
  fallbackWidth = 212,
  showHeader = true,
}) => {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const pageSurfaceRef = useRef<HTMLDivElement | null>(null);
  const [hostWidth, setHostWidth] = useState<number>(fallbackWidth);
  const [measuredPageHeight, setMeasuredPageHeight] = useState<number>(740);

  const payload = anchor.payload.kind === 'Region' ? anchor.payload : null;
  const page = document?.pages[anchor.pageIdx];
  const isLiveDragging = Boolean(liveNormRect);
  const activeNormRect = liveNormRect ?? payload?.normRect;

  useLayoutEffect(() => {
    if (!payload || (payload.cropImageDataUrl && !isLiveDragging)) return;
    const updateDims = () => {
      if (hostRef.current && hostRef.current.clientWidth > 20) {
        setHostWidth(hostRef.current.clientWidth);
      }
      if (pageSurfaceRef.current && pageSurfaceRef.current.offsetHeight > 40) {
        setMeasuredPageHeight(pageSurfaceRef.current.offsetHeight);
      }
    };
    updateDims();

    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(updateDims);
    if (hostRef.current) ro.observe(hostRef.current);
    if (pageSurfaceRef.current) ro.observe(pageSurfaceRef.current);
    return () => ro.disconnect();
  }, [payload?.cropImageDataUrl, isLiveDragging, anchor.id, page?.pageIdx, document?.id]);

  if (!payload || !activeNormRect) return null;

  const transform = computeCropViewportTransform({
    normRect: activeNormRect,
    pageWidth: CANONICAL_PAGE_WIDTH,
    pageHeight: measuredPageHeight,
    maxWidth: hostWidth,
    maxHeight,
  });

  return (
    <div
      data-testid={`region-preview-${anchor.id}`}
      data-live-preview={isLiveDragging ? 'true' : 'false'}
      className={`rounded-lg bg-[#1A1C20] border p-2 ${
        isLiveDragging ? 'border-[#0A84FF]/70' : 'border-white/[0.08]'
      }`}
    >
      {showHeader && (
        <div className="flex items-center justify-between text-[10px] text-[#9CA3AF] mb-1.5 gap-2">
          <span className="truncate">
            {isLiveDragging
              ? `实时调节中 · ${Math.round(activeNormRect.width * 100)}%×${Math.round(activeNormRect.height * 100)}%`
              : payload.previewLabel ?? `第 ${anchor.pageIdx + 1} 页区域截图`}
          </span>
          <span className="font-mono-tabular shrink-0">P{anchor.pageIdx + 1}</span>
        </div>
      )}

      <div ref={hostRef} className="w-full flex justify-center">
        {payload.cropImageDataUrl && !isLiveDragging ? (
          <img
            src={payload.cropImageDataUrl}
            alt={payload.previewLabel ?? `第 ${anchor.pageIdx + 1} 页区域截图`}
            data-region-crop-img="true"
            className="w-full h-auto block rounded bg-white border border-black/10 object-contain"
            style={{ maxHeight: `${maxHeight}px` }}
          />
        ) : page ? (
          <div
            data-region-crop-projection="true"
            className="relative overflow-hidden rounded bg-white border border-black/10 pointer-events-none select-none"
            style={{
              width: `${transform.boxWidth}px`,
              height: `${transform.boxHeight}px`,
            }}
          >
            <div
              ref={pageSurfaceRef}
              className="absolute left-0 top-0 bg-white text-[#181B20]"
              style={{
                width: `${CANONICAL_PAGE_WIDTH}px`,
                transformOrigin: 'top left',
                transform: `translate3d(${transform.translateX}px, ${transform.translateY}px, 0) scale(${transform.scale})`,
              }}
            >
              {/* Page Header matching ReaderPane */}
              <div className="flex items-center justify-between border-b border-[#EAECF0] px-8 py-3 text-[11px] text-[#667085]">
                <span className="truncate">{page.headerNote ?? document?.title}</span>
                <span className="font-mono-tabular shrink-0 ml-3">
                  {page.pageIdx + 1} / {document?.pageCount ?? 1}
                </span>
              </div>

              {/* Page Body matching ReaderPane */}
              <div className="relative px-8 py-7 space-y-4 font-serif-reader">
                {page.imageDataUrl && (
                  <div className="overflow-hidden rounded-lg border border-[#E4E7EC] bg-[#F9FAFB]">
                    <img
                      src={page.imageDataUrl}
                      alt={document?.title ?? ''}
                      referrerPolicy="no-referrer"
                      className="w-full h-auto object-contain max-h-[420px]"
                    />
                  </div>
                )}

                {page.passages.map((passage) => (
                  <div
                    key={passage.id}
                    className={`w-full text-left rounded-md px-2 py-1.5 ${
                      passage.heading
                        ? 'text-[19px] font-semibold tracking-tight text-[#101828]'
                        : 'text-[15px] leading-[1.72] text-[#24292F]'
                    }`}
                  >
                    {passage.text}
                  </div>
                ))}

                {page.diagrams?.map((diag) => (
                  <div
                    key={diag.id}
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
                    >
                      <defs>
                        <marker
                          id={`crop-arrow-${anchor.id}-${diag.id}`}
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

                      <line x1="118" y1="48" x2="150" y2="48" stroke={diag.accentHex} strokeWidth="1.5" markerEnd={`url(#crop-arrow-${anchor.id}-${diag.id})`} />

                      <rect x="152" y="24" width="102" height="48" rx="8" fill="#EFF6FF" stroke={diag.accentHex} strokeWidth="1.5" />
                      <text x="203" y="45" textAnchor="middle" fontSize="11" fontWeight="600" fill="#1E293B">Anchor</text>
                      <text x="203" y="60" textAnchor="middle" fontSize="9" fill="#64748B">[0,1] × [0,1]</text>

                      <line x1="254" y1="48" x2="286" y2="48" stroke={diag.accentHex} strokeWidth="1.5" markerEnd={`url(#crop-arrow-${anchor.id}-${diag.id})`} />

                      <rect x="288" y="24" width="96" height="48" rx="8" fill="#F0FDF4" stroke="#5EB87A" strokeWidth="1.5" />
                      <text x="336" y="45" textAnchor="middle" fontSize="11" fontWeight="600" fill="#1E293B">Card</text>
                      <text x="336" y="60" textAnchor="middle" fontSize="9" fill="#64748B">1 : N Anchors</text>

                      <line x1="384" y1="48" x2="414" y2="48" stroke="#5EB87A" strokeWidth="1.5" markerEnd={`url(#crop-arrow-${anchor.id}-${diag.id})`} />

                      <rect x="416" y="24" width="88" height="48" rx="8" fill="#FAF5FF" stroke="#A484D9" strokeWidth="1.5" />
                      <text x="460" y="45" textAnchor="middle" fontSize="11" fontWeight="600" fill="#1E293B">Forest</text>
                      <text x="460" y="60" textAnchor="middle" fontSize="9" fill="#64748B">MindMap + Links</text>
                    </svg>
                    <p className="mt-2 text-xs text-[#475467]">{diag.subtitle}</p>
                  </div>
                ))}
              </div>
            </div>
          </div>
        ) : (
          <div className="w-full rounded bg-[#16171A] py-4 text-center text-[11px] text-[#8E96A4]">
            源文件已移除 · P{anchor.pageIdx + 1}
          </div>
        )}
      </div>
    </div>
  );
};
