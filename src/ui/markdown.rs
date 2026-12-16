//! markdown 高亮词法：按逻辑行扫描语法区间，输出与渲染无关的 token。

use std::ops::Range;

use crate::app::markdown::{self, SlashCommandId};

/// 高亮语义分类；样式映射见 `ui/style.rs`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Marker,
    /// 标题的 `#` 标记（与通用标记区分：标题符号单独高亮）。
    HeadingMarker,
    Heading,
    Strong,
    Emphasis,
    Strikethrough,
    InlineCode,
    CodeBlock,
    Quote,
    LinkText,
    Url,
    /// 无序列表项目符号（`-`/`*`/`+` 及其后随空白）。
    ListBullet,
    /// 有序列表序号（`1.`/`1)` 及其后随空白）。
    ListOrdered,
    /// 任务列表复选框 `[ ]`（未完成）。
    TaskOpen,
    /// 任务列表复选框 `[x]`（已完成）。
    TaskDone,
    /// `&&&` 起止行的结构标记（`&&&`、`--start`/`--end`、状态与元数据）。
    TemplateMarker,
    /// 模板块命令名；`None` 为未知命令。
    TemplateCommand(Option<SlashCommandId>),
    /// 标题占位符 `{title: …}`。
    TemplateTitle,
    /// `+++` 起止行的结构标记。
    SuppleMarker,
    /// 补充块命令名。
    SuppleCommand,
    /// `@path/to/file` 文件提及。
    FileMention,
    /// `@[refer-file](path)` 文件引用。
    ReferFile,
    /// `@[refer-folder](path)` 目录引用。
    ReferFolder,
    /// `@[refer-image](path)` 图片引用。
    ReferImage,
    /// `@[refer-skill](path)` Skill 引用。
    ReferSkill,
    /// `@[refer-mcp](server)` MCP 引用。
    ReferMcp,
    /// `@[refer-subagent](target)` Subagent 引用。
    ReferSubagent,
    /// `@[refer-external](target)` External Agent 引用。
    ReferExternal,
    /// `@[refer-remote](host_id)` Remote 主机引用。
    ReferRemote,
    /// `@ref/末两段` 短引用（文件 / 文件夹 / 图片由形状推断，统一一种样式）。
    ShortRef,
    /// 模板块预设字段名（`- Requirements:` 中的 `Requirements`），按字段独立配前景色、不铺背景。
    TemplateField(TemplateFieldKind),
    /// 模板块预设字段结构符（`- ` 与 `:`/`：`），与字段名同前景色、不铺背景。
    TemplateFieldMarker(TemplateFieldKind),
}

/// 模板块预设字段标签的分类：每个预设字段一种独立颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateFieldKind {
    Reference,
    Location,
    Description,
    Reproduction,
    Requirements,
    Expectations,
    Goal,
    Notes,
}

impl TemplateFieldKind {
    /// 全部预设字段（顺序与模板块字段顺序一致）。
    pub const ALL: [Self; 8] = [
        Self::Reference,
        Self::Location,
        Self::Description,
        Self::Reproduction,
        Self::Requirements,
        Self::Expectations,
        Self::Goal,
        Self::Notes,
    ];

    /// 字段名 → 分类；非预设字段返回 `None`。
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Reference" => Self::Reference,
            "Location" => Self::Location,
            "Description" => Self::Description,
            "Reproduction" => Self::Reproduction,
            "Requirements" => Self::Requirements,
            "Expectations" => Self::Expectations,
            "Goal" => Self::Goal,
            "Notes" => Self::Notes,
            _ => return None,
        })
    }
}

/// 引用类型 → 高亮分类。
fn refer_token(kind: markdown::ReferKind) -> TokenKind {
    match kind {
        markdown::ReferKind::File => TokenKind::ReferFile,
        markdown::ReferKind::Folder => TokenKind::ReferFolder,
        markdown::ReferKind::Image => TokenKind::ReferImage,
        markdown::ReferKind::Skill => TokenKind::ReferSkill,
        markdown::ReferKind::Mcp => TokenKind::ReferMcp,
        markdown::ReferKind::Subagent => TokenKind::ReferSubagent,
        markdown::ReferKind::External => TokenKind::ReferExternal,
        markdown::ReferKind::Remote => TokenKind::ReferRemote,
    }
}

