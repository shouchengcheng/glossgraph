import { DocumentFormat, DocumentPage, GlossDocument } from './types';

function formatByteSize(bytes: number): string {
  if (bytes >= 1_000_000) return `${(bytes / 1_000_000).toFixed(1)} MB`;
  if (bytes >= 1_000) return `${Math.round(bytes / 1_000)} KB`;
  return `${bytes} B`;
}

export function detectDocumentFormat(filename: string): DocumentFormat {
  const ext = filename.split('.').pop()?.toLowerCase() ?? '';
  if (ext === 'png' || ext === 'jpg' || ext === 'jpeg' || ext === 'webp') return 'Image';
  if (ext === 'md' || ext === 'markdown') return 'Markdown';
  if (ext === 'txt') return 'PlainText';
  if (ext === 'epub') return 'Epub';
  return 'Pdf';
}

export function buildDocumentFromText(params: {
  id: string;
  fileName: string;
  format: DocumentFormat;
  fileSizeBytes: number;
  rawText: string;
  nowMs?: number;
}): GlossDocument {
  const now = params.nowMs ?? Date.now();
  const paragraphs = params.rawText
    .replace(/\r\n/g, '\n')
    .split(/\n{2,}/)
    .map((p) => p.trim())
    .filter(Boolean);
  const chunks = paragraphs.length > 0 ? paragraphs : [params.rawText.trim() || params.fileName];

  const perPage = 5;
  const pages: DocumentPage[] = [];
  for (let i = 0; i < chunks.length; i += perPage) {
    const slice = chunks.slice(i, i + perPage);
    pages.push({
      pageIdx: pages.length,
      headerNote: `${params.fileName} · 第 ${pages.length + 1} 页`,
      passages: slice.map((text, idx) => ({
        id: `${params.id}-p${pages.length}-${idx}`,
        heading: text.startsWith('#'),
        text: text.replace(/^#+\s*/, ''),
        normRect: {
          x: 0.08,
          y: Math.min(0.84, 0.1 + idx * 0.16),
          width: 0.84,
          height: 0.13,
        },
      })),
    });
  }

  return {
    id: params.id,
    title: params.fileName.replace(/\.[^.]+$/, '') || params.fileName,
    relativePath: `imports/${params.fileName}`,
    format: params.format,
    pageCount: pages.length,
    fileSizeBytes: params.fileSizeBytes,
    fingerprint: `b3:${params.fileSizeBytes.toString(16)}-${now.toString(36).slice(-4)}`,
    createdAtMs: now,
    pages,
  };
}

function estimatePdfPageCount(buffer: ArrayBuffer): number {
  try {
    const bytes = new Uint8Array(buffer);
    const sample = bytes.length > 512_000 ? bytes.subarray(0, 512_000) : bytes;
    const text = new TextDecoder('latin1').decode(sample);
    const matches = text.match(/\/Type\s*\/Page\b(?!s)/g);
    if (matches && matches.length > 0) {
      return Math.min(20, matches.length);
    }
  } catch {
    // Fallback to single page
  }
  return 1;
}

function readFileAsDataUrl(file: File): Promise<string | undefined> {
  return new Promise((resolve) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === 'string' ? reader.result : undefined);
    reader.onerror = () => resolve(undefined);
    reader.readAsDataURL(file);
  });
}

export async function importFileToDocument(file: File): Promise<GlossDocument> {
  const format = detectDocumentFormat(file.name);
  const now = Date.now();
  const docId = `doc-import-${now.toString(36)}-${Math.random().toString(36).slice(2, 6)}`;

  if (format === 'Image') {
    const dataUrl = await readFileAsDataUrl(file);
    return {
      id: docId,
      title: file.name.replace(/\.[^.]+$/, '') || file.name,
      relativePath: `imports/${file.name}`,
      format,
      pageCount: 1,
      fileSizeBytes: file.size,
      fingerprint: `b3:${file.size.toString(16)}-${now.toString(36).slice(-4)}`,
      createdAtMs: now,
      pages: [
        {
          pageIdx: 0,
          headerNote: `${file.name} · 图像资产`,
          imageDataUrl: dataUrl,
          passages: [
            {
              id: `${docId}-p0`,
              text: `已导入图像「${file.name}」（${formatByteSize(file.size)}），可直接开启「框选截图」截取任意局部区域入脑图。`,
              normRect: { x: 0.08, y: 0.84, width: 0.84, height: 0.1 },
            },
          ],
        },
      ],
    };
  }

  if (format === 'Markdown' || format === 'PlainText') {
    const rawText = await file.text();
    return buildDocumentFromText({
      id: docId,
      fileName: file.name,
      format,
      fileSizeBytes: file.size,
      rawText,
      nowMs: now,
    });
  }

  if (format === 'Pdf') {
    const buffer = await file.arrayBuffer();
    const pageCount = estimatePdfPageCount(buffer);
    const pages: DocumentPage[] = [];
    for (let i = 0; i < pageCount; i++) {
      pages.push({
        pageIdx: i,
        headerNote: `${file.name} · PDF 第 ${i + 1} / ${pageCount} 页`,
        passages: [
          {
            id: `${docId}-pdf-h-${i}`,
            heading: true,
            text: `${file.name.replace(/\.[^.]+$/, '')} · 第 ${i + 1} 页`,
            normRect: { x: 0.08, y: 0.1, width: 0.84, height: 0.07 },
          },
          {
            id: `${docId}-pdf-b-${i}`,
            text: `已导入 PDF 文档《${file.name}》（${formatByteSize(file.size)}，共检测到 ${pageCount} 页）。点击此段可高亮摘录入脑图，或开启顶部「框选截图」自由裁剪页面区域；Android 原生端将通过系统 PdfRenderer 与 128MB LRU 瓦片缓存进行高清光栅化。`,
            normRect: { x: 0.08, y: 0.22, width: 0.84, height: 0.22 },
          },
        ],
      });
    }
    return {
      id: docId,
      title: file.name.replace(/\.[^.]+$/, '') || file.name,
      relativePath: `imports/${file.name}`,
      format,
      pageCount,
      fileSizeBytes: file.size,
      fingerprint: `b3:${file.size.toString(16)}-${now.toString(36).slice(-4)}`,
      createdAtMs: now,
      pages,
    };
  }

  // EPUB fallback
  return buildDocumentFromText({
    id: docId,
    fileName: file.name,
    format,
    fileSizeBytes: file.size,
    rawText: `# ${file.name.replace(/\.[^.]+$/, '')}\n\n已导入 EPUB 文档《${file.name}》（${formatByteSize(file.size)}）。支持文本高亮摘录、框选截图、脑图联动与双向链接。`,
    nowMs: now,
  });
}
