// ===== Web Settings Markdown Lexer, Block Trigger & Indent/List Engine =====
// Pure functions (no DOM). Mirrors Rust src/ui/markdown.rs, src/app/markdown/, and src/app/prompt/.

const MD_INDENT_UNIT = 2;
const MD_TAB_STOP = '  ';
const MD_TEMPLATE_RESERVED = new Set(['done', 'in_progress', 'supple', 'suppleTemplate', 'log', 'logTemplate']);
const MD_SUPPLE_RESERVED = new Set(['log', 'logTemplate']);
const MD_PRESET_FIELDS = new Map([
  ['Reference', 'reference'], ['Location', 'location'], ['Description', 'description'], ['Reproduction', 'reproduction'],
  ['Requirements', 'requirements'], ['Expectations', 'expectations'], ['Goal', 'goal'], ['Notes', 'notes'],
]);
const MD_REFER_KINDS = new Map([
  ['file', 'refer-file'], ['folder', 'refer-folder'], ['image', 'refer-image'],
  ['skill', 'refer-file'], ['mcp', 'refer-file'], ['subagent', 'refer-file'], ['external', 'refer-file'],
]);
const MD_BLOCK_COMMANDS = {
  heading: [1, 2, 3, 4, 5, 6].map((n) => ({ id: 'h' + n, label: 'Heading ' + n, preview: '#'.repeat(n), text: '#'.repeat(n) + ' ', cursor: n + 1 })),
  unordered: [{ id: 'bullet', label: 'Bullet List', preview: '-', text: '- ', cursor: 2 }, { id: 'task', label: 'Task List', preview: '- [ ]', text: '- [ ] ', cursor: 6 }],
  ordered: [{ id: 'ordered', label: 'Numbered List', preview: '1.', text: '1. ', cursor: 3 }],
  quote: [{ id: 'quote', label: 'Quote', preview: '>', text: '> ', cursor: 2 }],
  code: [{ id: 'code', label: 'Code Block', preview: '```', text: '```\n```', cursor: 4 }],
  table: [{ id: 'table', label: 'Table', preview: '|  |  |', text: '|  |  |\n| --- | --- |\n|  |  |', cursor: 2 }],
};

