export interface MarkdownBlock {
  type: 'heading' | 'quote' | 'list-item' | 'code' | 'paragraph';
  content: string;
}

export interface InlineToken {
  type: 'text' | 'bold' | 'italic' | 'code';
  value: string;
}

/**
 * Lightweight safe Markdown block parser for card notes (zero raw HTML injection).
 */
export function parseMarkdownBlocks(input: string): MarkdownBlock[] {
  const lines = input.replace(/\r\n/g, '\n').split('\n');
  const blocks: MarkdownBlock[] = [];
  let inCode = false;
  let codeLines: string[] = [];

  for (const rawLine of lines) {
    const line = rawLine.trimEnd();
    if (line.trim().startsWith('```')) {
      if (inCode) {
        blocks.push({ type: 'code', content: codeLines.join('\n') });
        codeLines = [];
        inCode = false;
      } else {
        inCode = true;
      }
      continue;
    }
    if (inCode) {
      codeLines.push(rawLine);
      continue;
    }
    const trimmed = line.trim();
    if (!trimmed) continue;
    if (trimmed.startsWith('#')) {
      blocks.push({ type: 'heading', content: trimmed.replace(/^#+\s*/, '') });
    } else if (trimmed.startsWith('>')) {
      blocks.push({ type: 'quote', content: trimmed.replace(/^>\s*/, '') });
    } else if (/^[-*+]\s+/.test(trimmed)) {
      blocks.push({ type: 'list-item', content: trimmed.replace(/^[-*+]\s+/, '') });
    } else {
      blocks.push({ type: 'paragraph', content: trimmed });
    }
  }
  if (inCode && codeLines.length > 0) {
    blocks.push({ type: 'code', content: codeLines.join('\n') });
  }
  return blocks;
}

export function parseInlineTokens(text: string): InlineToken[] {
  const tokens: InlineToken[] = [];
  const regex = /(\*\*[^*]+\*\*|`[^`]+`|\*[^*]+\*)/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;

  while ((match = regex.exec(text)) !== null) {
    if (match.index > lastIndex) {
      tokens.push({ type: 'text', value: text.slice(lastIndex, match.index) });
    }
    const seg = match[0];
    if (seg.startsWith('**') && seg.endsWith('**')) {
      tokens.push({ type: 'bold', value: seg.slice(2, -2) });
    } else if (seg.startsWith('`') && seg.endsWith('`')) {
      tokens.push({ type: 'code', value: seg.slice(1, -1) });
    } else if (seg.startsWith('*') && seg.endsWith('*')) {
      tokens.push({ type: 'italic', value: seg.slice(1, -1) });
    }
    lastIndex = match.index + seg.length;
  }
  if (lastIndex < text.length) {
    tokens.push({ type: 'text', value: text.slice(lastIndex) });
  }
  return tokens;
}
