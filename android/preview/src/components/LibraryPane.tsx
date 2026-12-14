import React, { useMemo, useRef, useState } from 'react';
import {
  FolderOpen,
  FileText,
  Image as ImageIcon,
  Upload,
  Search,
  LocateFixed,
  BookOpen,
  Plus,
  Link2,
  Trash2,
} from 'lucide-react';
import {
  ANNOTATION_COLORS,
  FORMAT_BADGE,
  GlossDocument,
  WorkspaceSnapshot,
  cardDisplayLabel,
  cardResolvableSourceAnchor,
  cardSeqLabel,
} from '../core/types';
import { buildLinkIndex } from '../core/layout';
import { getCardsBoundToDocument } from '../core/engine';
import { importFileToDocument } from '../core/documentImport';
import { RegionCropPreview } from './RegionCropPreview';
import { DeleteDocumentDialog } from './DeleteDocumentDialog';

interface LibraryPaneProps {
  mode: 'documents' | 'cards';
  snapshot: WorkspaceSnapshot;
  activeDocId: string | null;
  onOpenDocument: (docId: string) => void;
  onImportDocument: (doc: GlossDocument) => void;
  onImportError?: (message: string) => void;
  onDeleteDocument: (docId: string, keepCards: boolean) => void;
  onInspectCard: (cardId: string) => void;
  onLocateCardInMindMap: (cardId: string) => void;
  onJumpToSource: (cardId: string) => void;
  onCreateStandaloneCard: () => void;
}

function formatFileSize(bytes: number): string {
  if (bytes >= 1_000_000) return `${(bytes / 1_000_000).toFixed(1)} MB`;
  if (bytes >= 1_000) return `${Math.round(bytes / 1_000)} KB`;
  return `${bytes} B`;
}