function mdLeadingSpaces(s) { let i = 0; while (i < s.length && s[i] === ' ') { i += 1; } return i; }
function mdLineStart(text, idx) { const p = text.lastIndexOf('\n', Math.max(0, idx) - 1); return idx <= 0 || p < 0 ? 0 : p + 1; }
function mdLineEnd(text, idx) { const p = text.indexOf('\n', Math.max(0, idx)); return p < 0 ? text.length : p; }
function mdPushToken(tokens, start, end, kind) { if (start < end) { tokens.push({ start, end, kind }); } }
function mdFenceDelimiter(line) { const m = /^( {0,3})(`{3,}|~{3,})/.exec(line); return m ? { marker: m[2][0], length: m[2].length } : null; }

function mdOpenFence(text) {
  let open = null;
  for (const line of text.split('\n')) {
    const d = mdFenceDelimiter(line);
    if (!d) { continue; }
    if (!open) { open = d; } else if (open.marker === d.marker && d.length >= open.length) { open = null; }
  }
  return open;
}

function mdParseTitleLine(line) {
  const t = line.trim();
  return t.startsWith('{title:') && t.endsWith('}') && !/[{}]/.test(t.slice(7, -1)) ? t.slice(7, -1) : null;
}

function mdParseWorktreeLine(line) {
  const t = line.trim(), b = t.startsWith('{wt:') && t.endsWith('}') ? t.slice(4, -1) : '';
  return b && !/[\s{}]/.test(b) ? b : null;
}

function mdParseBlockStart(line, isSupple) {
  const indentLen = mdLeadingSpaces(line), trimmed = line.slice(indentLen);
  if (!trimmed.startsWith(isSupple ? '+++ ' : '&&& ')) { return null; }
  const rest0 = trimmed.slice(3 + mdLeadingSpaces(trimmed.slice(3))), m = /^[A-Za-z][A-Za-z0-9_]*/.exec(rest0);
  if (!m || (isSupple ? MD_SUPPLE_RESERVED : MD_TEMPLATE_RESERVED).has(m[0])) { return null; }
  let rest = rest0.slice(m[0].length);
  if (isSupple) { if (!rest.startsWith(' --start')) { return null; } rest = rest.slice(8); }
  else if (rest.startsWith(' --start')) { rest = rest.slice(8); }
  let title = null, t = rest.trim();
  if (t !== '') {
    if (t.startsWith('{title:') && t.endsWith('}') && !/[{}]/.test(t.slice(7, -1))) { title = t.slice(7, -1); }
    else if (isSupple && t.startsWith('「title:') && t.endsWith('」') && !/[\n「」]/.test(t.slice(7, -1))) { title = t.slice(7, -1); }
    else { return null; }
  }
  return { indent: line.slice(0, indentLen), command: m[0], title };
}

function mdParseTemplateStartLine(line) { return mdParseBlockStart(line, false); }
function mdParseSuppleStartLine(line) { return mdParseBlockStart(line, true); }

function mdParseTemplateEndLine(line) {
  const indentLen = mdLeadingSpaces(line), trimmed = line.slice(indentLen);
  if (!trimmed.startsWith('&&&')) { return null; }
  const rest = trimmed.slice(3);
  if (rest.length > 0 && rest[0] !== ' ') { return null; }
  let command = null, endFlag = false, status = 'todo', id = null, wt = null;
  for (const tok of (rest.trim() ? rest.trim().split(/\s+/) : [])) {
    if (tok === '--end') { if (endFlag) { return null; } endFlag = true; }
    else if (tok === 'done' || tok === 'in_progress') { status = tok; }
    else if (tok.startsWith('{id:') && tok.endsWith('}')) { id = tok.slice(4, -1); }
    else if (tok.startsWith('{wt:') && tok.endsWith('}')) { wt = tok.slice(4, -1); }
    else if (command === null && !endFlag && /^[A-Za-z][A-Za-z0-9_]*$/.test(tok)) { command = tok; }
    else { return null; }
  }
  return command !== null && !endFlag ? null : { indent: line.slice(0, indentLen), command, endFlag, status, id, wt };
}

function mdParseSuppleEndLine(line) {
  const indentLen = mdLeadingSpaces(line), trimmed = line.slice(indentLen);
  if (!trimmed.startsWith('+++ ')) { return null; }
  const rest0 = trimmed.slice(3 + mdLeadingSpaces(trimmed.slice(3))), m = /^[A-Za-z][A-Za-z0-9_]*/.exec(rest0);
  if (!m || MD_SUPPLE_RESERVED.has(m[0]) || !rest0.slice(m[0].length).startsWith(' --end')) { return null; }
  let id = null, wt = null, tail = rest0.slice(m[0].length + 6).trim();
  for (const tok of (tail ? tail.split(/\s+/) : [])) {
    if (tok.startsWith('{id:') && tok.endsWith('}')) { id = tok.slice(4, -1); }
    else if (tok.startsWith('{wt:') && tok.endsWith('}')) { wt = tok.slice(4, -1); }
    else { return null; }
  }
  return { indent: line.slice(0, indentLen), command: m[0], id, wt };
}

function mdScanBlocks(lines) {
  const infos = new Array(lines.length).fill(null), spans = [];
  let fence = null, open = null, templateSeen = false;
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i], delim = mdFenceDelimiter(line);
    if (fence) { if (delim && delim.marker === fence.marker && delim.length >= fence.length) { fence = null; } continue; }
    if (delim) { fence = delim; continue; }
    if (open && open.kind === 'template' && mdParseTemplateEndLine(line)) { spans.push({ kind: 'template', start: open.start, end: i, closed: true }); open = null; }
    else if (open && open.kind === 'supple' && mdParseSuppleEndLine(line)) { spans.push({ kind: 'supple', start: open.start, end: i, closed: true }); open = null; }
    else if (!open && !templateSeen && mdParseTemplateStartLine(line)) { templateSeen = true; open = { kind: 'template', start: i }; }
    else if (!open && mdParseSuppleStartLine(line)) { open = { kind: 'supple', start: i }; }
  }
  if (open) { spans.push({ kind: open.kind, start: open.start, end: Math.max(0, lines.length - 1), closed: false }); }
  for (const s of spans) {
    for (let idx = s.start; idx <= s.end && idx < infos.length; idx += 1) {
      infos[idx] = { kind: s.kind, role: idx === s.start ? 'start' : (s.closed && idx === s.end ? 'end' : 'middle'), separator: false };
    }
  }
  for (let i = 0; i < infos.length; i += 1) {
    const info = infos[i];
    if (!info || info.role !== 'middle' || lines[i].trim() !== '') { continue; }
    if ((i > 0 && infos[i - 1] && infos[i - 1].kind === info.kind && mdParseTitleLine(lines[i - 1]) !== null) ||
        (i + 1 < lines.length && infos[i + 1] && infos[i + 1].kind === info.kind && mdParseWorktreeLine(lines[i + 1]) !== null)) { info.separator = true; }
  }
  return infos;
}

function mdScanBlockHeaderFooter(line, isSupple, isStart, tokens) {
  const parsed = isStart ? mdParseBlockStart(line, isSupple) : (isSupple ? mdParseSuppleEndLine(line) : mdParseTemplateEndLine(line));
  if (!parsed) { return; }
  const markerKind = isSupple ? 'supple-marker' : 'template-marker', cmdKind = isSupple ? 'supple-cmd' : 'template-cmd';
  const curly = isStart ? line.indexOf('{title:') : -1, cjk = isStart && isSupple ? line.indexOf('「title:') : -1;
  const titleIdx = curly >= 0 ? curly : (cjk >= 0 ? cjk : line.length);
  const spans = Array.from((isStart ? line.slice(0, titleIdx) : line).matchAll(/[^ \t\n\r\f]+/g), (m) => ({ text: m[0], start: m.index, end: m.index + m[0].length }));
  if (spans.length > 0) { mdPushToken(tokens, spans[0].start, spans[0].end, markerKind); }
  const cmdSpan = parsed.command ? spans.find((s) => s.text === parsed.command) : null;
  if (cmdSpan) { mdPushToken(tokens, cmdSpan.start, cmdSpan.end, cmdKind); }
  for (const s of spans) {
    if (isStart ? s.text === '--start' : (s.text === '--end' || (!isSupple && (s.text === 'done' || s.text === 'in_progress')) || s.text.startsWith('{id:') || s.text.startsWith('{wt:'))) {
      mdPushToken(tokens, s.start, s.end, markerKind);
    }
  }
  if (isStart && titleIdx < line.length) {
    const close = line.indexOf(curly >= 0 ? '}' : '」', titleIdx);
    if (close >= 0) { mdPushToken(tokens, titleIdx, close + 1, 'template-title'); }
  }
}

function mdHeadingEnd(line) { const m = /^#{1,6}(?:[ \t]+|$)/.exec(line); return m ? m[0].length : null; }
function mdIsRule(line) { return /^[ \t]*(?:(-[ \t]*){3,}|(\*[ \t]*){3,}|(_[ \t]*){3,})$/.test(line); }
function mdQuotePrefixEnd(line) { const m = /^(?: *> ?)+/.exec(line); return m ? m[0].length : null; }
function mdIsMentionChar(ch) { return !/\s/.test(ch) && !',;:!?()[]{}，。；：！？、…'.includes(ch); }

function mdListPrefix(line) {
  const m = /^( *)(?:([-*+])|(\d+[.)]))([ \t]+)/.exec(line);
  if (!m) { return null; }
  const end = m[0].length;
  if (!m[2]) { return { end, kind: 'list-ordered' }; }
  const task = line.slice(end);
  return task.startsWith('[ ] ') ? { end, kind: 'task-open' } : ((task.startsWith('[x] ') || task.startsWith('[X] ')) ? { end, kind: 'task-done' } : { end, kind: 'list-bullet' });
}

function mdHasMatchingDelimiter(tail, open, close) {
  let depth = 1;
  for (let i = 0; i < tail.length;) {
    const ch = String.fromCodePoint(tail.codePointAt(i)); i += ch.length;
    if (/\s/.test(ch)) { return false; }
    if (ch === open) { depth += 1; } else if (ch === close) { if (--depth === 0) { return true; } } else if (ch === '@' || !mdIsMentionChar(ch)) { return false; }
  }
  return false;
}

function mdFileMentionEnd(line, index) {
  if (index > 0) {
    const prev = String.fromCodePoint(line.codePointAt(index - (index >= 2 && line.charCodeAt(index - 1) >= 0xdc00 && line.charCodeAt(index - 1) <= 0xdfff ? 2 : 1)));
    if (!/\s/.test(prev) && prev !== '[') { return null; }
  }
  const rest = line.slice(index + 1);
  if (rest.startsWith('[refer-')) { return null; }
  let end = 0, prev = null, paren = 0, bracket = 0;
  for (let rel = 0; rel < rest.length;) {
    const ch = String.fromCodePoint(rest.codePointAt(rel)), next = rel + ch.length;
    if ((ch !== '@' && mdIsMentionChar(ch)) ||
        (ch === '@' && prev !== null && (/[\/\\\-_.]/.test(prev) || /[\p{L}\p{N}]/u.test(prev))) ||
        (ch === ':' && ((rel === 1 && prev && /[A-Za-z]/.test(prev) && (rest[next] === '\\' || rest[next] === '/')) || (rel > 0 && /^[0-9]/.test(rest.slice(next)))))) {
      end = next; prev = ch; rel = next; continue;
    }
    if (ch === '(' && mdHasMatchingDelimiter(rest.slice(next), '(', ')')) { paren += 1; }
    else if (ch === ')' && paren > 0) { paren -= 1; }
    else if (ch === '[' && mdHasMatchingDelimiter(rest.slice(next), '[', ']')) { bracket += 1; }
    else if (ch === ']' && bracket > 0) { bracket -= 1; }
    else { break; }
    end = next; prev = ch; rel = next;
  }
  return end > 0 ? 1 + end : null;
}

function mdScanInline(line, base, tokens) {
  for (let i = base; i < line.length;) {
    const rest = line.slice(i);
    if (rest[0] === '`') { const c = line.indexOf('`', i + 1); if (c >= 0) { mdPushToken(tokens, i, i + 1, 'marker'); mdPushToken(tokens, i + 1, c, 'inline-code'); mdPushToken(tokens, c, c + 1, 'marker'); i = c + 1; continue; } }
    if (rest.startsWith('@ref/')) {
      let end = i + 5;
      while (end < line.length) { const ch = String.fromCodePoint(line.codePointAt(end)); if (ch === '@' || !mdIsMentionChar(ch)) { break; } end += ch.length; }
      const trimmed = line.slice(i + 5, end).replace(/\.+$/, ''), len = trimmed.length > 0 ? trimmed.length : end - (i + 5);
      if (len > 0) { mdPushToken(tokens, i, i + 5 + len, 'short-ref'); i += 5 + len; continue; }
    }
    if (rest[0] === '@') {
      if (rest.startsWith('@[refer-')) {
        const te = line.indexOf(']', i + 8), kind = te >= 0 && line[te + 1] === '(' ? MD_REFER_KINDS.get(line.slice(i + 8, te)) : null;
        if (kind) {
          let found = -1;
          for (let j = te + 2, esc = false; j < line.length; j += 1) { if (esc) { esc = false; } else if (line[j] === '\\') { esc = true; } else if (line[j] === ')') { found = j + 1; break; } }
          if (found > 0) { mdPushToken(tokens, i, found, kind); i = found; continue; }
        }
      }
      const mLen = mdFileMentionEnd(line, i);
      if (mLen !== null) { mdPushToken(tokens, i, i + mLen, 'file-mention'); i += mLen; continue; }
    }
    if (rest.startsWith('**') || rest.startsWith('~~')) {
      const d = rest.slice(0, 2), c = line.indexOf(d, i + 2);
      if (c > i + 2) { mdPushToken(tokens, i, i + 2, 'marker'); mdPushToken(tokens, i + 2, c, d === '**' ? 'strong' : 'strike'); mdPushToken(tokens, c, c + 2, 'marker'); i = c + 2; continue; }
    }
    if (rest[0] === '*' && rest[1] !== '*') { const c = line.indexOf('*', i + 1); if (c > i + 1) { mdPushToken(tokens, i, i + 1, 'marker'); mdPushToken(tokens, i + 1, c, 'em'); mdPushToken(tokens, c, c + 1, 'marker'); i = c + 1; continue; } }
    if (rest[0] === '[') {
      const tc = rest.indexOf(']'), uc = tc >= 0 && rest[tc + 1] === '(' ? rest.indexOf(')', tc + 1) : -1;
      if (uc >= 0) { mdPushToken(tokens, i, i + 1, 'marker'); mdPushToken(tokens, i + 1, i + tc, 'link-text'); mdPushToken(tokens, i + tc, i + tc + 2, 'marker'); mdPushToken(tokens, i + tc + 2, i + uc, 'url'); mdPushToken(tokens, i + uc, i + uc + 1, 'marker'); i += uc + 1; continue; }
    }
    if (/^https?:\/\//.test(rest)) { const ws = /\s/.exec(rest), end = ws ? i + ws.index : line.length; mdPushToken(tokens, i, end, 'url'); i = end; continue; }
    i += line.codePointAt(i) > 0xffff ? 2 : 1;
  }
}

function mdScanMarkdown(text, templates) {
  const lines = text.split('\n'), blocks = templates ? mdScanBlocks(lines) : null;
  let fence = null;
  return lines.map((line, index) => {
    const tokens = [], delim = mdFenceDelimiter(line);
    if (fence) { if (delim && delim.marker === fence.marker && delim.length >= fence.length) { fence = null; mdPushToken(tokens, 0, line.length, 'marker'); } else { mdPushToken(tokens, 0, line.length, 'code-block'); } return tokens; }
    if (delim) { fence = delim; mdPushToken(tokens, 0, line.length, 'marker'); return tokens; }
    const block = blocks ? blocks[index] : null;
    if (block && (block.role === 'start' || block.role === 'end')) { mdScanBlockHeaderFooter(line, block.kind === 'supple', block.role === 'start', tokens); return tokens; }
    if (block && block.role === 'middle') {
      if (mdParseTitleLine(line) !== null) { const s = line.length - line.trimStart().length, c = line.indexOf('}', s); if (c >= 0) { mdPushToken(tokens, s, c + 1, 'template-title'); } return tokens; }
      if (mdParseWorktreeLine(line) !== null) { mdPushToken(tokens, line.length - line.trimStart().length, line.trimEnd().length, 'template-marker'); return tokens; }
    }
    const hEnd = mdHeadingEnd(line);
    if (hEnd !== null) { mdPushToken(tokens, 0, hEnd, 'heading-marker'); mdPushToken(tokens, hEnd, line.length, 'heading'); return tokens; }
    if (mdIsRule(line)) { mdPushToken(tokens, 0, line.length, 'marker'); return tokens; }
    const qEnd = mdQuotePrefixEnd(line);
    if (qEnd !== null) { mdPushToken(tokens, 0, qEnd, 'marker'); mdPushToken(tokens, qEnd, line.length, 'quote'); return tokens; }
    const lp = mdListPrefix(line);
    if (lp) {
      if (block && block.role === 'middle' && lp.kind === 'list-bullet' && line.slice(0, lp.end).trimStart().startsWith('-')) {
        const m = /^([^:：]+)[:：]/.exec(line.slice(lp.end)), key = m ? MD_PRESET_FIELDS.get(m[1]) : null;
        if (key) {
          const nameEnd = lp.end + m[1].length;
          mdPushToken(tokens, mdLeadingSpaces(line), lp.end, 'field-marker-' + key); mdPushToken(tokens, lp.end, nameEnd, 'field-' + key);
          mdPushToken(tokens, nameEnd, nameEnd + 1, 'field-marker-' + key); mdScanInline(line, nameEnd + 1, tokens); return tokens;
        }
      }
      mdPushToken(tokens, 0, lp.end, lp.kind);
      if ((lp.kind === 'task-open' || lp.kind === 'task-done') && line.length >= lp.end + 3) { mdPushToken(tokens, lp.end, lp.end + 3, lp.kind); mdScanInline(line, lp.end + 3, tokens); return tokens; }
      mdScanInline(line, lp.end, tokens); return tokens;
    }
    mdScanInline(line, 0, tokens); return tokens;
  });
}

function mdMatchBlockTrigger(text, cursor) {
  if (cursor < 0 || cursor > text.length) { return null; }
  const start = mdLineStart(text, cursor), end = mdLineEnd(text, cursor);
  if (cursor !== end) { return null; }
  const line = text.slice(start, end), indent = mdLeadingSpaces(line), rest = line.slice(indent);
  const kind = /^#{1,6} ?$/.test(rest) ? 'heading' : /^[-+*] ?$/.test(rest) ? 'unordered' : /^1[.)] ?$/.test(rest) ? 'ordered'
    : (rest === '>' || rest === '> ') ? 'quote' : /^(?:`{3,}|~{3,})$/.test(rest) ? 'code' : rest === '|' ? 'table' : null;
  if (!kind || mdOpenFence(text.slice(0, start)) !== null) { return null; }
  if (start > 0 && text[start - 1] === '\n') {
    const prev = text.slice(mdLineStart(text, start - 1), start - 1), pRest = prev.slice(mdLeadingSpaces(prev));
    if ((kind === 'unordered' && /^[-+*](?: |$)/.test(pRest)) || (kind === 'ordered' && /^\d+[.)](?: |$)/.test(pRest)) ||
        (kind === 'quote' && /^>(?: |$)/.test(pRest)) || (kind === 'table' && pRest.startsWith('|'))) { return null; }
  }
  return { from: start + indent, to: cursor, kind };
}

