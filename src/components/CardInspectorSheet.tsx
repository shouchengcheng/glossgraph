import React, { useEffect, useMemo, useState } from 'react';
import {
  X,
  BookOpen,
  Link2,
  Plus,
  Trash2,
  ArrowUpRight,
  ArrowDownLeft,
  LocateFixed,
  Eye,
  Edit3,
} from 'lucide-react';
import {
  ANNOTATION_COLORS,
  ANNOTATION_COLOR_LIST,
  AnnotationColor,
  Card,
  WorkspaceSnapshot,
  cardAllAnchorIds,
  cardDisplayLabel,
  cardResolvableSourceAnchor,
  cardSeqLabel,
} from '../core/types';
import { buildLinkIndex } from '../core/layout';
import { MarkdownRenderer } from './MarkdownRenderer';
import { RegionCropPreview } from './RegionCropPreview';

interface CardInspectorSheetProps {
  snapshot: WorkspaceSnapshot;
  card: Card | null;
  open: boolean;
  onClose: () => void;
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
  onSelectOtherCard: (cardId: string) => void;
  onRemoveFromMindMap: (cardId: string) => void;
  onDeletePermanently: (cardId: string) => void;
}

export const CardInspectorSheet: React.FC<CardInspectorSheetProps> = ({
  snapshot,
  card,
  open,
  onClose,
  onUpdateCard,
  onJumpToSource,
  onLocateInMindMap,
  onAddLink,
  onRemoveLink,
  onSelectOtherCard,
  onRemoveFromMindMap,
  onDeletePermanently,
}) => {
  const [titleDraft, setTitleDraft] = useState('');
  const [noteDraft, setNoteDraft] = useState('');
  const [tagInput, setTagInput] = useState('');
  const [previewNote, setPreviewNote] = useState(false);
  const [linkTargetId, setLinkTargetId] = useState('');
  const [linkLabel, setLinkLabel] = useState('');
  const [confirmDelete, setConfirmDelete] = useState(false);

  useEffect(() => {
    if (!card) return;
    setTitleDraft(card.customTitle ?? '');
    setNoteDraft(card.noteMarkdown);
    setTagInput(card.tags.join(', '));
    setLinkTargetId('');
    setLinkLabel('');
    setConfirmDelete(false);
  }, [card?.id, card?.customTitle, card?.noteMarkdown, card?.tags]);

  const linkIndex = useMemo(() => buildLinkIndex(snapshot.cardLinks), [snapshot.cardLinks]);

  if (!open || !card) return null;

  const outgoing = linkIndex.outgoing[card.id] ?? [];
  const incoming = linkIndex.incoming[card.id] ?? [];
  const resolvableAnchor = cardResolvableSourceAnchor(snapshot, card);
  const anchorIds = cardAllAnchorIds(card).filter((id) => {
    const a = snapshot.anchors[id];
    return Boolean(a && snapshot.documents[a.docId]);
  });
  const regionAnchors = anchorIds
    .map((id) => snapshot.anchors[id])
    .filter((a): a is NonNullable<typeof a> => Boolean(a && a.payload.kind === 'Region'));
  const inMindMap = Object.values(snapshot.mindMapNodes).some((n) => n.cardId === card.id);

  const linkCandidates = Object.values(snapshot.cards)
    .filter(
      (c) =>
        c.id !== card.id && !outgoing.some((existing) => existing.targetId === c.id)
    )
    .sort((a, b) => a.seqNo - b.seqNo);

  const handleSaveFields = () => {
    const parsedTags = tagInput
      .split(/[,，]/)
      .map((t) => t.trim())
      .filter(Boolean);
    onUpdateCard(card.id, {
      customTitle: titleDraft.trim() || null,
      noteMarkdown: noteDraft,
      tags: parsedTags,
    });
  };

  const handleCreateLinkSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!linkTargetId) return;
    onAddLink(card.id, linkTargetId, linkLabel.trim() || null);
    setLinkTargetId('');
    setLinkLabel('');
  };

  const sheetBody = (
    <div className="flex h-full flex-col bg-[#1D1F23] text-[#ECEEF2]">
      {/* Mobile Drag Handle */}
      <div className="lg:hidden flex justify-center pt-2.5 pb-1">
        <div className="h-1 w-10 rounded-full bg-white/20" />
      </div>

      {/* Header */}
      <div className="flex items-center justify-between gap-2 border-b border-white/[0.08] px-4 py-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <h2 className="text-sm font-semibold text-[#ECEEF2] truncate">
              卡片详情
            </h2>
            <span className="font-mono-tabular text-xs text-[#9CA3AF]">
              {cardSeqLabel(card)}
            </span>
          </div>
        </div>
        <button
          type="button"
          aria-label="关闭详情面板"
          onClick={onClose}
          className="inline-flex h-9 w-9 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2]"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      {/* Scrollable Content */}
      <div className="flex-1 overflow-y-auto px-4 py-4 space-y-5">
        {/* Quick Navigation Actions */}
        <div className="flex items-center gap-2">
          {Boolean(resolvableAnchor) && (
            <button
              type="button"
              onClick={() => onJumpToSource(card.id)}
              className="flex-1 inline-flex min-h-[40px] items-center justify-center gap-1.5 rounded-xl bg-[#0A84FF] px-3 text-xs font-medium text-white hover:bg-[#0070E0] whitespace-nowrap"
            >
              <BookOpen className="h-3.5 w-3.5" />
              <span>回溯原文</span>
            </button>
          )}
          <button
            type="button"
            onClick={() => onLocateInMindMap(card.id)}
            className="flex-1 inline-flex min-h-[40px] items-center justify-center gap-1.5 rounded-xl bg-[#25282E] px-3 text-xs font-medium text-[#ECEEF2] hover:bg-[#2E323A] border border-white/10 whitespace-nowrap"
          >
            <LocateFixed className="h-3.5 w-3.5" />
            <span>{inMindMap ? '定位脑图' : '加入脑图'}</span>
          </button>
        </div>

        {/* Semantic Color Swatches */}
        <div>
          <label className="block text-xs font-medium text-[#9CA3AF] mb-2">
            语义色板（与原文批注双向同步）
          </label>
          <div className="flex items-center gap-2">
            {ANNOTATION_COLOR_LIST.map((col) => {
              const meta = ANNOTATION_COLORS[col];
              const active = card.color === col;
              return (
                <button
                  key={col}
                  type="button"
                  aria-label={`设置颜色 ${meta.nameZh}`}
                  onClick={() => onUpdateCard(card.id, { color: col })}
                  className={`flex items-center gap-1.5 rounded-lg px-2 py-1.5 text-xs transition-colors border ${
                    active
                      ? 'bg-[#2E323A] text-[#ECEEF2] border-white/30'
                      : 'bg-[#25282E] text-[#9CA3AF] border-transparent hover:border-white/15'
                  }`}
                >
                  <span
                    className="h-3 w-3 rounded-full shrink-0"
                    style={{ backgroundColor: meta.hex }}
                  />
                  <span className="hidden sm:inline">{meta.nameZh.slice(0, 1)}</span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Custom Title */}
        <div>
          <label
            htmlFor="card-custom-title"
            className="block text-xs font-medium text-[#9CA3AF] mb-1.5"
          >
            自定义标题（留空则脑图隐藏标题栏）
          </label>
          <input
            id="card-custom-title"
            type="text"
            value={titleDraft}
            onChange={(e) => setTitleDraft(e.target.value)}
            onBlur={handleSaveFields}
            placeholder={`默认编号 ${cardSeqLabel(card)}`}
            className="w-full rounded-xl bg-[#16171A] px-3 py-2.5 text-sm text-[#ECEEF2] placeholder-[#6B7280] border border-white/10 focus:border-[#0A84FF] focus:outline-none"
          />
        </div>

        {/* Actual Region Screenshot Previews */}
        {regionAnchors.length > 0 ? (
          <div className="space-y-2">
            <div className="flex items-center justify-between text-xs text-[#9CA3AF]">
              <span>区域截图摘录</span>
              <span className="font-mono-tabular">{regionAnchors.length} 处截图</span>
            </div>
            {regionAnchors.map((anc) => (
              <RegionCropPreview
                key={anc.id}
                anchor={anc}
                document={snapshot.documents[anc.docId]}
                maxHeight={240}
                fallbackWidth={290}
              />
            ))}
          </div>
        ) : card.detachedImageDataUrl ? (
          <div className="space-y-2">
            <div className="flex items-center justify-between text-xs text-[#9CA3AF]">
              <span>已保留截图（原文档已删除）</span>
              <span className="text-[#6B7280]">无原文回溯</span>
            </div>
            <div className="relative overflow-hidden rounded-lg border border-white/[0.1] bg-[#16171A]">
              <img
                src={card.detachedImageDataUrl}
                alt={card.detachedImageLabel ?? '已保留的截图摘录'}
                className="block w-full h-auto object-contain bg-white"
                style={{ maxHeight: 240 }}
                draggable={false}
              />
            </div>
          </div>
        ) : null}

        {/* Source Excerpt Snapshot */}
        {card.excerptText && (
          <div>
            <div className="flex items-center justify-between text-xs text-[#9CA3AF] mb-1.5">
              <span>摘录原文</span>
              <span className="font-mono-tabular">
                {resolvableAnchor ? `${anchorIds.length} 个原文锚点` : '无原文回溯'}
              </span>
            </div>
            <div className="rounded-xl bg-[#16171A] p-3 text-[13px] leading-relaxed text-[#D1D5DB] border border-white/[0.08]">
              {card.excerptText}
            </div>
          </div>
        )}

        {/* Markdown Note Editor / Preview */}
        <div>
          <div className="flex items-center justify-between mb-1.5">
            <label htmlFor="card-note-md" className="text-xs font-medium text-[#9CA3AF]">
              Markdown 批注
            </label>
            <button
              type="button"
              onClick={() => setPreviewNote((p) => !p)}
              className="inline-flex items-center gap-1 text-xs text-[#60A5FA] hover:underline"
            >
              {previewNote ? <Edit3 className="h-3 w-3" /> : <Eye className="h-3 w-3" />}
              <span>{previewNote ? '编辑源码' : '渲染预览'}</span>
            </button>
          </div>
          {previewNote ? (
            <div className="min-h-[96px] rounded-xl bg-[#16171A] p-3 border border-white/10">
              {noteDraft.trim() ? (
                <MarkdownRenderer markdown={noteDraft} />
              ) : (
                <p className="text-xs text-[#6B7280]">暂无批注内容</p>
              )}
            </div>
          ) : (
            <textarea
              id="card-note-md"
              rows={4}
              value={noteDraft}
              onChange={(e) => setNoteDraft(e.target.value)}
              onBlur={handleSaveFields}
              placeholder="支持 **粗体**、*斜体*、列表、> 引用与 `行内代码`"
              className="w-full rounded-xl bg-[#16171A] px-3 py-2.5 text-sm text-[#ECEEF2] placeholder-[#6B7280] border border-white/10 focus:border-[#0A84FF] focus:outline-none resize-y"
            />
          )}
        </div>

        {/* Tags */}
        <div>
          <label
            htmlFor="card-tags-input"
            className="block text-xs font-medium text-[#9CA3AF] mb-1.5"
          >
            标签（逗号分隔）
          </label>
          <input
            id="card-tags-input"
            type="text"
            value={tagInput}
            onChange={(e) => setTagInput(e.target.value)}
            onBlur={handleSaveFields}
            placeholder="例如：坐标系, 核心架构"
            className="w-full rounded-xl bg-[#16171A] px-3 py-2 text-sm text-[#ECEEF2] placeholder-[#6B7280] border border-white/10 focus:border-[#0A84FF] focus:outline-none"
          />
          <button
            type="button"
            onClick={handleSaveFields}
            className="mt-2 inline-flex min-h-[36px] items-center justify-center rounded-lg bg-[#25282E] px-3 text-xs font-medium text-[#ECEEF2] hover:bg-[#2E323A] border border-white/10"
          >
            保存标题与批注
          </button>
        </div>

        {/* Bidirectional Links Panel */}
        <div className="border-t border-white/[0.08] pt-4 space-y-3">
          <div className="flex items-center justify-between">
            <h3 className="text-xs font-semibold text-[#ECEEF2] flex items-center gap-1.5">
              <Link2 className="h-3.5 w-3.5 text-[#0A84FF]" />
              <span>双向链接</span>
            </h3>
            <span className="font-mono-tabular text-xs text-[#9CA3AF]">
              正链 {outgoing.length} · 反链 {incoming.length}
            </span>
          </div>

          {/* Outgoing */}
          <div className="space-y-1.5">
            <div className="text-[11px] text-[#8E96A4] flex items-center gap-1">
              <ArrowUpRight className="h-3 w-3" />
              <span>正链（引用至）</span>
            </div>
            {outgoing.length === 0 ? (
              <p className="text-xs text-[#6B7280]">尚未建立正链</p>
            ) : (
              outgoing.map((link) => {
                const target = snapshot.cards[link.targetId];
                if (!target) return null;
                return (
                  <div
                    key={link.id}
                    className="flex items-center justify-between gap-2 rounded-lg bg-[#25282E] px-2.5 py-2 text-xs"
                  >
                    <button
                      type="button"
                      onClick={() => onSelectOtherCard(target.id)}
                      className="min-w-0 flex-1 text-left hover:text-[#60A5FA] truncate"
                    >
                      <span className="font-medium text-[#ECEEF2]">
                        {cardDisplayLabel(target)}
                      </span>
                      {link.label && (
                        <span className="ml-1.5 text-[#9CA3AF]">· {link.label}</span>
                      )}
                    </button>
                    <button
                      type="button"
                      aria-label={`移除正链 ${cardDisplayLabel(target)}`}
                      onClick={() => onRemoveLink(link.id)}
                      className="rounded p-1 text-[#6B7280] hover:bg-white/10 hover:text-[#F87171]"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  </div>
                );
              })
            )}
          </div>

          {/* Incoming (Backlinks) */}
          <div className="space-y-1.5">
            <div className="text-[11px] text-[#8E96A4] flex items-center gap-1">
              <ArrowDownLeft className="h-3 w-3" />
              <span>反链（被以下卡片引用）</span>
            </div>
            {incoming.length === 0 ? (
              <p className="text-xs text-[#6B7280]">暂无反链</p>
            ) : (
              incoming.map((link) => {
                const src = snapshot.cards[link.sourceId];
                if (!src) return null;
                return (
                  <button
                    key={link.id}
                    type="button"
                    onClick={() => onSelectOtherCard(src.id)}
                    className="w-full flex items-center justify-between gap-2 rounded-lg bg-[#25282E] px-2.5 py-2 text-left text-xs hover:bg-[#2E323A]"
                  >
                    <span className="truncate font-medium text-[#ECEEF2]">
                      {cardDisplayLabel(src)}
                    </span>
                    {link.label && (
                      <span className="shrink-0 text-[#9CA3AF]">{link.label}</span>
                    )}
                  </button>
                );
              })
            )}
          </div>

          {/* Add New Link Form */}
          {linkCandidates.length > 0 && (
            <form onSubmit={handleCreateLinkSubmit} className="space-y-2 pt-1">
              <label htmlFor="new-link-target" className="block text-[11px] text-[#9CA3AF]">
                新建双向关联
              </label>
              <select
                id="new-link-target"
                value={linkTargetId}
                onChange={(e) => setLinkTargetId(e.target.value)}
                className="w-full rounded-lg bg-[#16171A] px-2.5 py-2 text-xs text-[#ECEEF2] border border-white/10 focus:border-[#0A84FF] focus:outline-none"
              >
                <option value="">选择目标卡片…</option>
                {linkCandidates.map((cand) => (
                  <option key={cand.id} value={cand.id}>
                    {cardSeqLabel(cand)} · {cand.customTitle?.trim() || cand.excerptText.slice(0, 26)}
                  </option>
                ))}
              </select>
              <div className="flex gap-2">
                <input
                  type="text"
                  value={linkLabel}
                  onChange={(e) => setLinkLabel(e.target.value)}
                  placeholder="关系说明（可选）"
                  className="flex-1 rounded-lg bg-[#16171A] px-2.5 py-2 text-xs text-[#ECEEF2] placeholder-[#6B7280] border border-white/10 focus:border-[#0A84FF] focus:outline-none"
                />
                <button
                  type="submit"
                  disabled={!linkTargetId}
                  className="inline-flex min-h-[36px] items-center gap-1 rounded-lg bg-[#0A84FF] px-3 text-xs font-medium text-white hover:bg-[#0070E0] disabled:opacity-40 whitespace-nowrap"
                >
                  <Plus className="h-3.5 w-3.5" />
                  <span>建链</span>
                </button>
              </div>
            </form>
          )}
        </div>

        {/* Safe vs Destructive Lifecycle Actions */}
        <div className="border-t border-white/[0.08] pt-4 space-y-2">
          {inMindMap && (
            <button
              type="button"
              onClick={() => onRemoveFromMindMap(card.id)}
              className="w-full min-h-[40px] rounded-xl bg-[#25282E] px-3 text-xs font-medium text-[#D1D5DB] hover:bg-[#2E323A] border border-white/10"
            >
              仅移出脑图（保留卡片与原文锚点）
            </button>
          )}
          {!confirmDelete ? (
            <button
              type="button"
              onClick={() => setConfirmDelete(true)}
              className="w-full min-h-[40px] inline-flex items-center justify-center gap-1.5 rounded-xl bg-[#E55353]/10 px-3 text-xs font-medium text-[#F87171] hover:bg-[#E55353]/20"
            >
              <Trash2 className="h-3.5 w-3.5" />
              <span>彻底删除卡片</span>
            </button>
          ) : (
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => {
                  onDeletePermanently(card.id);
                  setConfirmDelete(false);
                }}
                className="flex-1 min-h-[40px] rounded-xl bg-[#E55353] px-3 text-xs font-semibold text-white hover:bg-[#DC2626]"
              >
                确认级联删除（可撤销）
              </button>
              <button
                type="button"
                onClick={() => setConfirmDelete(false)}
                className="min-h-[40px] rounded-xl bg-[#25282E] px-3 text-xs text-[#9CA3AF] hover:text-white"
              >
                取消
              </button>
            </div>
          )}
        </div>
      </div>
    </div>
  );

  return (
    <>
      {/* Desktop Fixed-Width Right Inspector Drawer (340px lock) */}
      <aside
        aria-label="卡片检查器"
        className="hidden lg:block w-[340px] shrink-0 h-full border-l border-white/[0.08] overflow-hidden"
      >
        {sheetBody}
      </aside>

      {/* Mobile Material 3 Bottom Sheet */}
      <div
        className="lg:hidden fixed inset-0 z-50 flex flex-col justify-end bg-black/55 backdrop-blur-xs"
        onClick={onClose}
      >
        <div
          role="dialog"
          aria-modal="true"
          aria-label="卡片详情面板"
          onClick={(e) => e.stopPropagation()}
          className="h-[82dvh] w-full rounded-t-3xl overflow-hidden border-t border-white/15 shadow-2xl"
        >
          {sheetBody}
        </div>
      </div>
    </>
  );
};
