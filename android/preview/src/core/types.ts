export type AnnotationColor = 'Yellow' | 'Green' | 'Blue' | 'Pink' | 'Purple';

export interface AnnotationColorMeta {
  id: AnnotationColor;
  nameZh: string;
  hex: string;
  fillRgba: string;
  borderRgba: string;
}

export const ANNOTATION_COLORS: Record<AnnotationColor, AnnotationColorMeta> = {
  Yellow: {
    id: 'Yellow',
    nameZh: '琥珀黄',
    hex: '#E6C24C',
    fillRgba: 'rgba(230, 194, 76, 0.28)',
    borderRgba: 'rgba(230, 194, 76, 0.72)',
  },
  Green: {
    id: 'Green',
    nameZh: '苔藓绿',
    hex: '#5EB87A',
    fillRgba: 'rgba(94, 184, 122, 0.26)',
    borderRgba: 'rgba(94, 184, 122, 0.72)',
  },
  Blue: {
    id: 'Blue',
    nameZh: '晴空蓝',
    hex: '#5AA2E6',
    fillRgba: 'rgba(90, 162, 230, 0.26)',
    borderRgba: 'rgba(90, 162, 230, 0.72)',
  },
  Pink: {
    id: 'Pink',
    nameZh: '柔玫粉',
    hex: '#D97A9E',
    fillRgba: 'rgba(217, 122, 158, 0.26)',
    borderRgba: 'rgba(217, 122, 158, 0.72)',
  },
  Purple: {
    id: 'Purple',
    nameZh: '淡紫',
    hex: '#A484D9',
    fillRgba: 'rgba(164, 132, 217, 0.26)',
    borderRgba: 'rgba(164, 132, 217, 0.72)',
  },
};

export const ANNOTATION_COLOR_LIST: AnnotationColor[] = [
  'Yellow',
  'Green',
  'Blue',
  'Pink',
  'Purple',
];

export interface NormRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export type AnnotationStyleKind = 'Highlight' | 'Underline';

export type AnchorPayload =
  | {
      kind: 'Text';
      passageId?: string;
      normRect: NormRect;
      style: AnnotationStyleKind;
      color: AnnotationColor;
    }
  | {
      kind: 'Region';
      normRect: NormRect;
      imageBlobHash: string;
      previewLabel?: string;
      cropImageDataUrl?: string;
      pageAspectRatio?: number;
      color: AnnotationColor;
    };

export interface Anchor {
  id: string;
  docId: string;
  pageIdx: number;
  payload: AnchorPayload;
  createdAtMs: number;
}

export type DocumentFormat = 'Pdf' | 'Image' | 'Markdown' | 'PlainText' | 'Epub';

export const FORMAT_BADGE: Record<DocumentFormat, string> = {
  Pdf: 'PDF',
  Image: 'IMG',
  Markdown: 'MD',
  PlainText: 'TXT',
  Epub: 'EPUB',
};

export interface DocumentPassage {
  id: string;
  text: string;
  heading?: boolean;
  normRect: NormRect;
}

export interface DocumentDiagramBox {
  id: string;
  title: string;
  subtitle: string;
  normRect: NormRect;
  accentHex: string;
}

export interface DocumentPage {
  pageIdx: number;
  headerNote?: string;
  passages: DocumentPassage[];
  diagrams?: DocumentDiagramBox[];
  imageDataUrl?: string;
  aspectRatio?: number;
}

export interface GlossDocument {
  id: string;
  title: string;
  relativePath: string;
  format: DocumentFormat;
  pageCount: number;
  fileSizeBytes: number;
  fingerprint: string;
  pages: DocumentPage[];
  isLivePdf?: boolean;
  createdAtMs: number;
}

export interface Card {
  id: string;
  seqNo: number;
  anchorId: string | null;
  extraAnchorIds: string[];
  customTitle: string | null;
  color: AnnotationColor | null;
  excerptText: string;
  noteMarkdown: string;
  tags: string[];
  detachedImageDataUrl?: string;
  detachedImageLabel?: string;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface MindMapNode {
  id: string;
  cardId: string;
  parentId: string | null;
  x: number;
  y: number;
  collapsed: boolean;
  orderIndex: number;
}

export interface CardLink {
  id: string;
  sourceId: string;
  targetId: string;
  label: string | null;
  createdAtMs: number;
}

export interface WorkspaceSnapshot {
  documents: Record<string, GlossDocument>;
  anchors: Record<string, Anchor>;
  cards: Record<string, Card>;
  mindMapNodes: Record<string, MindMapNode>;
  cardLinks: Record<string, CardLink>;
  nextCardSeqNo: number;
}

export interface NodeSize {
  width: number;
  height: number;
}

export interface LayoutConfig {
  nodeWidth: number;
  nodeHeight: number;
  horizontalGap: number;
  verticalGap: number;
  treeGap: number;
  originX: number;
  originY: number;
}

export const DEFAULT_LAYOUT_CONFIG: LayoutConfig = {
  nodeWidth: 236,
  nodeHeight: 88,
  horizontalGap: 68,
  verticalGap: 24,
  treeGap: 52,
  originX: 48,
  originY: 48,
};

export function cardAllAnchorIds(card: Card): string[] {
  const ids: string[] = [];
  if (card.anchorId) ids.push(card.anchorId);
  for (const extra of card.extraAnchorIds) {
    if (!ids.includes(extra)) ids.push(extra);
  }
  return ids;
}

export function cardSeqLabel(card: Card): string {
  return `#${Math.max(1, card.seqNo)}`;
}

export function cardCustomTitleTrimmed(card: Card): string | null {
  const trimmed = card.customTitle?.trim();
  return trimmed && trimmed.length > 0 ? trimmed : null;
}

export function cardDisplayLabel(card: Card): string {
  return cardCustomTitleTrimmed(card) ?? cardSeqLabel(card);
}

/**
 * Returns the primary anchor for a card ONLY if both the anchor and its target
 * document still exist in the workspace snapshot. Cards retained after deleting
 * their source document have no resolvable anchor and cannot jump back.
 */
export function cardResolvableSourceAnchor(
  snapshot: WorkspaceSnapshot,
  card: Card
): Anchor | undefined {
  for (const aid of cardAllAnchorIds(card)) {
    const anchor = snapshot.anchors[aid];
    if (anchor && snapshot.documents[anchor.docId]) {
      return anchor;
    }
  }
  return undefined;
}