function mdParseListItem(line) {
  const indent = mdLeadingSpaces(line), rest = line.slice(indent);
  let kindObj, mLen;
  if (rest[0] === '-' || rest[0] === '*' || rest[0] === '+') { kindObj = { type: 'bullet', marker: rest[0] }; mLen = 1; }
  else {
    const m = /^(\d+)([.)])/.exec(rest);
    if (!m || m[1].length > 15 || !Number.isSafeInteger(Number(m[1]))) { return null; }
    kindObj = { type: 'ordered', number: Number(m[1]), delimiter: m[2] }; mLen = m[0].length;
  }
  const spaces = mdLeadingSpaces(rest.slice(mLen));
  if (spaces === 0) { return null; }
  let sepEnd = indent + mLen + 1, markerEnd = indent + mLen + spaces;
  if (kindObj.type === 'bullet' && /^\[[ xX]\] /.test(line.slice(markerEnd))) {
    sepEnd = markerEnd + 4; markerEnd += 3 + mdLeadingSpaces(line.slice(markerEnd + 3)); kindObj = { type: 'task', marker: kindObj.marker };
  }
  return { indent, sepEnd, markerEnd, kind: kindObj };
}

function mdListContinuation(item) {
  return item.kind.type === 'bullet' ? item.kind.marker + ' ' : item.kind.type === 'ordered' ? (item.kind.number + 1) + item.kind.delimiter + ' ' : item.kind.marker + ' [ ] ';
}