/// 逻辑行上的高亮区间（字节偏移，行内）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

/// 扫描全文，返回每条逻辑行的 token，与 `text.split('\n')` 一一对应。
pub fn scan(text: &str) -> Vec<Vec<Token>> {
    let blocks = markdown::block_line_infos(text);
    let mut state = ScanState::default();
    text.split('\n')
        .enumerate()
        .map(|(index, line)| scan_line(line, blocks.get(index).copied().flatten(), &mut state))
        .collect()
}

/// 纯 Markdown 扫描（忽略 `&&&`/`+++` 模板块结构），供 Docs 编辑器使用。
pub fn scan_plain(text: &str) -> Vec<Vec<Token>> {
    let mut state = ScanState::default();
    text.split('\n')
        .map(|line| scan_line(line, None, &mut state))
        .collect()
}

/// 跨行扫描状态：围栏的开合与定界符（块归属由 `block_scan` 提供）。
#[derive(Debug, Default, Clone, Copy)]
struct ScanState {
    fence: Option<(u8, usize)>,
}

/// 扫描单行，按围栏/块状态产出 token。
fn scan_line(
    line: &str,
    block: Option<markdown::BlockLineInfo>,
    state: &mut ScanState,
) -> Vec<Token> {
    let mut tokens = Vec::new();
    if let Some((marker, length)) = state.fence {
        if markdown::fence_delimiter(line).is_some_and(|(m, l)| m == marker && l >= length) {
            state.fence = None;
            push(&mut tokens, 0..line.len(), TokenKind::Marker);
        } else {
            push(&mut tokens, 0..line.len(), TokenKind::CodeBlock);
        }
        return tokens;
    }
    if let Some(delim) = markdown::fence_delimiter(line) {
        state.fence = Some(delim);
        push(&mut tokens, 0..line.len(), TokenKind::Marker);
        return tokens;
    }
    if let Some(info) = block {
        match (info.kind, info.role) {
            (markdown::BlockKind::Template, markdown::BlockRole::Start) => {
                scan_template_start(line, &mut tokens);
                return tokens;
            }
            (markdown::BlockKind::Template, markdown::BlockRole::End) => {
                scan_template_end(line, &mut tokens);
                return tokens;
            }
            (markdown::BlockKind::Supple, markdown::BlockRole::Start) => {
                scan_supple_start(line, &mut tokens);
                return tokens;
            }
            (markdown::BlockKind::Supple, markdown::BlockRole::End) => {
                scan_supple_end(line, &mut tokens);
                return tokens;
            }
            (_, markdown::BlockRole::Middle) => {
                if let Some(range) = standalone_title(line) {
                    push(&mut tokens, range, TokenKind::TemplateTitle);
                    return tokens;
                }
                if markdown::parse_worktree_line(line).is_some() {
                    let start = line.len() - line.trim_start().len();
                    push(
                        &mut tokens,
                        start..line.trim_end().len(),
                        TokenKind::TemplateMarker,
                    );
                    return tokens;
                }
            }
        }
    }
    if let Some(marker_end) = heading(line) {
        push(&mut tokens, 0..marker_end, TokenKind::HeadingMarker);
        push(&mut tokens, marker_end..line.len(), TokenKind::Heading);
        return tokens;
    }
    if is_rule(line) {
        push(&mut tokens, 0..line.len(), TokenKind::Marker);
        return tokens;
    }
    if let Some(prefix_end) = quote_prefix(line) {
        push(&mut tokens, 0..prefix_end, TokenKind::Marker);
        push(&mut tokens, prefix_end..line.len(), TokenKind::Quote);
        return tokens;
    }
    if let Some((prefix_end, kind)) = list_prefix(line) {
        // 模板块内的预设字段标签：`- ` 与 `:`/`：` 走字段前景色不铺底，字段名本身带同色系深底，
        // 冒号之后仍走行内语法（保持 `@` 提及与行内代码的高亮）。
        // 必须在常规项目符号成段之前判断，否则 `- ` 会先被当成 ListBullet 抢走。
        if block.is_some_and(|info| info.role == markdown::BlockRole::Middle)
            && kind == TokenKind::ListBullet
            && line[..prefix_end].trim_start().starts_with('-')
            && let Some((name_end, field_end, field_kind)) = preset_template_field(line, prefix_end)
        {
            let bullet_start = line.len() - line.trim_start_matches(' ').len();
            push(
                &mut tokens,
                bullet_start..prefix_end,
                TokenKind::TemplateFieldMarker(field_kind),
            );
            push(
                &mut tokens,
                prefix_end..name_end,
                TokenKind::TemplateField(field_kind),
            );
            push(
                &mut tokens,
                name_end..field_end,
                TokenKind::TemplateFieldMarker(field_kind),
            );
            scan_inline(line, field_end, &mut tokens);
            return tokens;
        }
        push(&mut tokens, 0..prefix_end, kind);
        // 任务列表：项目符号之后紧跟 `[ ]`/`[x]` 复选框，单独成段以便按状态分色。
        if matches!(kind, TokenKind::TaskOpen | TokenKind::TaskDone) {
            let checkbox_end = prefix_end.saturating_add(3);
            if line.len() >= checkbox_end {
                push(&mut tokens, prefix_end..checkbox_end, kind);
                scan_inline(line, checkbox_end, &mut tokens);
                return tokens;
            }
        }
        scan_inline(line, prefix_end, &mut tokens);
        return tokens;
    }
    scan_inline(line, 0, &mut tokens);
    tokens
}