export const LibraryPane: React.FC<LibraryPaneProps> = ({
  mode,
  snapshot,
  activeDocId,
  onOpenDocument,
  onImportDocument,
  onImportError,
  onDeleteDocument,
  onInspectCard,
  onLocateCardInMindMap,
  onJumpToSource,
  onCreateStandaloneCard,
}) => {
  const [query, setQuery] = useState('');
  const [selectedTag, setSelectedTag] = useState<string>('ALL');
  const [pendingDeleteDocId, setPendingDeleteDocId] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const linkIndex = useMemo(() => buildLinkIndex(snapshot.cardLinks), [snapshot.cardLinks]);

  const allTags = useMemo(() => {
    const set = new Set<string>();
    for (const c of Object.values(snapshot.cards)) {
      for (const t of c.tags) set.add(t);
    }
    return Array.from(set).sort();
  }, [snapshot.cards]);

  const docs = useMemo(() => {
    const q = query.trim().toLowerCase();
    return Object.values(snapshot.documents)
      .filter((d) => !q || d.title.toLowerCase().includes(q) || d.relativePath.toLowerCase().includes(q))
      .sort((a, b) => b.createdAtMs - a.createdAtMs);
  }, [snapshot.documents, query]);

  const cards = useMemo(() => {
    const q = query.trim().toLowerCase();
    return Object.values(snapshot.cards)
      .filter((c) => {
        if (selectedTag !== 'ALL' && !c.tags.includes(selectedTag)) return false;
        if (!q) return true;
        return (
          cardDisplayLabel(c).toLowerCase().includes(q) ||
          c.excerptText.toLowerCase().includes(q) ||
          c.noteMarkdown.toLowerCase().includes(q) ||
          c.tags.some((t) => t.toLowerCase().includes(q))
        );
      })
      .sort((a, b) => b.seqNo - a.seqNo);
  }, [snapshot.cards, query, selectedTag]);

  const handleFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const files = e.target.files ? Array.from(e.target.files) : [];
    if (files.length === 0) return;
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

  const pendingDeleteDoc = pendingDeleteDocId
    ? snapshot.documents[pendingDeleteDocId] ?? null
    : null;
  const pendingDeleteCardCount = pendingDeleteDoc
    ? getCardsBoundToDocument(snapshot, pendingDeleteDoc.id).length
    : 0;

  const inMindMapSet = useMemo(
    () => new Set(Object.values(snapshot.mindMapNodes).map((n) => n.cardId)),
    [snapshot.mindMapNodes]
  );

  return (
    <section
      aria-label={mode === 'documents' ? '工作区文档库' : '知识卡片库'}
      className="flex h-full flex-col bg-[#16171A] overflow-hidden"
    >
      {/* Header & Search */}
      <div className="border-b border-white/[0.08] bg-[#1D1F23] px-4 py-3 space-y-3">
        <div className="flex items-center justify-between gap-3">
          <div>
            <h2 className="text-base font-semibold text-[#ECEEF2]">
              {mode === 'documents' ? 'Folder-First 工作区文档' : '知识卡片库'}
            </h2>
            <p className="text-xs text-[#9CA3AF] mt-0.5 font-mono-tabular">
              {mode === 'documents'
                ? `${Object.keys(snapshot.documents).length} 份文档 · .glossgraph/glossgraph.db`
                : `${Object.keys(snapshot.cards).length} 张卡片 · ${Object.keys(snapshot.cardLinks).length} 条双向链接`}
            </p>
          </div>

          {mode === 'documents' ? (
            <>
              <input
                ref={fileInputRef}
                type="file"
                multiple
                accept=".pdf,.md,.markdown,.txt,.png,.jpg,.jpeg,.webp,.epub"
                onChange={handleFileChange}
                className="hidden"
              />
              <button
                type="button"
                onClick={() => fileInputRef.current?.click()}
                className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl bg-[#0A84FF] px-3.5 text-xs font-medium text-white hover:bg-[#0070E0] whitespace-nowrap shrink-0"
              >
                <Upload className="h-3.5 w-3.5" />
                <span>导入文档</span>
              </button>
            </>
          ) : (
            <button
              type="button"
              onClick={onCreateStandaloneCard}
              className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl bg-[#0A84FF] px-3.5 text-xs font-medium text-white hover:bg-[#0070E0] whitespace-nowrap shrink-0"
            >
              <Plus className="h-3.5 w-3.5" />
              <span>新建卡片</span>
            </button>
          )}
        </div>

        <div className="relative">
          <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-[#6B7280]" />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={mode === 'documents' ? '筛选文档名称或路径…' : '检索摘录、批注或标签…'}
            aria-label={mode === 'documents' ? '筛选文档' : '检索卡片'}
            className="w-full rounded-xl bg-[#16171A] pl-9 pr-3 py-2.5 text-sm text-[#ECEEF2] placeholder-[#6B7280] border border-white/10 focus:border-[#0A84FF] focus:outline-none"
          />
        </div>

        {mode === 'cards' && allTags.length > 0 && (
          <div className="flex items-center gap-1.5 overflow-x-auto pb-0.5">
            <button
              type="button"
              onClick={() => setSelectedTag('ALL')}
              className={`min-h-[32px] rounded-lg px-2.5 text-xs font-medium whitespace-nowrap shrink-0 transition-colors ${
                selectedTag === 'ALL'
                  ? 'bg-[#ECEEF2] text-[#16171A]'
                  : 'bg-[#25282E] text-[#9CA3AF] hover:text-[#ECEEF2]'
              }`}
            >
              全部
            </button>
            {allTags.map((tag) => (
              <button
                key={tag}
                type="button"
                onClick={() => setSelectedTag(tag)}
                className={`min-h-[32px] rounded-lg px-2.5 text-xs font-medium whitespace-nowrap shrink-0 transition-colors ${
                  selectedTag === tag
                    ? 'bg-[#ECEEF2] text-[#16171A]'
                    : 'bg-[#25282E] text-[#9CA3AF] hover:text-[#ECEEF2]'
                }`}
              >
                {tag}
              </button>
            ))}
          </div>
        )}
      </div>

      {/* Scrollable List */}
      <div className="flex-1 overflow-y-auto px-4 py-4">
        <div className="mx-auto max-w-4xl space-y-2.5">
          {mode === 'documents' ? (
            docs.length === 0 ? (
              <div className="py-16 text-center text-sm text-[#9CA3AF]">
                未找到匹配的文档
              </div>
            ) : (
              docs.map((doc) => {
                const boundCardsCount = getCardsBoundToDocument(snapshot, doc.id).length;
                const isActive = doc.id === activeDocId;
                return (
                  <div
                    key={doc.id}
                    className={`w-full rounded-xl p-4 transition-colors border flex items-center gap-3 ${
                      isActive
                        ? 'bg-[#25282E] border-[#0A84FF]/60'
                        : 'bg-[#1D1F23] border-white/[0.08] hover:bg-[#25282E]'
                    }`}
                  >
                    <button
                      type="button"
                      onClick={() => onOpenDocument(doc.id)}
                      className="min-w-0 flex-1 text-left flex items-start gap-3.5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0A84FF] rounded-lg"
                    >
                      <div className="mt-0.5 flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-[#25282E] text-[#93C5FD] border border-white/[0.08]">
                        {doc.format === 'Image' ? (
                          <ImageIcon className="h-5 w-5" />
                        ) : doc.format === 'Pdf' ? (
                          <FolderOpen className="h-5 w-5" />
                        ) : (
                          <FileText className="h-5 w-5" />
                        )}
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center justify-between gap-2">
                          <h3 className="text-sm font-semibold text-[#ECEEF2] truncate">
                            {doc.title}
                          </h3>
                          <span className="font-mono-tabular text-xs text-[#9CA3AF] shrink-0">
                            {FORMAT_BADGE[doc.format]}
                          </span>
                        </div>
                        <div className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-[#9CA3AF] font-mono-tabular">
                          <span>{doc.pageCount} 页</span>
                          <span aria-hidden="true">·</span>
                          <span>{formatFileSize(doc.fileSizeBytes)}</span>
                          <span aria-hidden="true">·</span>
                          <span>{boundCardsCount} 张关联卡片</span>
                          <span aria-hidden="true">·</span>
                          <span className="truncate">{doc.relativePath}</span>
                        </div>
                      </div>
                    </button>

                    <button
                      type="button"
                      aria-label={`删除文档 ${doc.title}`}
                      title="删除文档"
                      onClick={(e) => {
                        e.stopPropagation();
                        setPendingDeleteDocId(doc.id);
                      }}
                      className="inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-[#25282E] text-[#9CA3AF] hover:bg-[#E55353]/20 hover:text-[#F87171] border border-white/[0.06] transition-colors"
                    >
                      <Trash2 className="h-4 w-4" />
                    </button>
                  </div>
                );
              })
            )
          ) : cards.length === 0 ? (
            <div className="py-16 text-center text-sm text-[#9CA3AF]">
              暂无符合条件的知识卡片
            </div>
          ) : (
            cards.map((card) => {
              const colorMeta = card.color ? ANNOTATION_COLORS[card.color] : null;
              const inMap = inMindMapSet.has(card.id);
              const primaryAnchor = cardResolvableSourceAnchor(snapshot, card);
              const isRegionCard = primaryAnchor?.payload.kind === 'Region';
              const linksCount =
                (linkIndex.outgoing[card.id]?.length ?? 0) +
                (linkIndex.incoming[card.id]?.length ?? 0);

              return (
                <div
                  key={card.id}
                  className="rounded-xl bg-[#1D1F23] border border-white/[0.08] hover:border-white/20 transition-colors p-4"
                >
                  <div className="flex items-start justify-between gap-3">
                    <button
                      type="button"
                      onClick={() => onInspectCard(card.id)}
                      className="min-w-0 flex-1 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0A84FF] rounded"
                    >
                      <div className="flex items-center gap-2">
                        {colorMeta && (
                          <span
                            className="h-2.5 w-2.5 rounded-full shrink-0"
                            style={{ backgroundColor: colorMeta.hex }}
                            aria-hidden="true"
                          />
                        )}
                        <h3 className="text-sm font-semibold text-[#ECEEF2] truncate">
                          {cardDisplayLabel(card)}
                        </h3>
                      </div>
                      {isRegionCard && primaryAnchor ? (
                        <div className="mt-2 max-w-[280px]">
                          <RegionCropPreview
                            anchor={primaryAnchor}
                            document={snapshot.documents[primaryAnchor.docId]}
                            maxHeight={110}
                            fallbackWidth={256}
                          />
                        </div>
                      ) : card.detachedImageDataUrl ? (
                        <div className="mt-2 max-w-[280px] rounded-lg bg-[#1A1C20] border border-white/[0.08] p-2">
                          <img
                            src={card.detachedImageDataUrl}
                            alt={card.detachedImageLabel ?? '已保留的区域截图'}
                            className="w-full h-auto max-h-[110px] object-contain rounded bg-white"
                          />
                        </div>
                      ) : null}
                      {card.excerptText && (
                        <p className="mt-1.5 text-[13px] leading-relaxed text-[#C8CFD8] line-clamp-2">
                          {card.excerptText}
                        </p>
                      )}
                      <div className="mt-2 flex flex-wrap items-center gap-2 text-xs text-[#8E96A4] font-mono-tabular">
                        <span>{cardSeqLabel(card)}</span>
                        <span aria-hidden="true">·</span>
                        <span>{inMap ? '已在脑图' : '未入脑图'}</span>
                        {!primaryAnchor && (
                          <>
                            <span aria-hidden="true">·</span>
                            <span className="font-sans text-[#9CA3AF]">无原文回溯</span>
                          </>
                        )}
                        {linksCount > 0 && (
                          <>
                            <span aria-hidden="true">·</span>
                            <span className="inline-flex items-center gap-1 text-[#93C5FD]">
                              <Link2 className="h-3 w-3" />
                              {linksCount} 条双链
                            </span>
                          </>
                        )}
                        {card.tags.length > 0 && (
                          <>
                            <span aria-hidden="true">·</span>
                            <span className="font-sans text-[#9CA3AF]">
                              {card.tags.join(' / ')}
                            </span>
                          </>
                        )}
                      </div>
                    </button>

                    <div className="flex items-center gap-1 shrink-0">
                      {primaryAnchor && (
                        <button
                          type="button"
                          aria-label={`回溯原文 ${cardDisplayLabel(card)}`}
                          onClick={() => onJumpToSource(card.id)}
                          className="inline-flex h-9 w-9 items-center justify-center rounded-lg bg-[#25282E] text-[#9CA3AF] hover:text-[#0A84FF] hover:bg-[#2E323A]"
                        >
                          <BookOpen className="h-4 w-4" />
                        </button>
                      )}
                      <button
                        type="button"
                        aria-label={`定位脑图 ${cardDisplayLabel(card)}`}
                        onClick={() => onLocateCardInMindMap(card.id)}
                        className="inline-flex h-9 w-9 items-center justify-center rounded-lg bg-[#25282E] text-[#9CA3AF] hover:text-[#ECEEF2] hover:bg-[#2E323A]"
                      >
                        <LocateFixed className="h-4 w-4" />
                      </button>
                    </div>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </div>

      <DeleteDocumentDialog
        document={pendingDeleteDoc}
        linkedCardCount={pendingDeleteCardCount}
        onCancel={() => setPendingDeleteDocId(null)}
        onConfirmDelete={(docId, keepCards) => {
          onDeleteDocument(docId, keepCards);
          setPendingDeleteDocId(null);
        }}
      />
    </section>
  );
};
