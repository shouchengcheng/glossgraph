/**
 * Real PDF rasterization module for the GlossGraph Android preview client.
 *
 * Mirrors the native Android PdfRenderer pipeline:
 * 1. Validates non-empty byte stream & %PDF- magic header (fails loudly, never stubs).
 * 2. Serializes all page render operations per PDF document through a mutex queue.
 * 3. Fills an opaque #FFFFFF background before rasterizing onto Canvas.
 * 4. Caches rendered bitmaps in a bounded 128 MB LRU cache.
 */

export const PDF_LRU_CACHE_MAX_BYTES = 128 * 1024 * 1024;
const MAX_RENDER_WIDTH_PX = 2048;
const MAX_RENDER_HEIGHT_PX = 3072;

const PDFJS_CDN_CANDIDATES = [
  {
    libUrl: 'https://cdn.jsdelivr.net/npm/pdfjs-dist@4.10.38/build/pdf.min.mjs',
    workerUrl: 'https://cdn.jsdelivr.net/npm/pdfjs-dist@4.10.38/build/pdf.worker.min.mjs',
  },
  {
    libUrl: 'https://esm.sh/pdfjs-dist@4.10.38/build/pdf.mjs',
    workerUrl: 'https://esm.sh/pdfjs-dist@4.10.38/build/pdf.worker.mjs',
  },
];

export interface PdfMagicCheckResult {
  valid: boolean;
  reason?: string;
}

/**
 * Checks that the buffer is non-empty and starts with the `%PDF-` signature
 * within the first 1024 bytes (per PDF 1.7 specification).
 */
export function validatePdfBytes(bytes: Uint8Array, fileName = 'document.pdf'): PdfMagicCheckResult {
  if (!bytes || bytes.byteLength <= 0) {
    return {
      valid: false,
      reason: `PDF 文件《${fileName}》内容为空（0 字节），无法解析`,
    };
  }
  const scanLen = Math.min(bytes.byteLength, 1024);
  if (scanLen < 5) {
    return {
      valid: false,
      reason: `PDF 文件《${fileName}》字节数过短（${bytes.byteLength} B），缺少 %PDF- 文件头`,
    };
  }
  for (let i = 0; i <= scanLen - 5; i++) {
    if (
      bytes[i] === 0x25 && // %
      bytes[i + 1] === 0x50 && // P
      bytes[i + 2] === 0x44 && // D
      bytes[i + 3] === 0x46 && // F
      bytes[i + 4] === 0x2d // -
    ) {
      return { valid: true };
    }
  }
  return {
    valid: false,
    reason: `文件《${fileName}》不是有效的 PDF 文档（前 1024 字节未检测到 %PDF- 文件头）`,
  };
}

/**
 * Computes aspect-preserving safe render dimensions capped at 2048x3072,
 * matching native Android DocumentRenderer.computeSafeRenderSize().
 */
export function computeSafePdfRenderDimensions(
  pageWidthPt: number,
  pageHeightPt: number,
  targetWidthPx: number,
  dpr = 1
): { widthPx: number; heightPx: number; scale: number } {
  const safePageW = Math.max(1, pageWidthPt);
  const safePageH = Math.max(1, pageHeightPt);
  const clampedDpr = Math.min(2, Math.max(1, dpr));
  const desiredWidth = Math.max(240, Math.round(targetWidthPx * clampedDpr));
  let scale = desiredWidth / safePageW;
  let widthPx = Math.max(1, Math.round(safePageW * scale));
  let heightPx = Math.max(1, Math.round(safePageH * scale));

  if (widthPx > MAX_RENDER_WIDTH_PX || heightPx > MAX_RENDER_HEIGHT_PX) {
    const downscale = Math.min(MAX_RENDER_WIDTH_PX / widthPx, MAX_RENDER_HEIGHT_PX / heightPx);
    scale *= downscale;
    widthPx = Math.max(1, Math.round(safePageW * scale));
    heightPx = Math.max(1, Math.round(safePageH * scale));
  }
  return { widthPx, heightPx, scale };
}

export interface CachedPdfPageBitmap {
  dataUrl: string;
  widthPx: number;
  heightPx: number;
  estimatedBytes: number;
  durationMs: number;
}