/// 模板块起始行 token：`&&&` 与 `--start` 为结构标记，命令名按业务分色，标题整体成段。
fn scan_template_start(line: &str, tokens: &mut Vec<Token>) -> bool {
    let Some(parsed) = markdown::parse_template_start_line(line) else {
        return false;
    };
    let title_start = line.find("{title:").unwrap_or(line.len());
    let spans = word_spans(&line[..title_start]);
    if let Some((_, range)) = spans.first() {
        push(tokens, range.clone(), TokenKind::TemplateMarker);
    }
    if let Some((_, range)) = spans.iter().find(|(text, _)| *text == parsed.command) {
        push(
            tokens,
            range.clone(),
            TokenKind::TemplateCommand(SlashCommandId::from_name(parsed.command)),
        );
    }
    if let Some((_, range)) = spans.iter().find(|(text, _)| *text == "--start") {
        push(tokens, range.clone(), TokenKind::TemplateMarker);
    }
    if let Some(open) = line.find("{title:")
        && let Some(close) = line[open..].find('}')
    {
        push(tokens, open..open + close + 1, TokenKind::TemplateTitle);
    }
    true
}

/// 模板块内独立成行的标题占位符 `{title: …}` 区间（允许缩进与尾随空白）；
/// 用于 `--start` 下一行行首的标题行高亮。
fn standalone_title(line: &str) -> Option<Range<usize>> {
    if !markdown::is_title_line(line) {
        return None;
    }
    let start = line.len() - line.trim_start().len();
    let close = line[start..].find('}')?;
    Some(start..start + close + 1)
}

/// 模板块结束行 token：`&&&`、`--end`、状态词与 `{id:}`/`{wt:}` 元数据为结构标记，
/// 命令名按业务分色。
fn scan_template_end(line: &str, tokens: &mut Vec<Token>) -> bool {
    let Some(parsed) = markdown::parse_template_end_line(line) else {
        return false;
    };
    let spans = word_spans(line);
    if let Some((_, range)) = spans.first() {
        push(tokens, range.clone(), TokenKind::TemplateMarker);
    }
    if let Some(command) = parsed.command
        && let Some((_, range)) = spans.iter().find(|(text, _)| *text == command)
    {
        push(
            tokens,
            range.clone(),
            TokenKind::TemplateCommand(SlashCommandId::from_name(command)),
        );
    }
    for (text, range) in &spans {
        if matches!(*text, "--end" | "done" | "in_progress")
            || text.starts_with("{id:")
            || text.starts_with("{wt:")
        {
            push(tokens, range.clone(), TokenKind::TemplateMarker);
        }
    }
    true
}

