import React, { useEffect, useMemo, useRef, useState } from 'react';
import { Search, FileText, Layers, LayoutGrid, X } from 'lucide-react';
import {
  FORMAT_BADGE,
  WorkspaceSnapshot,
  cardDisplayLabel,
  cardSeqLabel,
} from '../core/types';
import { fuzzyMatchScore } from '../core/engine';

interface CommandPaletteModalProps {
  open: boolean;
  snapshot: WorkspaceSnapshot;
  onClose: () => void;
  onOpenDocument: (docId: string) => void;
  onSelectCard: (cardId: string) => void;
  onAutoTidyLayout: () => void;
}

export const CommandPaletteModal: React.FC<CommandPaletteModalProps> = ({
  open,
  snapshot,
  onClose,
  onOpenDocument,
  onSelectCard,
  onAutoTidyLayout,
}) => {
  const [query, setQuery] = useState('');
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    const t = window.setTimeout(() => inputRef.current?.focus(), 30);
    return () => window.clearTimeout(t);
  }, [open]);

  const matchedDocs = useMemo(() => {
    return Object.values(snapshot.documents)
      .map((d) => ({
        doc: d,
        score: fuzzyMatchScore(query, `${FORMAT_BADGE[d.format]} ${d.title} ${d.relativePath}`),
      }))
      .filter((x) => x.score > 0)
      .sort((a, b) => b.score - a.score)
      .slice(0, 5);
  }, [snapshot.documents, query]);

  const matchedCards = useMemo(() => {
    return Object.values(snapshot.cards)
      .map((c) => ({
        card: c,
        score: fuzzyMatchScore(
          query,
          `${cardSeqLabel(c)} ${cardDisplayLabel(c)} ${c.excerptText} ${c.noteMarkdown} ${c.tags.join(' ')}`
        ),
      }))
      .filter((x) => x.score > 0)
      .sort((a, b) => b.score - a.score)
      .slice(0, 6);
  }, [snapshot.cards, query]);

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/60 backdrop-blur-xs px-4 pt-16 sm:pt-20"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="全局命令面板"
        onClick={(e) => e.stopPropagation()}
        className="w-full max-w-lg rounded-2xl bg-[#25282E] border border-white/15 shadow-2xl overflow-hidden"
      >
        <div className="flex items-center gap-2.5 border-b border-white/10 px-4 py-3">
          <Search className="h-4 w-4 text-[#9CA3AF] shrink-0" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') onClose();
              if (e.key === 'Enter') {
                if (matchedDocs.length > 0) {
                  onOpenDocument(matchedDocs[0].doc.id);
                  onClose();
                } else if (matchedCards.length > 0) {
                  onSelectCard(matchedCards[0].card.id);
                  onClose();
                }
              }
            }}
            placeholder="模糊搜索文档、卡片或命令…"
            className="flex-1 bg-transparent text-sm text-[#ECEEF2] placeholder-[#6B7280] focus:outline-none"
          />
          <button
            type="button"
            aria-label="关闭命令面板"
            onClick={onClose}
            className="rounded-lg p-1 text-[#9CA3AF] hover:bg-white/10 hover:text-white"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="max-h-[58vh] overflow-y-auto p-2 space-y-3">
          {matchedDocs.length > 0 && (
            <div>
              <div className="px-2.5 py-1 text-[11px] font-medium text-[#8E96A4]">文档</div>
              {matchedDocs.map(({ doc }) => (
                <button
                  key={doc.id}
                  type="button"
                  onClick={() => {
                    onOpenDocument(doc.id);
                    onClose();
                  }}
                  className="w-full flex items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-left text-sm text-[#ECEEF2] hover:bg-white/[0.08]"
                >
                  <span className="flex items-center gap-2 min-w-0">
                    <FileText className="h-4 w-4 text-[#93C5FD] shrink-0" />
                    <span className="truncate">{doc.title}</span>
                  </span>
                  <span className="font-mono-tabular text-xs text-[#9CA3AF] shrink-0">
                    {FORMAT_BADGE[doc.format]}
                  </span>
                </button>
              ))}
            </div>
          )}

          {matchedCards.length > 0 && (
            <div>
              <div className="px-2.5 py-1 text-[11px] font-medium text-[#8E96A4]">知识卡片</div>
              {matchedCards.map(({ card }) => (
                <button
                  key={card.id}
                  type="button"
                  onClick={() => {
                    onSelectCard(card.id);
                    onClose();
                  }}
                  className="w-full flex items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-left text-sm text-[#ECEEF2] hover:bg-white/[0.08]"
                >
                  <span className="flex items-center gap-2 min-w-0">
                    <Layers className="h-4 w-4 text-[#A484D9] shrink-0" />
                    <span className="truncate">{cardDisplayLabel(card)}</span>
                  </span>
                  <span className="font-mono-tabular text-xs text-[#9CA3AF] shrink-0">
                    {cardSeqLabel(card)}
                  </span>
                </button>
              ))}
            </div>
          )}

          <div>
            <div className="px-2.5 py-1 text-[11px] font-medium text-[#8E96A4]">快捷命令</div>
            <button
              type="button"
              onClick={() => {
                onAutoTidyLayout();
                onClose();
              }}
              className="w-full flex items-center gap-2 rounded-lg px-2.5 py-2 text-left text-sm text-[#ECEEF2] hover:bg-white/[0.08]"
            >
              <LayoutGrid className="h-4 w-4 text-[#5EB87A]" />
              <span>脑图自动无重叠排版</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