function mdComputeTabEdit(text, selStart, selEnd, outdent) {
  if (selStart !== selEnd && text.slice(selStart, selEnd).includes('\n')) {
    const blockStart = mdLineStart(text, selStart), endsAtNl = selEnd > blockStart && text[selEnd - 1] === '\n';
    const blockEnd = mdLineEnd(text, endsAtNl ? selEnd - 1 : selEnd), lines = text.slice(blockStart, blockEnd).split('\n');
    let firstDelta = 0, totalDelta = 0, lastDelta = 0;
    const nextLines = lines.map((line, idx) => {
      if (!outdent) { if (idx === 0) { firstDelta = MD_INDENT_UNIT; } totalDelta += MD_INDENT_UNIT; return MD_TAB_STOP + line; }
      const rm = Math.min(MD_INDENT_UNIT, mdLeadingSpaces(line));
      if (idx === 0) { firstDelta = -rm; } if (idx === lines.length - 1) { lastDelta = -rm; } totalDelta -= rm; return line.slice(rm);
    });
    if (outdent && totalDelta === 0) { return null; }
    const nextText = nextLines.join('\n'), nextEnd = (outdent && !endsAtNl && lastDelta !== 0)
      ? Math.max(blockStart + nextText.length - nextLines[nextLines.length - 1].length, selEnd + totalDelta) : selEnd + totalDelta;
    return { from: blockStart, to: blockEnd, insert: nextText, nextStart: Math.max(blockStart, selStart + firstDelta), nextEnd: Math.max(blockStart, nextEnd) };
  }
  const start = mdLineStart(text, selStart);
  if (outdent) {
    const rm = Math.min(MD_INDENT_UNIT, mdLeadingSpaces(text.slice(start, mdLineEnd(text, selStart))));
    return rm === 0 ? null : { from: start, to: start + rm, insert: '', nextStart: start + Math.max(0, (selStart - start) - rm), nextEnd: start + Math.max(0, (selEnd - start) - rm) };
  }
  return mdOpenFence(text.slice(0, start)) !== null
    ? { from: selStart, to: selEnd, insert: MD_TAB_STOP, nextStart: selStart + MD_INDENT_UNIT, nextEnd: selStart + MD_INDENT_UNIT }
    : { from: start, to: start, insert: MD_TAB_STOP, nextStart: selStart + MD_INDENT_UNIT, nextEnd: selEnd + MD_INDENT_UNIT };
}