/// 补充分块起始行 token：`+++` 与 `--start` 为结构标记，命令名分色，标题整体成段。
fn scan_supple_start(line: &str, tokens: &mut Vec<Token>) -> bool {
    let Some(parsed) = markdown::parse_supple_start_line(line) else {
        return false;
    };
    let title_start = line
        .find("{title:")
        .or_else(|| line.find("「title:"))
        .unwrap_or(line.len());
    let spans = word_spans(&line[..title_start]);
    if let Some((_, range)) = spans.first() {
        push(tokens, range.clone(), TokenKind::SuppleMarker);
    }
    if let Some((_, range)) = spans.iter().find(|(text, _)| *text == parsed.command) {
        push(tokens, range.clone(), TokenKind::SuppleCommand);
    }
    if let Some((_, range)) = spans.iter().find(|(text, _)| *text == "--start") {
        push(tokens, range.clone(), TokenKind::SuppleMarker);
    }
    push_inline_title(line, tokens);
    true
}

/// 补充分块结束行 token：`+++`、`--end` 与 `{id:}`/`{wt:}` 为结构标记，命令名分色。
fn scan_supple_end(line: &str, tokens: &mut Vec<Token>) -> bool {
    let Some(parsed) = markdown::parse_supple_end_line(line) else {
        return false;
    };
    let spans = word_spans(line);
    if let Some((_, range)) = spans.first() {
        push(tokens, range.clone(), TokenKind::SuppleMarker);
    }
    if let Some((_, range)) = spans.iter().find(|(text, _)| *text == parsed.command) {
        push(tokens, range.clone(), TokenKind::SuppleCommand);
    }
    for (text, range) in &spans {
        if *text == "--end" || text.starts_with("{id:") || text.starts_with("{wt:") {
            push(tokens, range.clone(), TokenKind::SuppleMarker);
        }
    }
    true
}

/// 行内标题（`{title: …}` 或 `「title: …」`）成段着色。
fn push_inline_title(line: &str, tokens: &mut Vec<Token>) {
    if let Some(open) = line.find("{title:")
        && let Some(close) = line[open..].find('}')
    {
        push(tokens, open..open + close + 1, TokenKind::TemplateTitle);
    } else if let Some(open) = line.find("「title:")
        && let Some(close) = line[open..].find('」')
    {
        push(
            tokens,
            open..open + close + '」'.len_utf8(),
            TokenKind::TemplateTitle,
        );
    }
}

/// 按 ASCII 空白切分单词及行内字节区间；非 ASCII 视为词内字符。
fn word_spans(line: &str) -> Vec<(&str, Range<usize>)> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace() {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        spans.push((&line[start..index], start..index));
    }
    spans
}

/// ATX 标题的标记段结束偏移（`#` 与后随空白）；非法或非标题返回 None。
fn heading(line: &str) -> Option<usize> {
    let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    if rest.is_empty() {
        return Some(hashes);
    }
    let spaces = rest
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    (spaces > 0).then_some(hashes + spaces)
}

/// 水平线：仅由同一种 `-`/`*`/`_`（可夹空白）组成且至少 3 个。
fn is_rule(line: &str) -> bool {
    let mut symbol = None;
    let mut count = 0;
    for ch in line.chars() {
        match ch {
            ' ' | '\t' => {}
            '-' | '*' | '_' => {
                if symbol.is_some_and(|current| current != ch) {
                    return false;
                }
                symbol = Some(ch);
                count += 1;
            }
            _ => return false,
        }
    }
    count >= 3
}

/// 引用前缀结束偏移：行首重复的 `>` 链（可含空白与单个后随空格）。
fn quote_prefix(line: &str) -> Option<usize> {
    let mut index = 0;
    let mut found = false;
    while index < line.len() {
        let start = index;
        while line[index..].starts_with(' ') {
            index += 1;
        }
        if line[index..].starts_with('>') {
            index += 1;
            if line[index..].starts_with(' ') {
                index += 1;
            }
            found = true;
        } else {
            index = start;
            break;
        }
    }
    found.then_some(index)
}

