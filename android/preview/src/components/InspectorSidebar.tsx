import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  BookOpen,
  Check,
  Edit3,
  FileText,
  FolderOpen,
  Layers,
  Link2,
  MapPin,
  Plus,
  Trash2,
  Upload,
  X,
} from 'lucide-react';
import {
  ANNOTATION_COLORS,
  ANNOTATION_COLOR_LIST,
  AnnotationColor,
  Card,
  FORMAT_BADGE,
  GlossDocument,
  WorkspaceSnapshot,
  cardCustomTitleTrimmed,
  cardDisplayLabel,
  cardResolvableSourceAnchor,
  cardSeqLabel,
} from '../core/types';
import { buildLinkIndex } from '../core/layout';
import { getCardsBoundToDocument } from '../core/engine';
import { importFileToDocument } from '../core/documentImport';
import { MarkdownRenderer } from './MarkdownRenderer';
import { RegionCropPreview } from './RegionCropPreview';

export type InspectorTabId = 'documents' | 'cards' | 'detail';

interface InspectorSidebarProps {
  snapshot: WorkspaceSnapshot;
  activeTab: InspectorTabId;
  activeDocId: string | null;
  selectedCardId: string | null;
  selectedTagFilter: string | null;
  onSelectTab: (tab: InspectorTabId) => void;
  onOpenDocument: (docId: string) => void;
  onImportDocument: (doc: GlossDocument) => void;
  onImportError?: (message: string) => void;
  onDeleteDocument: (docId: string, keepCards: boolean) => void;
  onSelectCard: (cardId: string) => void;
  onSelectTagFilter: (tag: string | null) => void;
  onUpdateCard: (
    cardId: string,
    patch: {
      customTitle?: string | null;
      noteMarkdown?: string;
      color?: AnnotationColor | null;
      tags?: string[];
    }
  ) => void;
  onJumpToSource: (cardId: string) => void;
  onLocateInMindMap: (cardId: string) => void;
  onAddLink: (sourceId: string, targetId: string, label: string | null) => void;
  onRemoveLink: (linkId: string) => void;
  onDeleteCardPermanently: (cardId: string) => void;
}

/**
 * Fixed 340px right collapsible inspector matching Rust desktop `WorkspaceInspectorPanel`:
 * 3 tabs (`文档 | 卡片 | 详情`), whole-card click switch, pure screenshot preview,
 * `#seqNo` tap/double-tap inline rename, Markdown render/edit toggle, tag chips,
 * bidirectional links, and cascade deletion.
 */