/**
 * Bounded LRU cache measured in estimated RGBA bitmap bytes (default 128 MB).
 * Pure TypeScript implementation so it can be deterministically unit-tested.
 */
export class BoundedImageLruCache<K> {
  private readonly entries = new Map<K, { value: CachedPdfPageBitmap; bytes: number }>();
  private usedBytes = 0;

  constructor(private readonly maxBytes: number = PDF_LRU_CACHE_MAX_BYTES) {
    if (maxBytes <= 0) {
      throw new Error('LRU cache maxBytes must be positive');
    }
  }

  get currentBytes(): number {
    return this.usedBytes;
  }

  get size(): number {
    return this.entries.size;
  }

  get(key: K): CachedPdfPageBitmap | undefined {
    const entry = this.entries.get(key);
    if (!entry) return undefined;
    // Promote to most-recently-used
    this.entries.delete(key);
    this.entries.set(key, entry);
    return entry.value;
  }

  set(key: K, value: CachedPdfPageBitmap): void {
    const bytes = Math.max(1, value.estimatedBytes);
    const existing = this.entries.get(key);
    if (existing) {
      this.usedBytes -= existing.bytes;
      this.entries.delete(key);
    }
    if (bytes > this.maxBytes) {
      // Single entry larger than entire cache budget; skip caching
      return;
    }
    this.entries.set(key, { value, bytes });
    this.usedBytes += bytes;
    this.evictToBudget();
  }

  delete(key: K): boolean {
    const existing = this.entries.get(key);
    if (!existing) return false;
    this.usedBytes -= existing.bytes;
    return this.entries.delete(key);
  }

  deleteByPredicate(predicate: (key: K) => boolean): number {
    let removed = 0;
    for (const [key, entry] of Array.from(this.entries.entries())) {
      if (predicate(key)) {
        this.usedBytes -= entry.bytes;
        this.entries.delete(key);
        removed += 1;
      }
    }
    return removed;
  }

  clear(): void {
    this.entries.clear();
    this.usedBytes = 0;
  }

  private evictToBudget(): void {
    while (this.usedBytes > this.maxBytes && this.entries.size > 0) {
      const oldestKey = this.entries.keys().next().value as K | undefined;
      if (oldestKey === undefined) break;
      const oldest = this.entries.get(oldestKey);
      this.entries.delete(oldestKey);
      if (oldest) {
        this.usedBytes -= oldest.bytes;
      }
    }
  }
}

/**
 * Promise-based mutex queue ensuring at most one page rasterizes at a time
 * per PDF document handle (preventing concurrent page-open races).
 */
export class SerializedRenderQueue {
  private tail: Promise<unknown> = Promise.resolve();

  run<T>(task: () => Promise<T>): Promise<T> {
    const result = this.tail.then(task, task);
    this.tail = result.then(
      () => undefined,
      () => undefined
    );
    return result;
  }
}

interface PdfJsViewport {
  width: number;
  height: number;
}

interface PdfJsRenderTask {
  promise: Promise<void>;
}

interface PdfJsPageProxy {
  getViewport(params: { scale: number }): PdfJsViewport;
  render(params: {
    canvasContext: CanvasRenderingContext2D;
    viewport: PdfJsViewport;
    background?: string;
  }): PdfJsRenderTask;
  cleanup?: () => void;
}

interface PdfJsDocumentProxy {
  numPages: number;
  getPage(pageNumber: number): Promise<PdfJsPageProxy>;
  destroy(): Promise<void> | void;
}

interface PdfJsModule {
  GlobalWorkerOptions?: { workerSrc: string };
  getDocument(params: Record<string, unknown>): { promise: Promise<PdfJsDocumentProxy> };
}

let cachedPdfJsModule: PdfJsModule | null = null;
let pdfJsLoadPromise: Promise<PdfJsModule> | null = null;

