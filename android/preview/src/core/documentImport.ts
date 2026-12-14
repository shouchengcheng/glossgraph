import { DocumentFormat, DocumentPage, GlossDocument } from './types';
import { registerPdfSession } from './pdfRenderer';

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

function readFileAsDataUrl(file: File): Promise<string | undefined> {
  return new Promise((resolve) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === 'string' ? reader.result : undefined);
    reader.onerror = () => resolve(undefined);
    reader.readAsDataURL(file);
  });
}

export async function importFileToDocument(file: File): Promise<GlossDocument> {
  if (file.size <= 0) {
    throw new Error(`文件《${file.name}》内容为空（0 字节），无法导入`);
  }

  const format = detectDocumentFormat(file.name);
  const now = Date.now();
  const docId = `doc-import-${now.toString(36)}-${Math.random().toString(36).slice(2, 6)}`;

  if (format === 'Image') {
    const dataUrl = await readFileAsDataUrl(file);
    if (!dataUrl) {
      throw new Error(`无法读取图像文件《${file.name}》`);
    }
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
          headerNote: `${file.name} · ${formatByteSize(file.size)}`,
          imageDataUrl: dataUrl,
          passages: [],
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
    const bytes = new Uint8Array(buffer);
    const opened = await registerPdfSession(docId, bytes, file.name);
    const pages: DocumentPage[] = [];
    for (let i = 0; i < opened.pageCount; i++) {
      pages.push({
        pageIdx: i,
        headerNote: `${file.name} · PDF 第 ${i + 1} / ${opened.pageCount} 页`,
        aspectRatio: opened.firstPageAspectRatio,
        passages: [],
      });
    }
    return {
      id: docId,
      title: file.name.replace(/\.[^.]+$/, '') || file.name,
      relativePath: `imports/${file.name}`,
      format,
      pageCount: opened.pageCount,
      fileSizeBytes: opened.byteLength,
      fingerprint: `b3:${opened.byteLength.toString(16)}-${now.toString(36).slice(-4)}`,
      isLivePdf: true,
      createdAtMs: now,
      pages,
    };
  }

  throw new Error(`暂不支持直接渲染 ${format} 格式文件《${file.name}》，请导入 PDF、图片或 Markdown/TXT 文档`);
}