function mdComputeEnterEdit(text, cursor) {
  const start = mdLineStart(text, cursor), end = mdLineEnd(text, cursor);
  if (mdOpenFence(text.slice(0, start)) !== null) { return null; }
  const line = text.slice(start, end), item = mdParseListItem(line);
  if (!item || cursor - start < item.markerEnd) { return null; }
  if (line.slice(item.markerEnd).trim() === '') {
    let rep = '';
    if (item.indent > 0) {
      for (const prevLine of text.slice(0, start).split('\n').reverse()) {
        const p = mdParseListItem(prevLine);
        if (p && p.indent < item.indent) { rep = ' '.repeat(p.indent) + mdListContinuation(p); break; }
      }
    }
    return { from: start, to: end, insert: rep, nextStart: start + rep.length, nextEnd: start + rep.length };
  }
  const insert = '\n' + ' '.repeat(item.indent) + mdListContinuation(item);
  return { from: cursor, to: cursor, insert, nextStart: cursor + insert.length, nextEnd: cursor + insert.length };
}

function mdComputeNewlineBelowEdit(text, cursor) {
  const start = mdLineStart(text, cursor), end = mdLineEnd(text, cursor), insert = '\n' + ' '.repeat(mdLeadingSpaces(text.slice(start, end)));
  return { from: end, to: end, insert, nextStart: end + insert.length, nextEnd: end + insert.length };
}
function mdComputeBackspaceListEdit(text, cursor) {
  const start = mdLineStart(text, cursor), end = mdLineEnd(text, cursor);
  if (mdOpenFence(text.slice(0, start)) !== null) { return null; }
  const line = text.slice(start, end), item = mdParseListItem(line);
  if (!item) { return null; }
  const offset = cursor - start;
  if (offset > item.sepEnd) { return /^ +$/.test(line.slice(item.sepEnd, offset)) ? { from: start + item.sepEnd, to: cursor, insert: '', nextStart: start + item.sepEnd, nextEnd: start + item.sepEnd } : null; }
  if (offset < item.sepEnd) { return null; }
  let ctx = 'topLevel';
  for (let at = start; at > 0;) {
    const pe = at - 1, ps = mdLineStart(text, pe), prev = text.slice(ps, pe);
    if (prev.trim() === '') { break; }
    const pi = mdParseListItem(prev);
    if (pi && pi.indent === item.indent) {
      ctx = (pi.kind.type === 'ordered' && item.kind.type === 'ordered' ? pi.kind.delimiter === item.kind.delimiter : (pi.kind.type !== 'ordered' && item.kind.type !== 'ordered' && pi.kind.marker === item.kind.marker)) ? 'sibling' : 'topLevel';
      break;
    }
    if (pi && pi.indent < item.indent) { ctx = 'nested'; break; }
    if (!pi && mdLeadingSpaces(prev) <= item.indent) { break; }
    at = ps;
  }
  if (ctx === 'sibling') { return { from: start + item.indent, to: start + item.sepEnd, insert: ' '.repeat(item.sepEnd - item.indent), nextStart: start + item.sepEnd, nextEnd: start + item.sepEnd }; }
  return ctx === 'nested' ? { from: start + item.indent, to: start + item.sepEnd, insert: '', nextStart: start + item.indent, nextEnd: start + item.indent } : { from: start, to: start + item.sepEnd, insert: '', nextStart: start, nextEnd: start };
}

function mdComputePasteEdit(text, selStart, selEnd, rawClip) {
  const sanitized = String(rawClip == null ? '' : rawClip).replace(/\r\n?/g, '\n').replace(/\t/g, MD_TAB_STOP).replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f]/g, '');
  const start = mdLineStart(text, selStart);
  let baseIndent = 0;
  if (sanitized.includes('\n') && mdOpenFence(text.slice(0, start)) === null) {
    const prefix = text.slice(start, selStart), item = mdParseListItem(prefix);
    baseIndent = Math.min(item ? item.markerEnd : mdLeadingSpaces(prefix), prefix.length);
  }
  const pad = baseIndent > 0 ? ' '.repeat(baseIndent) : '';
  const insert = (pad && sanitized.includes('\n')) ? sanitized.split('\n').map((l, idx) => (idx > 0 && l.length > 0 ? pad + l : l)).join('\n') : sanitized;
  return { from: selStart, to: selEnd, insert, nextStart: selStart + insert.length, nextEnd: selStart + insert.length };
}