/// 列表标记段：结束偏移与种类（无序 / 有序 / 任务）。
///
/// 任务列表（`- [ ] ` / `- [x] `）的返回偏移停在**项目符号之后**，
/// 复选框由调用方再单独切一段（用来按完成状态分色）。
fn list_prefix(line: &str) -> Option<(usize, TokenKind)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[indent..];
    let bullet = ['-', '*', '+']
        .iter()
        .any(|marker| rest.starts_with(*marker));
    let marker_len = if bullet {
        1
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let delimiter = rest.as_bytes().get(digits).copied();
        if digits == 0 || !matches!(delimiter, Some(b'.') | Some(b')')) {
            return None;
        }
        digits + 1
    };
    let after = &rest[marker_len..];
    let spaces = after
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    if spaces == 0 {
        return None;
    }
    let end = indent + marker_len + spaces;
    if bullet {
        // 任务列表：项目符号后紧跟 `[ ]` 或 `[x]`（GfmTaskListItem 形状）。
        let task = &line[end..];
        if task.starts_with("[ ]") && task.as_bytes().get(3) == Some(&b' ') {
            return Some((end, TokenKind::TaskOpen));
        }
        if (task.starts_with("[x]") || task.starts_with("[X]"))
            && task.as_bytes().get(3) == Some(&b' ')
        {
            return Some((end, TokenKind::TaskDone));
        }
        return Some((end, TokenKind::ListBullet));
    }
    Some((end, TokenKind::ListOrdered))
}

/// 模板块预设字段区间与分类：项目符号后为 `名称:` / `名称：` 且名称命中预设字段时，
/// 返回 `(字段名结束偏移, 含冒号结束偏移, 字段分类)`。
fn preset_template_field(
    line: &str,
    prefix_end: usize,
) -> Option<(usize, usize, TemplateFieldKind)> {
    let rest = line.get(prefix_end..)?;
    let (colon_idx, colon) = rest
        .char_indices()
        .find(|(_, ch)| matches!(ch, ':' | '：'))?;
    let kind = TemplateFieldKind::from_name(&rest[..colon_idx])?;
    let name_end = prefix_end + colon_idx;
    Some((name_end, name_end + colon.len_utf8(), kind))
}

/// 行内语法扫描：代码段优先，内部不再解析其他标记。
fn scan_inline(line: &str, base: usize, tokens: &mut Vec<Token>) {
    let mut index = base;
    while index < line.len() {
        let rest = &line[index..];
        if rest.starts_with('`')
            && let Some(close) = rest[1..].find('`')
        {
            push(tokens, index..index + 1, TokenKind::Marker);
            push(tokens, index + 1..index + 1 + close, TokenKind::InlineCode);
            push(
                tokens,
                index + 1 + close..index + 2 + close,
                TokenKind::Marker,
            );
            index += close + 2;
            continue;
        }
        // 短引用 `@ref/…` 先于 `@` 提及判定：整段（含前缀）统一着色。
        if rest.starts_with(markdown::SHORT_REF_PREFIX) {
            let prefix = markdown::SHORT_REF_PREFIX.len();
            let body = markdown::short_ref_body_len(line, index + prefix);
            if body > 0 {
                push(tokens, index..index + prefix + body, TokenKind::ShortRef);
                index += prefix + body;
                continue;
            }
        }
        // 引用标记先于 `@` 提及判定：整段（含括号内路径）着引用色，路径不再参与其他语法。
        if rest.starts_with('@')
            && let Some(reference) = markdown::reference_at(line, index)
        {
            push(
                tokens,
                index..reference.range.end,
                refer_token(reference.kind),
            );
            index = reference.range.end;
            continue;
        }
        if rest.starts_with('@')
            && let Some(end) = file_mention_end(line, index)
        {
            push(tokens, index..index + end, TokenKind::FileMention);
            index += end;
            continue;
        }
        if let Some(delimiter) = strong_delimiter(rest)
            && let Some(close) = rest[2..].find(delimiter)
            && close > 0
        {
            push(tokens, index..index + 2, TokenKind::Marker);
            push(tokens, index + 2..index + 2 + close, TokenKind::Strong);
            push(
                tokens,
                index + 2 + close..index + 4 + close,
                TokenKind::Marker,
            );
            index += close + 4;
            continue;
        }
        if rest.starts_with("~~")
            && let Some(close) = rest[2..].find("~~")
            && close > 0
        {
            push(tokens, index..index + 2, TokenKind::Marker);
            push(
                tokens,
                index + 2..index + 2 + close,
                TokenKind::Strikethrough,
            );
            push(
                tokens,
                index + 2 + close..index + 4 + close,
                TokenKind::Marker,
            );
            index += close + 4;
            continue;
        }
        if let Some(delimiter) = emphasis_delimiter(rest)
            && let Some(close) = rest[1..].find(delimiter)
            && close > 0
        {
            push(tokens, index..index + 1, TokenKind::Marker);
            push(tokens, index + 1..index + 1 + close, TokenKind::Emphasis);
            push(
                tokens,
                index + 1 + close..index + 2 + close,
                TokenKind::Marker,
            );
            index += close + 2;
            continue;
        }
        if rest.starts_with('[')
            && let Some(consumed) = link(rest, index, tokens)
        {
            index += consumed;
            continue;
        }
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            push(tokens, index..index + end, TokenKind::Url);
            index += end;
            continue;
        }
        index += next_char_len(rest);
    }
}