async function loadPdfJsModule(): Promise<PdfJsModule> {
  if (cachedPdfJsModule) return cachedPdfJsModule;
  if (pdfJsLoadPromise) return pdfJsLoadPromise;

  pdfJsLoadPromise = (async () => {
    const errors: string[] = [];
    for (const candidate of PDFJS_CDN_CANDIDATES) {
      try {
        const mod = (await import(/* @vite-ignore */ candidate.libUrl)) as PdfJsModule;
        if (mod && typeof mod.getDocument === 'function') {
          if (mod.GlobalWorkerOptions) {
            mod.GlobalWorkerOptions.workerSrc = candidate.workerUrl;
          }
          cachedPdfJsModule = mod;
          return mod;
        }
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        errors.push(`${candidate.libUrl}: ${msg}`);
      }
    }
    pdfJsLoadPromise = null;
    throw new Error(
      `PDF 渲染引擎（pdf.js）加载失败，请检查网络连接：${errors.join(' | ')}`
    );
  })();

  return pdfJsLoadPromise;
}

interface PdfSessionEntry {
  docId: string;
  fileName: string;
  byteLength: number;
  pdfDoc: PdfJsDocumentProxy;
  pageCount: number;
  firstPageAspectRatio: number;
  queue: SerializedRenderQueue;
}

const activeSessions = new Map<string, PdfSessionEntry>();
const pageBitmapLruCache = new BoundedImageLruCache<string>(PDF_LRU_CACHE_MAX_BYTES);

function pageCacheKey(docId: string, pageIdx: number, widthBucket: number): string {
  return `${docId}:${pageIdx}:${widthBucket}`;
}

function quantizeWidthBucket(targetWidthPx: number): number {
  const clamped = Math.min(MAX_RENDER_WIDTH_PX, Math.max(320, Math.round(targetWidthPx)));
  return Math.round(clamped / 160) * 160;
}

export interface OpenedPdfSummary {
  pageCount: number;
  firstPageAspectRatio: number;
  byteLength: number;
}

async function openPdfDocumentWithFallback(
  pdfjs: PdfJsModule,
  bytes: Uint8Array
): Promise<PdfJsDocumentProxy> {
  try {
    return await pdfjs.getDocument({
      data: bytes.slice(),
      isEvalSupported: false,
      useSystemFonts: true,
    }).promise;
  } catch (primaryErr) {
    // In restricted sandboxed iframes, cross-origin module workers may be blocked;
    // retry cleanly in main-thread mode if it looks like a worker load failure.
    const msg = primaryErr instanceof Error ? primaryErr.message : String(primaryErr);
    const isWorkerError =
      msg.toLowerCase().includes('worker') ||
      msg.toLowerCase().includes('failed to fetch') ||
      msg.toLowerCase().includes('importscripts');
    if (!isWorkerError) {
      throw primaryErr;
    }
    return await pdfjs.getDocument({
      data: bytes.slice(),
      isEvalSupported: false,
      useSystemFonts: true,
      disableWorker: true,
    }).promise;
  }
}

/**
 * Validates and opens a real PDF binary stream, returning its real page count
 * and initial page aspect ratio. Throws a descriptive Error if the PDF cannot be parsed.
 */
export async function registerPdfSession(
  docId: string,
  bytes: Uint8Array,
  fileName: string
): Promise<OpenedPdfSummary> {
  const check = validatePdfBytes(bytes, fileName);
  if (!check.valid) {
    throw new Error(check.reason ?? `无效的 PDF 文件《${fileName}》`);
  }

  const pdfjs = await loadPdfJsModule();
  let pdfDoc: PdfJsDocumentProxy;
  try {
    pdfDoc = await openPdfDocumentWithFallback(pdfjs, bytes);
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err);
    throw new Error(`无法解析 PDF《${fileName}》（${detail}）`);
  }

  const pageCount = pdfDoc.numPages;
  if (!Number.isFinite(pageCount) || pageCount <= 0) {
    try {
      await pdfDoc.destroy();
    } catch {
      // Ignore cleanup failure
    }
    throw new Error(`PDF《${fileName}》解析出的页数为 0，文件可能已损坏`);
  }

  let firstPageAspectRatio = 1.414;
  try {
    const firstPage = await pdfDoc.getPage(1);
    const vp = firstPage.getViewport({ scale: 1 });
    if (vp.width > 0 && vp.height > 0) {
      firstPageAspectRatio = Math.min(3, Math.max(0.35, vp.height / vp.width));
    }
  } catch {
    // Keep default A4 ratio if metadata viewport lookup fails
  }

  evictPdfSession(docId);
  activeSessions.set(docId, {
    docId,
    fileName,
    byteLength: bytes.byteLength,
    pdfDoc,
    pageCount,
    firstPageAspectRatio,
    queue: new SerializedRenderQueue(),
  });

  return {
    pageCount,
    firstPageAspectRatio,
    byteLength: bytes.byteLength,
  };
}

