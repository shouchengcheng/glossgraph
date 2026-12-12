import React from 'react';
import { AlertTriangle, BookmarkCheck, Trash2, X } from 'lucide-react';
import { GlossDocument } from '../core/types';

interface DeleteDocumentDialogProps {
  document: GlossDocument | null;
  linkedCardCount: number;
  onCancel: () => void;
  onConfirmDelete: (docId: string, keepCards: boolean) => void;
}

export const DeleteDocumentDialog: React.FC<DeleteDocumentDialogProps> = ({
  document,
  linkedCardCount,
  onCancel,
  onConfirmDelete,
}) => {
  if (!document) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-xs px-4"
      onClick={onCancel}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="delete-doc-dialog-title"
        onClick={(e) => e.stopPropagation()}
        className="w-full max-w-md rounded-2xl bg-[#1D1F23] border border-white/15 shadow-2xl overflow-hidden text-[#ECEEF2]"
      >
        {/* Header */}
        <div className="flex items-center justify-between gap-3 border-b border-white/[0.08] px-5 py-4">
          <div className="flex items-center gap-2.5 min-w-0">
            <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-[#E55353]/15 text-[#F87171]">
              <AlertTriangle className="h-4.5 w-4.5" />
            </div>
            <h2
              id="delete-doc-dialog-title"
              className="text-base font-semibold text-[#ECEEF2] truncate"
            >
              删除文档
            </h2>
          </div>
          <button
            type="button"
            aria-label="取消删除文档"
            onClick={onCancel}
            className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-[#9CA3AF] hover:bg-white/10 hover:text-white"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Body */}
        <div className="px-5 py-4 space-y-3">
          <p className="text-sm leading-relaxed text-[#D1D5DB]">
            确定要删除文档 <span className="font-semibold text-[#ECEEF2]">《{document.title}》</span> 吗？
          </p>

          {linkedCardCount > 0 ? (
            <div className="rounded-xl bg-[#25282E] border border-white/[0.08] p-3.5 text-xs leading-relaxed text-[#C8CFD8] space-y-1.5">
              <p className="font-medium text-[#ECEEF2]">
                该文档关联了 <span className="font-mono-tabular text-[#60A5FA]">{linkedCardCount}</span> 张知识卡片，是否保留这些卡片？
              </p>
              <p className="text-[#9CA3AF]">
                若选择<strong className="text-[#ECEEF2] font-medium">保留卡片</strong>，卡片内容、批注、脑图节点与双向链接将完整保留，但对应卡片将<strong className="text-[#ECEEF2] font-medium">不再具有回溯原文文档的功能</strong>。
              </p>
            </div>
          ) : (
            <p className="text-xs text-[#9CA3AF]">
              该文档当前没有关联任何摘录卡片，删除后可通过撤销（Ctrl+Z）恢复。
            </p>
          )}
        </div>

        {/* Action Buttons */}
        <div className="border-t border-white/[0.08] bg-[#16171A]/60 px-5 py-3.5 flex flex-col gap-2">
          {linkedCardCount > 0 ? (
            <>
              <button
                type="button"
                onClick={() => onConfirmDelete(document.id, true)}
                className="w-full min-h-[42px] inline-flex items-center justify-center gap-2 rounded-xl bg-[#0A84FF] px-4 text-xs font-semibold text-white hover:bg-[#0070E0] transition-colors"
              >
                <BookmarkCheck className="h-4 w-4" />
                <span>删除文档，保留卡片（移除原文回溯）</span>
              </button>
              <button
                type="button"
                onClick={() => onConfirmDelete(document.id, false)}
                className="w-full min-h-[42px] inline-flex items-center justify-center gap-2 rounded-xl bg-[#E55353]/15 px-4 text-xs font-semibold text-[#F87171] hover:bg-[#E55353] hover:text-white transition-colors"
              >
                <Trash2 className="h-4 w-4" />
                <span>删除文档并同时删除 {linkedCardCount} 张卡片</span>
              </button>
            </>
          ) : (
            <button
              type="button"
              onClick={() => onConfirmDelete(document.id, false)}
              className="w-full min-h-[42px] inline-flex items-center justify-center gap-2 rounded-xl bg-[#E55353] px-4 text-xs font-semibold text-white hover:bg-[#DC2626] transition-colors"
            >
              <Trash2 className="h-4 w-4" />
              <span>确认删除文档</span>
            </button>
          )}
          <button
            type="button"
            onClick={onCancel}
            className="w-full min-h-[38px] rounded-xl bg-[#25282E] px-4 text-xs font-medium text-[#9CA3AF] hover:bg-[#2E323A] hover:text-[#ECEEF2] transition-colors"
          >
            取消
          </button>
        </div>
      </div>
    </div>
  );
};
