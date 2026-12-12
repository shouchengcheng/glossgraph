import { NormRect } from './types';

export interface CropViewportTransform {
  boxWidth: number;
  boxHeight: number;
  scale: number;
  translateX: number;
  translateY: number;
}

export function clampNormRect(rect: NormRect): NormRect {
  const x = Math.min(0.99, Math.max(0, Number.isFinite(rect.x) ? rect.x : 0));
  const y = Math.min(0.99, Math.max(0, Number.isFinite(rect.y) ? rect.y : 0));
  const width = Math.min(1 - x, Math.max(0.01, Number.isFinite(rect.width) ? rect.width : 0.1));
  const height = Math.min(1 - y, Math.max(0.01, Number.isFinite(rect.height) ? rect.height : 0.1));
  return { x, y, width, height };
}

/**
 * Pure geometric transform for displaying an exact normalized crop rectangle
 * from a page of size (pageWidth x pageHeight) inside a preview box bounded
 * by (maxWidth x maxHeight) without distortion or accidental clipping.
 */
export function computeCropViewportTransform(params: {
  normRect: NormRect;
  pageWidth: number;
  pageHeight: number;
  maxWidth: number;
  maxHeight: number;
}): CropViewportTransform {
  const r = clampNormRect(params.normRect);
  const pageW = Math.max(1, params.pageWidth);
  const pageH = Math.max(1, params.pageHeight);
  const maxW = Math.max(24, params.maxWidth);
  const maxH = Math.max(24, params.maxHeight);

  const cropPxW = Math.max(1, r.width * pageW);
  const cropPxH = Math.max(1, r.height * pageH);

  const scaleW = maxW / cropPxW;
  const scaleH = maxH / cropPxH;
  const scale = Math.min(scaleW, scaleH);

  const boxWidth = Math.max(24, Math.round(cropPxW * scale));
  const boxHeight = Math.max(24, Math.round(cropPxH * scale));

  return {
    boxWidth,
    boxHeight,
    scale,
    translateX: -(r.x * pageW * scale),
    translateY: -(r.y * pageH * scale),
  };
}

function rectsIntersect(
  ax: number,
  ay: number,
  aw: number,
  ah: number,
  bx: number,
  by: number,
  bw: number,
  bh: number
): boolean {
  return ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah;
}

function loadImage(src: string): Promise<HTMLImageElement | null> {
  return new Promise((resolve) => {
    const img = new Image();
    img.crossOrigin = 'anonymous';
    img.onload = () => resolve(img);
    img.onerror = () => resolve(null);
    img.src = src;
  });
}