/// 粗体分隔符：仅支持 `**`（不将 `__…__` 解析为粗体，避免误高亮 `__init__` 等代码标识符）。
fn strong_delimiter(rest: &str) -> Option<&str> {
    rest.starts_with("**").then_some("**")
}

/// 斜体分隔符：仅支持单个 `*`（排除 `**`；不将 `_…_` 解析为斜体，避免误高亮 `file_version` 等蛇形命名）。
fn emphasis_delimiter(rest: &str) -> Option<char> {
    let mut chars = rest.chars();
    let ch = chars.next()?;
    if ch != '*' {
        return None;
    }
    (chars.next() != Some('*')).then_some('*')
}

/// 链接 `[文字](URL)`；返回消耗的字节数，不匹配返回 None。
fn link(rest: &str, index: usize, tokens: &mut Vec<Token>) -> Option<usize> {
    let text_close = rest.find(']')?;
    let after = rest.get(text_close + 1..)?;
    if !after.starts_with('(') {
        return None;
    }
    let url_close = after.find(')')?;
    push(tokens, index..index + 1, TokenKind::Marker);
    push(tokens, index + 1..index + text_close, TokenKind::LinkText);
    push(
        tokens,
        index + text_close..index + text_close + 2,
        TokenKind::Marker,
    );
    let url_start = index + text_close + 2;
    push(tokens, url_start..url_start + url_close - 1, TokenKind::Url);
    push(
        tokens,
        index + text_close + 1 + url_close..index + text_close + 2 + url_close,
        TokenKind::Marker,
    );
    Some(text_close + url_close + 2)
}

/// 追加非空区间。
fn push(tokens: &mut Vec<Token>, range: Range<usize>, kind: TokenKind) {
    if range.start < range.end {
        tokens.push(Token { range, kind });
    }
}

/// 下一个字符的字节长度。
fn next_char_len(rest: &str) -> usize {
    rest.chars().next().map(char::len_utf8).unwrap_or(1)
}

/// `@` 起始的文件提及长度（含 `@`）：`@` 位于行首或空白/`[` 之后，
/// 路径正文共享 `app::markdown::file_mention_body_len` 且非空；否则返回 None。
fn file_mention_end(line: &str, index: usize) -> Option<usize> {
    let boundary = index == 0
        || line[..index]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_whitespace() || ch == '[');
    if !boundary {
        return None;
    }
    let body_len = markdown::file_mention_body_len(line, index + 1);
    (body_len > 0).then_some(1 + body_len)
}

/// 将编辑器追踪高亮区间类型映射为渲染用 `TokenKind`。
pub fn tracked_span_token_kind(kind: markdown::TrackedSpanKind) -> TokenKind {
    match kind {
        markdown::TrackedSpanKind::FileMention | markdown::TrackedSpanKind::PastedPath => {
            TokenKind::FileMention
        }
        markdown::TrackedSpanKind::Reference(refer) => refer_token(refer),
    }
}

#[cfg(test)]
mod tests;