export const InspectorSidebar: React.FC<InspectorSidebarProps> = ({
  snapshot,
  activeTab,
  activeDocId,
  selectedCardId,
  selectedTagFilter,
  onSelectTab,
  onOpenDocument,
  onImportDocument,
  onImportError,
  onDeleteDocument,
  onSelectCard,
  onSelectTagFilter,
  onUpdateCard,
  onJumpToSource,
  onLocateInMindMap,
  onAddLink,
  onRemoveLink,
  onDeleteCardPermanently,
}) => {
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [pendingDeleteDocId, setPendingDeleteDocId] = useState<string | null>(null);

  // Detail tab inline editing state
  const card: Card | null = selectedCardId ? snapshot.cards[selectedCardId] ?? null : null;
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState('');
  const [editingNote, setEditingNote] = useState(false);
  const [noteDraft, setNoteDraft] = useState('');
  const [tagDraft, setTagDraft] = useState('');
  const [linkTargetId, setLinkTargetId] = useState('');

  useEffect(() => {
    setEditingTitle(false);
    setEditingNote(false);
    setTitleDraft(card?.customTitle ?? '');
    setNoteDraft(card?.noteMarkdown ?? '');
    setTagDraft('');
    setLinkTargetId('');
  }, [card?.id, card?.customTitle, card?.noteMarkdown]);

  const docs = useMemo(() => Object.values(snapshot.documents), [snapshot.documents]);
  const allTags = useMemo(() => {
    const set = new Set<string>();
    Object.values(snapshot.cards).forEach((c) => c.tags.forEach((t) => set.add(t)));
    return Array.from(set).sort();
  }, [snapshot.cards]);

  const filteredCards = useMemo(() => {
    return Object.values(snapshot.cards)
      .filter((c) => !selectedTagFilter || c.tags.includes(selectedTagFilter))
      .sort((a, b) => b.seqNo - a.seqNo);
  }, [snapshot.cards, selectedTagFilter]);

  const linkIndex = useMemo(() => buildLinkIndex(snapshot.cardLinks), [snapshot.cardLinks]);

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

  const commitTitle = () => {
    if (!card) return;
    onUpdateCard(card.id, { customTitle: titleDraft.trim() || null });
    setEditingTitle(false);
  };

  const commitNote = () => {
    if (!card) return;
    onUpdateCard(card.id, { noteMarkdown: noteDraft });
    setEditingNote(false);
  };

  const pendingDoc = pendingDeleteDocId ? snapshot.documents[pendingDeleteDocId] : null;
  const pendingBoundCount = pendingDoc
    ? getCardsBoundToDocument(snapshot, pendingDoc.id).length
    : 0;

  return (
    <aside
      aria-label="右侧检查器"
      data-testid="desktop-inspector"
      className="flex h-full w-[340px] shrink-0 flex-col border-l border-white/[0.08] bg-[#1D1F23] overflow-hidden"
    >
      <input
        ref={fileInputRef}
        type="file"
        multiple
        accept=".pdf,.md,.markdown,.txt,.png,.jpg,.jpeg,.webp,.epub"
        onChange={handleImportFiles}
        className="hidden"
      />

      {/* 3-Tab Header: 文档 | 卡片 | 详情 */}
      <div
        role="tablist"
        aria-label="检查器标签页"
        className="grid grid-cols-3 gap-1 border-b border-white/[0.08] p-2 shrink-0"
      >
        {(
          [
            { id: 'documents', label: '文档', Icon: FolderOpen },
            { id: 'cards', label: '卡片', Icon: Layers },
            { id: 'detail', label: '详情', Icon: FileText },
          ] as const
        ).map(({ id, label, Icon }) => {
          const active = activeTab === id;
          return (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => onSelectTab(id)}
              className={`inline-flex min-h-[36px] items-center justify-center gap-1.5 rounded-lg text-xs font-medium transition-colors ${
                active
                  ? 'bg-[#0A84FF]/20 text-[#ECEEF2] border border-[#0A84FF]/60'
                  : 'bg-[#25282E]/70 text-[#9CA3AF] hover:text-[#ECEEF2] border border-transparent'
              }`}
            >
              <Icon className="h-3.5 w-3.5" />
              <span>{label}</span>
            </button>
          );
        })}
      </div>

      {/* Tab Body */}
      <div className="flex-1 overflow-y-auto p-3 space-y-3">
        {activeTab === 'documents' && (
          <>
            <div className="flex items-center justify-between">
              <span className="text-xs font-semibold text-[#ECEEF2]">
                工作区文档 ({docs.length})
              </span>
              <button
                type="button"
                onClick={() => fileInputRef.current?.click()}
                className="inline-flex min-h-[32px] items-center gap-1 rounded-lg bg-[#25282E] px-2.5 text-xs font-medium text-[#ECEEF2] border border-white/10 hover:bg-[#2E323A]"
              >
                <Upload className="h-3 w-3" />
                <span>导入</span>
              </button>
            </div>
            <div className="space-y-2">
              {docs.map((doc) => {
                const isActive = doc.id === activeDocId;
                const boundCount = getCardsBoundToDocument(snapshot, doc.id).length;
                return (
                  <div
                    key={doc.id}
                    className={`flex items-center gap-2 rounded-xl border p-2.5 transition-colors ${
                      isActive
                        ? 'border-[#0A84FF]/60 bg-[#0A84FF]/12'
                        : 'border-white/[0.08] bg-[#25282E] hover:bg-[#2A2E35]'
                    }`}
                  >
                    <button
                      type="button"
                      onClick={() => onOpenDocument(doc.id)}
                      className="min-w-0 flex-1 text-left"
                    >
                      <div className="truncate text-[13px] font-medium text-[#ECEEF2]">
                        {doc.title}
                      </div>
                      <div className="mt-0.5 text-[11px] text-[#9CA3AF]">
                        {FORMAT_BADGE[doc.format]} · {doc.pageCount} 页 · {boundCount} 张卡片
                      </div>
                    </button>
                    <button
                      type="button"
                      aria-label={`删除文档 ${doc.title}`}
                      onClick={() => setPendingDeleteDocId(doc.id)}
                      className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-[#E55353]/15 hover:text-[#F87171]"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                );
              })}
            </div>
          </>
        )}

        {activeTab === 'cards' && (
          <>
            {allTags.length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                <button
                  type="button"
                  onClick={() => onSelectTagFilter(null)}
                  className={`rounded-md px-2 py-1 text-[11px] font-medium border ${
                    selectedTagFilter === null
                      ? 'border-[#0A84FF] bg-[#0A84FF]/20 text-[#ECEEF2]'
                      : 'border-white/10 bg-[#25282E] text-[#9CA3AF]'
                  }`}
                >
                  全部 ({Object.keys(snapshot.cards).length})
                </button>
                {allTags.map((tag) => {
                  const active = selectedTagFilter === tag;
                  return (
                    <button
                      key={tag}
                      type="button"
                      onClick={() => onSelectTagFilter(active ? null : tag)}
                      className={`rounded-md px-2 py-1 text-[11px] font-medium border ${
                        active
                          ? 'border-[#0A84FF] bg-[#0A84FF]/20 text-[#ECEEF2]'
                          : 'border-white/10 bg-[#25282E] text-[#9CA3AF] hover:text-[#ECEEF2]'
                      }`}
                    >
                      #{tag}
                    </button>
                  );
                })}
              </div>
            )}
            <div className="space-y-2">
              {filteredCards.map((c) => {
                const isSelected = c.id === selectedCardId;
                const colorMeta = c.color ? ANNOTATION_COLORS[c.color] : null;
                return (
                  <button
                    key={c.id}
                    type="button"
                    onClick={() => {
                      onSelectCard(c.id);
                      onSelectTab('detail');
                      onLocateInMindMap(c.id);
                    }}
                    className={`w-full rounded-xl border p-2.5 text-left transition-colors ${
                      isSelected
                        ? 'border-[#0A84FF]/60 bg-[#0A84FF]/12'
                        : 'border-white/[0.08] bg-[#25282E] hover:bg-[#2A2E35]'
                    }`}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate text-[13px] font-semibold text-[#ECEEF2]">
                        {cardDisplayLabel(c)}
                      </span>
                      {colorMeta && (
                        <span
                          className="h-2.5 w-2.5 rounded-full shrink-0"
                          style={{ backgroundColor: colorMeta.hex }}
                        />
                      )}
                    </div>
                    {c.excerptText && (
                      <p className="mt-1 line-clamp-2 text-xs text-[#9CA3AF]">{c.excerptText}</p>
                    )}
                    {c.tags.length > 0 && (
                      <div className="mt-1.5 flex flex-wrap gap-1 text-[10px] text-[#93C5FD]">
                        {c.tags.map((t) => (
                          <span key={t}>#{t}</span>
                        ))}
                      </div>
                    )}
                  </button>
                );
              })}
            </div>
          </>
        )}

        {activeTab === 'detail' &&
          (!card ? (
            <div className="flex h-48 items-center justify-center text-center text-xs text-[#9CA3AF]">
              在脑图或「卡片」列表中选择一张卡片查看详情
            </div>
          ) : (
            (() => {
              const primaryAnchor = cardResolvableSourceAnchor(snapshot, card);
              const isRegion = primaryAnchor?.payload.kind === 'Region';
              const outgoing = linkIndex.outgoing[card.id] ?? [];
              const incoming = linkIndex.incoming[card.id] ?? [];
              const linkCandidates = Object.values(snapshot.cards).filter(
                (other) =>
                  other.id !== card.id && !outgoing.some((l) => l.targetId === other.id)
              );

              return (
                <div className="space-y-3.5">
                  {/* Default `#seqNo` header with click / double-click inline rename */}
                  {editingTitle ? (
                    <div className="flex items-center gap-1.5">
                      <input
                        type="text"
                        aria-label="自定义卡片标题"
                        value={titleDraft}
                        onChange={(e) => setTitleDraft(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') commitTitle();
                          if (e.key === 'Escape') setEditingTitle(false);
                        }}
                        placeholder={cardSeqLabel(card)}
                        autoFocus
                        className="min-w-0 flex-1 rounded-lg border border-[#0A84FF] bg-[#16171A] px-2.5 py-1.5 text-xs text-[#ECEEF2] focus:outline-none"
                      />
                      <button
                        type="button"
                        aria-label="保存卡片标题"
                        onClick={commitTitle}
                        className="inline-flex h-8 w-8 items-center justify-center rounded-lg bg-[#0A84FF] text-white"
                      >
                        <Check className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  ) : (
                    <button
                      type="button"
                      data-testid="inspector-card-title"
                      onClick={() => setEditingTitle(true)}
                      onDoubleClick={() => setEditingTitle(true)}
                      className="group flex w-full items-center justify-between rounded-xl border border-white/[0.08] bg-[#25282E] px-3 py-2 text-left hover:border-[#0A84FF]/60"
                    >
                      <div className="min-w-0">
                        <div className="truncate text-sm font-semibold text-[#ECEEF2]">
                          {cardCustomTitleTrimmed(card) ?? cardSeqLabel(card)}
                        </div>
                        <div className="text-[11px] text-[#8E96A4]">
                          {cardSeqLabel(card)} · 点击或双击命名
                        </div>
                      </div>
                      <Edit3 className="h-3.5 w-3.5 shrink-0 text-[#8E96A4] group-hover:text-[#0A84FF]" />
                    </button>
                  )}

                  {/* Pure Region Screenshot Preview */}
                  {isRegion && primaryAnchor && primaryAnchor.payload.kind === 'Region' ? (
                    <RegionCropPreview
                      anchor={primaryAnchor}
                      document={snapshot.documents[primaryAnchor.docId]}
                      maxHeight={200}
                      fallbackWidth={308}
                    />
                  ) : card.detachedImageDataUrl ? (
                    <div className="overflow-hidden rounded-lg border border-white/10 bg-white">
                      <img
                        src={card.detachedImageDataUrl}
                        alt={card.detachedImageLabel ?? '卡片截图'}
                        className="block w-full h-auto max-h-[200px] object-contain"
                      />
                    </div>
                  ) : null}

                  {/* Color Selector */}
                  <div className="flex items-center gap-2">
                    <span className="text-[11px] text-[#9CA3AF]">颜色</span>
                    <div className="flex items-center gap-1.5">
                      {ANNOTATION_COLOR_LIST.map((col) => {
                        const meta = ANNOTATION_COLORS[col];
                        const selected = card.color === col;
                        return (
                          <button
                            key={col}
                            type="button"
                            aria-label={`设置颜色 ${meta.nameZh}`}
                            onClick={() => onUpdateCard(card.id, { color: col })}
                            className={`h-6 w-6 rounded-full transition-transform ${
                              selected
                                ? 'ring-2 ring-white ring-offset-2 ring-offset-[#1D1F23] scale-105'
                                : 'opacity-75 hover:opacity-100'
                            }`}
                            style={{ backgroundColor: meta.hex }}
                          />
                        );
                      })}
                    </div>
                  </div>

                  {/* Markdown Note Render / Edit */}
                  <div className="space-y-1.5">
                    <div className="flex items-center justify-between">
                      <span className="text-[11px] font-medium text-[#9CA3AF]">Markdown 批注</span>
                      <button
                        type="button"
                        onClick={() => (editingNote ? commitNote() : setEditingNote(true))}
                        className="text-[11px] font-medium text-[#60A5FA] hover:underline"
                      >
                        {editingNote ? '保存批注' : '编辑'}
                      </button>
                    </div>
                    {editingNote ? (
                      <textarea
                        aria-label="编辑 Markdown 批注"
                        rows={4}
                        value={noteDraft}
                        onChange={(e) => setNoteDraft(e.target.value)}
                        className="w-full rounded-lg border border-[#0A84FF] bg-[#16171A] p-2.5 text-xs text-[#ECEEF2] focus:outline-none"
                      />
                    ) : (
                      <div
                        role="button"
                        tabIndex={0}
                        onClick={() => setEditingNote(true)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' || e.key === ' ') setEditingNote(true);
                        }}
                        className="rounded-lg border border-white/[0.08] bg-[#25282E] p-2.5 text-xs cursor-text hover:border-white/20"
                      >
                        {card.noteMarkdown.trim() ? (
                          <MarkdownRenderer markdown={card.noteMarkdown} compact />
                        ) : (
                          <span className="text-[#6B7280]">点击添加 Markdown 批注…</span>
                        )}
                      </div>
                    )}
                  </div>

                  {/* Tags */}
                  <div className="space-y-1.5">
                    <span className="text-[11px] font-medium text-[#9CA3AF]">标签</span>
                    <div className="flex flex-wrap gap-1.5">
                      {card.tags.map((tag) => (
                        <span
                          key={tag}
                          className="inline-flex items-center gap-1 rounded-md bg-[#0A84FF]/15 px-2 py-0.5 text-[11px] text-[#93C5FD] border border-[#0A84FF]/30"
                        >
                          <span>#{tag}</span>
                          <button
                            type="button"
                            aria-label={`移除标签 ${tag}`}
                            onClick={() =>
                              onUpdateCard(card.id, {
                                tags: card.tags.filter((t) => t !== tag),
                              })
                            }
                            className="hover:text-white"
                          >
                            <X className="h-3 w-3" />
                          </button>
                        </span>
                      ))}
                    </div>
                    <form
                      onSubmit={(e) => {
                        e.preventDefault();
                        const cleaned = tagDraft.trim().replace(/^#/, '');
                        if (cleaned && !card.tags.includes(cleaned)) {
                          onUpdateCard(card.id, { tags: [...card.tags, cleaned] });
                        }
                        setTagDraft('');
                      }}
                      className="flex items-center gap-1.5"
                    >
                      <input
                        type="text"
                        aria-label="新增标签"
                        value={tagDraft}
                        onChange={(e) => setTagDraft(e.target.value)}
                        placeholder="输入标签后回车"
                        className="min-w-0 flex-1 rounded-lg border border-white/10 bg-[#16171A] px-2.5 py-1.5 text-xs text-[#ECEEF2] focus:border-[#0A84FF] focus:outline-none"
                      />
                      <button
                        type="submit"
                        className="inline-flex h-8 items-center rounded-lg bg-[#25282E] px-2.5 text-xs text-[#ECEEF2] border border-white/10 hover:bg-[#2E323A]"
                      >
                        <Plus className="h-3.5 w-3.5" />
                      </button>
                    </form>
                  </div>

                  {/* Bidirectional Links */}
                  <div className="space-y-1.5">
                    <div className="flex items-center gap-1 text-[11px] font-medium text-[#9CA3AF]">
                      <Link2 className="h-3.5 w-3.5" />
                      <span>
                        双向链接 · 正链 {outgoing.length} · 反链 {incoming.length}
                      </span>
                    </div>
                    <div className="space-y-1">
                      {outgoing.map((lnk) => {
                        const target = snapshot.cards[lnk.targetId];
                        if (!target) return null;
                        return (
                          <div
                            key={lnk.id}
                            className="flex items-center justify-between rounded-lg bg-[#25282E] px-2.5 py-1.5 text-xs"
                          >
                            <button
                              type="button"
                              onClick={() => {
                                onSelectCard(target.id);
                                onLocateInMindMap(target.id);
                              }}
                              className="truncate text-[#93C5FD] hover:underline"
                            >
                              → {cardDisplayLabel(target)}
                            </button>
                            <button
                              type="button"
                              aria-label={`移除链接 ${cardDisplayLabel(target)}`}
                              onClick={() => onRemoveLink(lnk.id)}
                              className="text-[#6B7280] hover:text-[#F87171]"
                            >
                              <X className="h-3 w-3" />
                            </button>
                          </div>
                        );
                      })}
                      {incoming.map((lnk) => {
                        const src = snapshot.cards[lnk.sourceId];
                        if (!src) return null;
                        return (
                          <button
                            key={lnk.id}
                            type="button"
                            onClick={() => {
                              onSelectCard(src.id);
                              onLocateInMindMap(src.id);
                            }}
                            className="flex w-full items-center rounded-lg bg-[#25282E]/70 px-2.5 py-1.5 text-left text-xs text-[#93C5FD] hover:bg-[#25282E]"
                          >
                            ← {cardDisplayLabel(src)}
                          </button>
                        );
                      })}
                    </div>
                    {linkCandidates.length > 0 && (
                      <div className="flex items-center gap-1.5">
                        <select
                          aria-label="选择双链目标卡片"
                          value={linkTargetId}
                          onChange={(e) => setLinkTargetId(e.target.value)}
                          className="min-w-0 flex-1 rounded-lg border border-white/10 bg-[#16171A] px-2 py-1.5 text-xs text-[#ECEEF2]"
                        >
                          <option value="">添加双链至…</option>
                          {linkCandidates.map((cand) => (
                            <option key={cand.id} value={cand.id}>
                              {cardDisplayLabel(cand)}
                            </option>
                          ))}
                        </select>
                        <button
                          type="button"
                          disabled={!linkTargetId}
                          onClick={() => {
                            if (linkTargetId) {
                              onAddLink(card.id, linkTargetId, null);
                              setLinkTargetId('');
                            }
                          }}
                          className="inline-flex h-8 items-center rounded-lg bg-[#0A84FF] px-2.5 text-xs font-medium text-white disabled:opacity-40"
                        >
                          建链
                        </button>
                      </div>
                    )}
                  </div>

                  {/* Source Jump & Cascade Delete */}
                  <div className="flex flex-col gap-2 pt-2 border-t border-white/[0.08]">
                    <div className="flex gap-2">
                      {primaryAnchor && (
                        <button
                          type="button"
                          onClick={() => onJumpToSource(card.id)}
                          className="inline-flex min-h-[38px] flex-1 items-center justify-center gap-1.5 rounded-xl bg-[#0A84FF] px-3 text-xs font-medium text-white hover:bg-[#0070E0]"
                        >
                          <BookOpen className="h-3.5 w-3.5" />
                          <span>回溯原文 P{primaryAnchor.pageIdx + 1}</span>
                        </button>
                      )}
                      <button
                        type="button"
                        onClick={() => onLocateInMindMap(card.id)}
                        className="inline-flex min-h-[38px] items-center justify-center gap-1 rounded-xl bg-[#25282E] px-3 text-xs font-medium text-[#ECEEF2] border border-white/10 hover:bg-[#2E323A]"
                      >
                        <MapPin className="h-3.5 w-3.5" />
                        <span>定位</span>
                      </button>
                    </div>
                    <button
                      type="button"
                      onClick={() => onDeleteCardPermanently(card.id)}
                      className="inline-flex min-h-[38px] w-full items-center justify-center gap-1.5 rounded-xl border border-[#E55353]/30 bg-[#E55353]/10 text-xs font-medium text-[#F87171] hover:bg-[#E55353]/20"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                      <span>彻底级联删除卡片</span>
                    </button>
                  </div>
                </div>
              );
            })()
          ))}
      </div>

      {/* Document Delete Confirmation Dialog */}
      {pendingDoc && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4">
          <div
            role="dialog"
            aria-label="删除文档确认"
            className="w-full max-w-sm rounded-2xl border border-white/12 bg-[#25282E] p-5 shadow-2xl space-y-4"
          >
            <h3 className="text-sm font-semibold text-[#ECEEF2]">删除文档《{pendingDoc.title}》</h3>
            <p className="text-xs leading-relaxed text-[#9CA3AF]">
              {pendingBoundCount > 0
                ? `该文档关联了 ${pendingBoundCount} 张知识卡片。可选择保留卡片（移除回溯锚点并保留截图）或连同卡片一并删除。`
                : '该文档未关联知识卡片，确认删除？'}
            </p>
            <div className="flex flex-col gap-2">
              {pendingBoundCount > 0 && (
                <button
                  type="button"
                  onClick={() => {
                    onDeleteDocument(pendingDoc.id, true);
                    setPendingDeleteDocId(null);
                  }}
                  className="min-h-[40px] rounded-xl bg-[#0A84FF] px-3 text-xs font-medium text-white hover:bg-[#0070E0]"
                >
                  删除文档，保留卡片（移除回溯）
                </button>
              )}
              <button
                type="button"
                onClick={() => {
                  onDeleteDocument(pendingDoc.id, false);
                  setPendingDeleteDocId(null);
                }}
                className="min-h-[40px] rounded-xl border border-[#E55353]/40 bg-[#E55353]/15 px-3 text-xs font-medium text-[#F87171] hover:bg-[#E55353]/25"
              >
                {pendingBoundCount > 0
                  ? `删除文档并同时删除 ${pendingBoundCount} 张卡片`
                  : '确认删除文档'}
              </button>
              <button
                type="button"
                onClick={() => setPendingDeleteDocId(null)}
                className="min-h-[36px] rounded-xl text-xs text-[#9CA3AF] hover:bg-white/5"
              >
                取消
              </button>
            </div>
          </div>
        </div>
      )}
    </aside>
  );
};