function serializeSvgToDataUrl(svg: SVGSVGElement, width: number, height: number): string {
  const clone = svg.cloneNode(true) as SVGSVGElement;
  clone.setAttribute('xmlns', 'http://www.w3.org/2000/svg');
  clone.setAttribute('width', `${Math.max(1, Math.round(width))}`);
  clone.setAttribute('height', `${Math.max(1, Math.round(height))}`);
  const xml = new XMLSerializer().serializeToString(clone);
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(xml)}`;
}

interface VisualTextLine {
  text: string;
  left: number;
  top: number;
}

function splitTextNodeIntoVisualLines(textNode: Text): VisualTextLine[] {
  const full = textNode.data;
  if (!full || !full.trim()) return [];

  const range = document.createRange();
  const lines: VisualTextLine[] = [];
  const len = full.length;
  let pos = 0;

  while (pos < len) {
    while (pos < len && (full[pos] === '\n' || full[pos] === '\r')) pos += 1;
    if (pos >= len) break;

    range.setStart(textNode, pos);
    range.setEnd(textNode, Math.min(len, pos + 1));
    const startRects = Array.from(range.getClientRects()).filter((r) => r.width > 0 || r.height > 0);
    if (startRects.length === 0) {
      pos += 1;
      continue;
    }
    const lineTop = startRects[0].top;
    const lineTol = Math.max(3, startRects[0].height * 0.45);

    // Binary search for the furthest index staying on the same visual line
    let lo = pos + 1;
    let hi = len;
    let best = pos + 1;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      range.setStart(textNode, pos);
      range.setEnd(textNode, mid);
      const rects = Array.from(range.getClientRects()).filter((r) => r.width > 0.5 && r.height > 0.5);
      const sameLine =
        rects.length <= 1 || rects.every((r) => Math.abs(r.top - lineTop) <= lineTol);
      if (sameLine) {
        best = mid;
        lo = mid + 1;
      } else {
        hi = mid - 1;
      }
    }

    range.setStart(textNode, pos);
    range.setEnd(textNode, best);
    const lineRects = Array.from(range.getClientRects()).filter((r) => r.width > 0.5 && r.height > 0.5);
    const segment = full.slice(pos, best);
    if (segment.trim().length > 0 && lineRects.length > 0) {
      lines.push({
        text: segment,
        left: lineRects[0].left,
        top: lineRects[0].top,
      });
    }
    pos = best;
  }

  return lines;
}

function drawRoundedRectPath(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number
) {
  const radius = Math.min(r, w * 0.5, h * 0.5);
  ctx.beginPath();
  ctx.moveTo(x + radius, y);
  ctx.lineTo(x + w - radius, y);
  ctx.quadraticCurveTo(x + w, y, x + w, y + radius);
  ctx.lineTo(x + w, y + h - radius);
  ctx.quadraticCurveTo(x + w, y + h, x + w - radius, y + h);
  ctx.lineTo(x + radius, y + h);
  ctx.quadraticCurveTo(x, y + h, x, y + h - radius);
  ctx.lineTo(x, y + radius);
  ctx.quadraticCurveTo(x, y, x + radius, y);
  ctx.closePath();
}

/**
 * Captures the actual visual content inside `normRect` of a rendered document page `<article>`
 * directly into a crisp data URL bitmap (skipping overlay elements marked `data-crop-ignore`).
 */
export async function capturePageRegionDataUrl(
  pageEl: HTMLElement,
  rawRect: NormRect
): Promise<{ dataUrl: string; pageAspectRatio: number } | null> {
  const articleRect = pageEl.getBoundingClientRect();
  if (articleRect.width < 10 || articleRect.height < 10) return null;

  const normRect = clampNormRect(rawRect);
  const cropX = normRect.x * articleRect.width;
  const cropY = normRect.y * articleRect.height;
  const cropW = Math.max(8, normRect.width * articleRect.width);
  const cropH = Math.max(8, normRect.height * articleRect.height);

  const dpr = Math.min(2, window.devicePixelRatio || 1.5);
  const maxOutDim = 560;
  const baseScale = Math.min(dpr, maxOutDim / Math.max(cropW, cropH));
  const outScale = Math.max(1, baseScale);

  const canvas = document.createElement('canvas');
  canvas.width = Math.max(24, Math.round(cropW * outScale));
  canvas.height = Math.max(24, Math.round(cropH * outScale));
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;

  ctx.fillStyle = '#FFFFFF';
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.save();
  ctx.scale(canvas.width / cropW, canvas.height / cropH);
  ctx.translate(-cropX, -cropY);

  const isIgnored = (el: Element | null): boolean =>
    Boolean(el && el.closest('[data-crop-ignore="true"]'));

  // 1. Paint element backgrounds, borders, and dividers (back-to-front in DOM order)
  const elements = Array.from(pageEl.querySelectorAll('*'));
  for (const el of elements) {
    if (isIgnored(el) || el.closest('svg')) continue;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    const relX = r.left - articleRect.left;
    const relY = r.top - articleRect.top;
    if (!rectsIntersect(relX, relY, r.width, r.height, cropX, cropY, cropW, cropH)) continue;

    const style = window.getComputedStyle(el);
    const radius = parseFloat(style.borderTopLeftRadius) || 0;

    if (style.backgroundColor && style.backgroundColor !== 'rgba(0, 0, 0, 0)' && style.backgroundColor !== 'transparent') {
      ctx.fillStyle = style.backgroundColor;
      if (radius > 0) {
        drawRoundedRectPath(ctx, relX, relY, r.width, r.height, radius);
        ctx.fill();
      } else {
        ctx.fillRect(relX, relY, r.width, r.height);
      }
    }

    const borderW = parseFloat(style.borderTopWidth) || 0;
    const borderBottomW = parseFloat(style.borderBottomWidth) || 0;
    if (borderW > 0 && style.borderTopStyle !== 'none' && style.borderTopColor !== 'rgba(0, 0, 0, 0)') {
      ctx.strokeStyle = style.borderTopColor;
      ctx.lineWidth = borderW;
      if (radius > 0) {
        drawRoundedRectPath(ctx, relX + borderW * 0.5, relY + borderW * 0.5, r.width - borderW, r.height - borderW, radius);
        ctx.stroke();
      } else {
        ctx.strokeRect(relX + borderW * 0.5, relY + borderW * 0.5, r.width - borderW, r.height - borderW);
      }
    } else if (borderBottomW > 0 && style.borderBottomStyle !== 'none' && style.borderBottomColor !== 'rgba(0, 0, 0, 0)') {
      ctx.fillStyle = style.borderBottomColor;
      ctx.fillRect(relX, relY + r.height - borderBottomW, r.width, borderBottomW);
    }
  }

  // 2. Paint embedded raster <img> elements (e.g. imported PNG/JPG image documents)
  const imgs = Array.from(pageEl.querySelectorAll('img'));
  for (const imgEl of imgs) {
    if (isIgnored(imgEl)) continue;
    const r = imgEl.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    const relX = r.left - articleRect.left;
    const relY = r.top - articleRect.top;
    if (!rectsIntersect(relX, relY, r.width, r.height, cropX, cropY, cropW, cropH)) continue;
    if (imgEl.complete && imgEl.naturalWidth > 0) {
      try {
        ctx.drawImage(imgEl, relX, relY, r.width, r.height);
      } catch {
        // Ignore cross-origin draw failure
      }
    }
  }

  // 3. Paint embedded vector <svg> diagrams cleanly
  const svgs = Array.from(pageEl.querySelectorAll('svg'));
  for (const svgEl of svgs) {
    if (isIgnored(svgEl)) continue;
    const r = svgEl.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    const relX = r.left - articleRect.left;
    const relY = r.top - articleRect.top;
    if (!rectsIntersect(relX, relY, r.width, r.height, cropX, cropY, cropW, cropH)) continue;
    const svgDataUrl = serializeSvgToDataUrl(svgEl, r.width * outScale, r.height * outScale);
    const svgImg = await loadImage(svgDataUrl);
    if (svgImg) {
      ctx.drawImage(svgImg, relX, relY, r.width, r.height);
    }
  }

  // 4. Paint crisp text lines using browser-exact Range geometry
  const walker = document.createTreeWalker(pageEl, NodeFilter.SHOW_TEXT);
  let node = walker.nextNode();
  while (node) {
    const textNode = node as Text;
    const parentEl = textNode.parentElement;
    if (parentEl && !isIgnored(parentEl) && !parentEl.closest('svg') && textNode.data.trim().length > 0) {
      const parentRect = parentEl.getBoundingClientRect();
      const relPX = parentRect.left - articleRect.left;
      const relPY = parentRect.top - articleRect.top;
      if (rectsIntersect(relPX, relPY, parentRect.width, parentRect.height, cropX, cropY, cropW, cropH)) {
        const style = window.getComputedStyle(parentEl);
        ctx.font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
        ctx.fillStyle = style.color;
        ctx.textBaseline = 'top';
        const lines = splitTextNodeIntoVisualLines(textNode);
        for (const line of lines) {
          ctx.fillText(line.text, line.left - articleRect.left, line.top - articleRect.top);
        }
      }
    }
    node = walker.nextNode();
  }

  ctx.restore();

  try {
    const webp = canvas.toDataURL('image/webp', 0.88);
    const dataUrl = webp.startsWith('data:image/webp') ? webp : canvas.toDataURL('image/png');
    return {
      dataUrl,
      pageAspectRatio: articleRect.height / articleRect.width,
    };
  } catch {
    return null;
  }
}