export function hasPdfSession(docId: string): boolean {
  return activeSessions.has(docId);
}

export function evictPdfSession(docId: string): void {
  const prefix = `${docId}:`;
  pageBitmapLruCache.deleteByPredicate((k) => k.startsWith(prefix));
  const existing = activeSessions.get(docId);
  if (existing) {
    activeSessions.delete(docId);
    try {
      void existing.pdfDoc.destroy();
    } catch {
      // Ignore destroy error
    }
  }
}

export function peekCachedPdfPage(
  docId: string,
  pageIdx: number,
  targetWidthPx: number
): CachedPdfPageBitmap | undefined {
  const bucket = quantizeWidthBucket(targetWidthPx);
  return pageBitmapLruCache.get(pageCacheKey(docId, pageIdx, bucket));
}

/**
 * Lazily rasterizes a single PDF page onto an offscreen canvas with an opaque white
 * paper background, serialized per document session and stored in the 128 MB LRU cache.
 */
export async function renderPdfPageToBitmap(
  docId: string,
  pageIdx: number,
  targetWidthPx: number
): Promise<CachedPdfPageBitmap> {
  const session = activeSessions.get(docId);
  if (!session) {
    throw new Error(
      '当前 PDF 原始文件句柄已释放（浏览器刷新后本地文件二进制流不会持久化），请重新导入该 PDF。'
    );
  }
  if (pageIdx < 0 || pageIdx >= session.pageCount) {
    throw new Error(`页码越界：请求第 ${pageIdx + 1} 页，共 ${session.pageCount} 页`);
  }

  const widthBucket = quantizeWidthBucket(targetWidthPx);
  const key = pageCacheKey(docId, pageIdx, widthBucket);
  const hit = pageBitmapLruCache.get(key);
  if (hit) return hit;

  return session.queue.run(async () => {
    const doubleCheck = pageBitmapLruCache.get(key);
    if (doubleCheck) return doubleCheck;

    const active = activeSessions.get(docId);
    if (!active) {
      throw new Error('PDF 会话已关闭，渲染已取消');
    }

    const startMs = performance.now();
    const page = await active.pdfDoc.getPage(pageIdx + 1);
    const baseVp = page.getViewport({ scale: 1 });
    const dpr = typeof window !== 'undefined' ? Math.min(2, window.devicePixelRatio || 1.5) : 1;
    const { widthPx, heightPx, scale } = computeSafePdfRenderDimensions(
      baseVp.width,
      baseVp.height,
      widthBucket,
      dpr
    );
    const renderVp = page.getViewport({ scale });

    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, Math.round(renderVp.width || widthPx));
    canvas.height = Math.max(1, Math.round(renderVp.height || heightPx));
    const ctx = canvas.getContext('2d');
    if (!ctx) {
      throw new Error('浏览器 Canvas 2D 上下文初始化失败');
    }

    // Fill opaque white background before rendering PDF page (prevents transparent PDFs turning black)
    ctx.fillStyle = '#FFFFFF';
    ctx.fillRect(0, 0, canvas.width, canvas.height);

    await page.render({
      canvasContext: ctx,
      viewport: renderVp,
      background: '#FFFFFF',
    }).promise;

    const dataUrl = canvas.toDataURL('image/png');
    const estimatedBytes = canvas.width * canvas.height * 4;
    const durationMs = Math.max(1, Math.round(performance.now() - startMs));

    if (typeof page.cleanup === 'function') {
      try {
        page.cleanup();
      } catch {
        // Ignore non-fatal page cleanup error
      }
    }

    const result: CachedPdfPageBitmap = {
      dataUrl,
      widthPx: canvas.width,
      heightPx: canvas.height,
      estimatedBytes,
      durationMs,
    };
    pageBitmapLruCache.set(key, result);
    return result;
  });
}
