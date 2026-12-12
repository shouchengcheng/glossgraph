import React from 'react';
import { parseInlineTokens, parseMarkdownBlocks } from '../core/markdown';

interface MarkdownRendererProps {
  markdown: string;
  compact?: boolean;
}

export const MarkdownRenderer: React.FC<MarkdownRendererProps> = ({ markdown, compact = false }) => {
  const blocks = parseMarkdownBlocks(markdown);
  if (blocks.length === 0) return null;

  return (
    <div className={compact ? 'space-y-1 text-[11px] leading-relaxed text-[#B8C0CC]' : 'space-y-2 text-[13px] leading-relaxed text-[#D3D8E0]'}>
      {blocks.map((block, i) => {
        if (block.type === 'heading') {
          return (
            <div key={i} className={compact ? 'font-semibold text-[#ECEEF2]' : 'text-sm font-semibold text-[#ECEEF2]'}>
              {renderInline(block.content)}
            </div>
          );
        }
        if (block.type === 'code') {
          return (
            <pre
              key={i}
              className="overflow-x-auto rounded-md bg-[#16171A] px-2.5 py-1.5 font-mono-tabular text-[11px] text-[#C9D1D9] border border-white/10"
            >
              <code>{block.content}</code>
            </pre>
          );
        }
        if (block.type === 'quote') {
          return (
            <blockquote
              key={i}
              className="rounded-md bg-white/[0.04] px-2.5 py-1.5 text-[#A9B2BF] italic border border-white/[0.08]"
            >
              {renderInline(block.content)}
            </blockquote>
          );
        }
        if (block.type === 'list-item') {
          return (
            <div key={i} className="flex items-start gap-1.5">
              <span className="mt-[2px] text-[#6B7280] select-none" aria-hidden="true">
                •
              </span>
              <span className="flex-1">{renderInline(block.content)}</span>
            </div>
          );
        }
        return <p key={i}>{renderInline(block.content)}</p>;
      })}
    </div>
  );
};

function renderInline(text: string): React.ReactNode {
  const tokens = parseInlineTokens(text);
  return tokens.map((tok, idx) => {
    if (tok.type === 'bold') {
      return (
        <strong key={idx} className="font-semibold text-[#ECEEF2]">
          {tok.value}
        </strong>
      );
    }
    if (tok.type === 'italic') {
      return (
        <em key={idx} className="italic text-[#D8DEE9]">
          {tok.value}
        </em>
      );
    }
    if (tok.type === 'code') {
      return (
        <code
          key={idx}
          className="rounded bg-white/10 px-1 py-0.5 font-mono-tabular text-[0.92em] text-[#93C5FD]"
        >
          {tok.value}
        </code>
      );
    }
    return <React.Fragment key={idx}>{tok.value}</React.Fragment>;
  });
}
