//! markdown 编辑领域：块命令、文件提及与模板斜杠命令的触发识别、候选过滤与插入计算，纯函数、无 UI 依赖。

mod blocks;
mod docs_slash;
pub mod fuzzy;
mod mention_paths;
mod refer;
mod refer_shortcut;
mod short_ref;
mod slash;
pub mod spans;
mod supple;
mod template;
mod worktree;

pub use blocks::*;
pub use docs_slash::*;
pub use mention_paths::*;
pub use refer::*;
pub use refer_shortcut::*;
pub use short_ref::*;
pub use slash::*;
pub use spans::{TrackedSpan, TrackedSpanKind, TrackedSpans, at_mention_paste_boundary};
pub use supple::*;
pub use template::*;
pub use worktree::*;

use std::ops::Range;

/// 块命令触发类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockTriggerKind {
    Heading,
    UnorderedList,
    OrderedList,
    Quote,
    CodeBlock,
    Table,
}

/// 触发标记区间：`from` 为标记首字符、`to` 为光标（字节偏移）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockTrigger {
    pub from: usize,
    pub to: usize,
    pub kind: BlockTriggerKind,
}

/// 块命令标识；标题携带级别（1–6）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockCommandId {
    Heading(u8),
    UnorderedList,
    TaskList,
    OrderedList,
    Quote,
    CodeBlock,
    Table,
}

/// 命令插入结果：替换触发区间后的文本与光标在其中的字节偏移。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockInsertion {
    pub text: String,
    pub cursor: usize,
}

/// 块命令面板状态：触发区间、候选命令、高亮索引、窗口锚点与显式视口。
///
/// `anchor` 是窗口底部锚定的条目：窗口以它为底向前回退填满预算。鼠标悬停只改
/// `active` 不动 `anchor`（悬停项必然可见，窗口因此保持稳定）；键盘导航同步锚点到
/// 高亮项，让窗口跟随高亮滚动。`viewport` 是滚轮滚动后的显式窗口起点，滚轮只动它、
/// 不动高亮；键盘导航将其清空，窗口重新跟随高亮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockPanel {
    trigger: BlockTrigger,
    items: Vec<BlockCommandId>,
    active: usize,
    anchor: usize,
    viewport: Option<usize>,
}

impl BlockPanel {
    /// 组装面板状态；`items` 不可为空，`active` 调用方保证在界内。
    pub fn new(trigger: BlockTrigger, items: Vec<BlockCommandId>, active: usize) -> Self {
        Self {
            trigger,
            items,
            active,
            anchor: active,
            viewport: None,
        }
    }

    /// 触发区间。
    pub fn trigger(&self) -> BlockTrigger {
        self.trigger
    }

    /// 候选命令。
    pub fn items(&self) -> &[BlockCommandId] {
        &self.items
    }

    /// 高亮索引。
    pub fn active(&self) -> usize {
        self.active
    }

    /// 窗口锚点条目（窗口底部）。
    pub fn anchor(&self) -> usize {
        self.anchor
    }

    /// 滚轮滚动后的显式视口起点；跟随高亮时为 None。
    pub fn viewport(&self) -> Option<usize> {
        self.viewport
    }

    /// 直接设置高亮索引（鼠标悬停）；越界钳到末项，窗口锚点不动。
    pub fn set_active(&mut self, index: usize) {
        self.active = index.min(self.items.len().saturating_sub(1));
    }

    /// 按偏移循环移动高亮项；窗口锚点跟随高亮，显式视口清除（窗口重新跟随高亮）。
    pub fn move_active(&mut self, delta: isize) {
        let len = self.items.len() as isize;
        self.active = (self.active as isize + delta).rem_euclid(len) as usize;
        self.anchor = self.active;
        self.viewport = None;
    }

    /// 滚轮滚动可见窗口：显式视口从 `base` 起偏移并钳制（不循环），高亮与锚点不动。
    pub fn scroll_viewport(&mut self, delta: isize, base: usize) -> bool {
        let max = self.items.len().saturating_sub(1) as isize;
        let next = (base.min(max as usize) as isize + delta).clamp(0, max) as usize;
        let changed = next != base;
        self.viewport = Some(next);
        changed
    }
}

/// 解析光标所在行的块触发标记。
///
/// 仅在光标位于行尾、行首（可含前导空格）为已知标记、且光标不在未闭合围栏内时返回；
/// 上一行已是同类列表/引用/表格时抑制（自然续写不弹面板）。
pub fn block_trigger(text: &str, cursor: usize) -> Option<BlockTrigger> {
    let start = line_start(text, cursor);
    let end = line_end(text, cursor);
    if cursor != end {
        return None;
    }
    let line = &text[start..end];
    let (kind, marker) = match_marker(line)?;
    if open_fence(&text[..start]).is_some() {
        return None;
    }
    if continues_previous(text, start, kind) {
        return None;
    }
    Some(BlockTrigger {
        from: start + marker,
        to: cursor,
        kind,
    })
}

/// 触发类别对应的候选命令。
pub fn block_commands(kind: BlockTriggerKind) -> Vec<BlockCommandId> {
    match kind {
        BlockTriggerKind::Heading => (1..=6).map(BlockCommandId::Heading).collect(),
        BlockTriggerKind::UnorderedList => {
            vec![BlockCommandId::UnorderedList, BlockCommandId::TaskList]
        }
        BlockTriggerKind::OrderedList => vec![BlockCommandId::OrderedList],
        BlockTriggerKind::Quote => vec![BlockCommandId::Quote],
        BlockTriggerKind::CodeBlock => vec![BlockCommandId::CodeBlock],
        BlockTriggerKind::Table => vec![BlockCommandId::Table],
    }
}

/// 命令的替换文本与光标落点（偏移相对替换文本起点）。
pub fn block_insertion(id: BlockCommandId) -> BlockInsertion {
    match id {
        BlockCommandId::Heading(level) => {
            let text = format!("{} ", "#".repeat(usize::from(level)));
            let cursor = text.len();
            BlockInsertion { text, cursor }
        }
        BlockCommandId::UnorderedList => BlockInsertion {
            text: "- ".into(),
            cursor: 2,
        },
        BlockCommandId::TaskList => BlockInsertion {
            text: "- [ ] ".into(),
            cursor: 6,
        },
        BlockCommandId::OrderedList => BlockInsertion {
            text: "1. ".into(),
            cursor: 3,
        },
        BlockCommandId::Quote => BlockInsertion {
            text: "> ".into(),
            cursor: 2,
        },
        BlockCommandId::CodeBlock => BlockInsertion {
            text: "```\n```".into(),
            cursor: 4,
        },
        BlockCommandId::Table => BlockInsertion {
            text: "|  |  |\n| --- | --- |\n|  |  |".into(),
            cursor: 2,
        },
    }
}

/// 文件提及触发区间：`from` 为 `@` 起始、`to` 为光标，`query` 为 `@` 与光标之间的查询串。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionTrigger {
    pub from: usize,
    pub to: usize,
    pub query: String,
}

/// 工作区文件候选：相对根的路径（`/` 分隔）与是否为目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionEntry {
    pub path: String,
    pub is_directory: bool,
}

/// 提及面板的显示上限。
pub const MENTION_LIMIT: usize = 100;

/// `@` 文件缓存保鲜时间：超过后后台静默重扫（对齐 claude code 的 5s）。
pub const MENTION_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5);

/// 文件提及面板状态：触发区间、过滤后的候选、高亮索引、窗口锚点与显式视口。
///
/// `anchor` 是窗口底部锚定的条目：窗口以它为底向前回退填满预算。鼠标悬停只改
/// `active` 不动 `anchor`（悬停项必然可见，窗口因此保持稳定）；键盘导航同步锚点到
/// 高亮项，让窗口跟随高亮滚动。`viewport` 是滚轮滚动后的显式窗口起点，滚轮只动它、
/// 不动高亮；键盘导航将其清空，窗口重新跟随高亮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionPanel {
    trigger: MentionTrigger,
    items: Vec<MentionEntry>,
    active: usize,
    anchor: usize,
    viewport: Option<usize>,
    scope: Option<String>,
}

impl MentionPanel {
    /// 组装面板状态；`items` 不可为空，`active` 调用方保证在界内。
    ///
    /// 由 `trigger.query` 派生目录 `scope`（兼容既有直接构造测试）；
    /// 正式过滤路径请使用 [`Self::with_scope`] 传入经真实目录校验的 `scope`。
    pub fn new(trigger: MentionTrigger, items: Vec<MentionEntry>, active: usize) -> Self {
        let scope = split_mention_scope(&trigger.query)
            .0
            .and_then(scope_last_segment)
            .map(str::to_string);
        Self::with_scope(trigger, items, active, scope)
    }

    /// 组装面板状态并显式指定经目录存在性校验的 `scope`（供面板右上角显示当前目录名）。
    pub fn with_scope(
        trigger: MentionTrigger,
        items: Vec<MentionEntry>,
        active: usize,
        scope: Option<String>,
    ) -> Self {
        Self {
            trigger,
            items,
            active,
            anchor: active,
            viewport: None,
            scope,
        }
    }

    /// 触发区间。
    pub fn trigger(&self) -> &MentionTrigger {
        &self.trigger
    }

    /// 过滤后的候选。
    pub fn items(&self) -> &[MentionEntry] {
        &self.items
    }

    /// 当前精确浏览目录的末段名；未命中真实根目录前缀时返回 None。
    pub fn scope_name(&self) -> Option<&str> {
        self.scope.as_deref()
    }

    /// 高亮索引。
    pub fn active(&self) -> usize {
        self.active
    }

    /// 窗口锚点条目（窗口底部）。
    pub fn anchor(&self) -> usize {
        self.anchor
    }

    /// 滚轮滚动后的显式视口起点；跟随高亮时为 None。
    pub fn viewport(&self) -> Option<usize> {
        self.viewport
    }

    /// 直接设置高亮索引（鼠标悬停）；越界钳到末项，窗口锚点不动。
    pub fn set_active(&mut self, index: usize) {
        self.active = index.min(self.items.len().saturating_sub(1));
    }

    /// 按偏移循环移动高亮项；窗口锚点跟随高亮，显式视口清除（窗口重新跟随高亮）。
    pub fn move_active(&mut self, delta: isize) {
        let len = self.items.len() as isize;
        self.active = (self.active as isize + delta).rem_euclid(len) as usize;
        self.anchor = self.active;
        self.viewport = None;
    }

    /// 滚轮滚动可见窗口：显式视口从 `base` 起偏移并钳制（不循环），高亮与锚点不动。
    pub fn scroll_viewport(&mut self, delta: isize, base: usize) -> bool {
        let max = self.items.len().saturating_sub(1) as isize;
        let next = (base.min(max as usize) as isize + delta).clamp(0, max) as usize;
        let changed = next != base;
        self.viewport = Some(next);
        changed
    }

    /// 恢复面板的高亮、窗口锚点与显式视口，并统一钳制到当前候选范围内。
    pub fn restore_view_state(&mut self, active: usize, anchor: usize, viewport: Option<usize>) {
        let max = self.items.len().saturating_sub(1);
        self.active = active.min(max);
        self.anchor = anchor.min(max);
        self.viewport = viewport.map(|v| v.min(max));
    }
}

/// 解析光标前的文件提及触发。
///
/// `@` 必须在行首、空白或 `[` 之后，且 `@` 与光标之间只能是查询字符；
/// 围栏代码块内不触发。
pub fn mention_trigger(text: &str, cursor: usize) -> Option<MentionTrigger> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    if open_fence(&text[..line_start(text, cursor)]).is_some() {
        return None;
    }
    let at = text[..cursor].rfind('@')?;
    if let Some(previous) = text[..at].chars().next_back()
        && !(previous.is_whitespace() || previous == '[')
    {
        return None;
    }
    let query = &text[at + 1..cursor];
    if query.chars().any(|ch| !is_mention_query_char(ch)) {
        return None;
    }
    Some(MentionTrigger {
        from: at,
        to: cursor,
        query: query.to_string(),
    })
}

/// 查询字符：非空白且非提及边界标点；允许中文等多字节字符，`.` 属于文件名字符。
pub(crate) fn is_mention_query_char(ch: char) -> bool {
    !ch.is_whitespace()
        && !matches!(
            ch,
            ',' | ';'
                | ':'
                | '!'
                | '?'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '，'
                | '。'
                | '；'
                | '：'
                | '！'
                | '？'
                | '、'
                | '…'
        )
}

/// 过滤结果：匹配后的候选列表 + 若处于精确根目录浏览/过滤态时的目录末段名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionFilterResult {
    pub items: Vec<MentionEntry>,
    pub scope: Option<String>,
}

/// 按查询过滤候选（兼顾 `opencode-v2` 全路径模糊匹配与精确目录 `/` 直属浏览）：
/// 1. 空查询：按路径字典序返回前 `MENTION_LIMIT` 项；
/// 2. 以 `/` 结尾且精确命中真实根目录（目录自身或任一后代存在，如 `@src/`、`@src/ui/` 或 `@empty_dir/`）：
///    仅列出该目录的直接子项（按路径排序），`scope` 返回目录末段名；
/// 3. 其余全部情况（如 `@ui/lx`、`@prompt/sl`、`@ui/`、`@src/ma`、`@main`）：
///    走全路径 `fuzzy::rank_paths` 模糊打分排序；
///    仅当结果非空且全部返回项均位于该 `scope` 前缀下时保留 `scope = Some(...)` 供右上角展示。
pub fn filter_mentions_with_scope(entries: &[MentionEntry], query: &str) -> MentionFilterResult {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut sorted: Vec<&MentionEntry> = entries.iter().collect();
        sorted.sort_by(|a, b| a.path.cmp(&b.path));
        return MentionFilterResult {
            items: sorted.into_iter().take(MENTION_LIMIT).cloned().collect(),
            scope: None,
        };
    }

    let (raw_prefix_scope, raw_rest) = split_mention_scope(trimmed);
    let scoped = raw_prefix_scope.and_then(|raw_scope| {
        scope_last_segment(raw_scope).map(|name| (PreparedScope::new(raw_scope), name))
    });

    // 模式 A：精确根目录 + 尾 `/`（无后续过滤词）→ 单趟同时判定目录存在性并收集直接子项
    if raw_rest.is_empty()
        && let Some((ref prepared, scope_name)) = scoped
    {
        let mut exact_dir_exists = false;
        let mut children: Vec<&MentionEntry> = Vec::new();
        for entry in entries {
            match prepared.classify(entry) {
                Some(ScopeRelation::ExactDir) | Some(ScopeRelation::NestedDescendant) => {
                    exact_dir_exists = true;
                }
                Some(ScopeRelation::DirectChild) => {
                    exact_dir_exists = true;
                    children.push(entry);
                }
                None => {}
            }
        }
        if exact_dir_exists {
            children.sort_by(|a, b| a.path.cmp(&b.path));
            return MentionFilterResult {
                items: children.into_iter().take(MENTION_LIMIT).cloned().collect(),
                scope: Some(scope_name.to_string()),
            };
        }
    }

    // 模式 B：全路径 fuzzysort 模糊匹配（不再要求 `/` 前面从根目录起精确匹配）
    let indices = fuzzy::rank_paths(
        entries,
        trimmed,
        MENTION_LIMIT,
        |entry| entry.path.as_str(),
        |entry| entry.is_directory,
    );
    let items: Vec<MentionEntry> = indices.into_iter().map(|i| entries[i].clone()).collect();
    // 仅当结果非空且全部命中均处于真实前缀目录内时才展示 scope，避免混入外部路径时标题误导。
    let scope = scoped
        .filter(|_| !raw_rest.is_empty() && !items.is_empty())
        .and_then(|(prepared, scope_name)| {
            items
                .iter()
                .all(|item| {
                    matches!(
                        prepared.classify(item),
                        Some(ScopeRelation::DirectChild | ScopeRelation::NestedDescendant)
                    )
                })
                .then(|| scope_name.to_string())
        });
    MentionFilterResult { items, scope }
}

/// 按查询过滤候选（兼容简化调用方与既有测试）。
pub fn filter_mentions(entries: &[MentionEntry], query: &str) -> Vec<MentionEntry> {
    filter_mentions_with_scope(entries, query).items
}

/// 拆分提及 query 的目录范围与过滤词：`src/ui/ma` → (`Some("src/ui/")`, `"ma"`)；
/// 无 `/` → (`None`, 全部 query)。范围前缀含尾 `/`，用于限定候选目录。
fn split_mention_scope(query: &str) -> (Option<&str>, &str) {
    match query.rfind('/') {
        Some(index) => (Some(&query[..=index]), &query[index + 1..]),
        None => (None, query),
    }
}

/// 提取带尾 `/` 目录前缀的末段目录名：`"src/ui/"` → `Some("ui")`，`"/"` / `"src//"` → `None`。
fn scope_last_segment(scope: &str) -> Option<&str> {
    scope
        .strip_suffix('/')?
        .rsplit('/')
        .next()
        .filter(|segment| !segment.is_empty())
}

/// query 的目录范围前缀（含尾 `/`）；无 `/` 返回 None。
pub fn mention_scope(query: &str) -> Option<&str> {
    split_mention_scope(query).0
}

/// 候选条目相对于目录前缀 `scope`（含尾 `/`）的归属关系。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeRelation {
    /// 条目自身即为该目录（`is_directory` 且去尾 `/` 后大小写无关等于前缀目录）。
    ExactDir,
    /// 严格位于该目录下且为直接子项（相对路径非空且不含 `/`）。
    DirectChild,
    /// 严格位于该目录下且为更深层后代（相对路径含 `/`）。
    NestedDescendant,
}

/// 预处理后的目录前缀：ASCII 路径走零分配 `eq_ignore_ascii_case`，仅非 ASCII 回退 `to_lowercase()`。
struct PreparedScope<'a> {
    raw: &'a str,
    raw_dir: &'a str,
    lower: Option<String>,
    lower_dir: Option<String>,
}

impl<'a> PreparedScope<'a> {
    /// `raw` 必须以 `/` 结尾且末段非空。
    fn new(raw: &'a str) -> Self {
        let raw_dir = raw.strip_suffix('/').unwrap_or(raw);
        let (lower, lower_dir) = if raw.is_ascii() {
            (None, None)
        } else {
            (Some(raw.to_lowercase()), Some(raw_dir.to_lowercase()))
        };
        Self {
            raw,
            raw_dir,
            lower,
            lower_dir,
        }
    }

    /// 判定候选条目与 `scope` 的归属关系；不在范围内返回 `None`。
    fn classify(&self, entry: &MentionEntry) -> Option<ScopeRelation> {
        let entry_path = if entry.is_directory {
            entry.path.strip_suffix('/').unwrap_or(&entry.path)
        } else {
            entry.path.as_str()
        };

        // 快路径 1：前缀与条目均纯 ASCII，全程零堆分配。
        if self.lower.is_none() && entry_path.is_ascii() {
            if entry.is_directory && entry_path.eq_ignore_ascii_case(self.raw_dir) {
                return Some(ScopeRelation::ExactDir);
            }
            if entry_path.len() > self.raw.len()
                && entry_path[..self.raw.len()].eq_ignore_ascii_case(self.raw)
            {
                return Some(classify_relative(&entry_path[self.raw.len()..]));
            }
            return None;
        }

        // 快路径 2：前缀纯 ASCII 且条目前 `raw.len()` 字节亦纯 ASCII（如 `src/中文.rs`），零分配。
        if self.lower.is_none()
            && let Some(prefix) = entry_path.get(..self.raw.len())
            && prefix.is_ascii()
        {
            if !prefix.eq_ignore_ascii_case(self.raw) {
                return None;
            }
            let rel = &entry_path[self.raw.len()..];
            return (!rel.is_empty()).then(|| classify_relative(rel));
        }

        // 慢路径：非 ASCII 大小写折叠（含 `'İ'` 2→3 字节、`'K'` 3→1 字节等变长字符），
        // 直接在折叠后的小写串上判定剩余子串，绝不对原串按折叠长度做字节切片。
        let normalized = entry_path.to_lowercase();
        match (self.lower.as_deref(), self.lower_dir.as_deref()) {
            (Some(scope_lower), Some(dir_lower)) => {
                if entry.is_directory && normalized == dir_lower {
                    return Some(ScopeRelation::ExactDir);
                }
                let rest = normalized.strip_prefix(scope_lower)?;
                (!rest.is_empty()).then(|| classify_relative(rest))
            }
            _ => {
                if entry.is_directory && normalized.eq_ignore_ascii_case(self.raw_dir) {
                    return Some(ScopeRelation::ExactDir);
                }
                let prefix = normalized.get(..self.raw.len())?;
                if !prefix.eq_ignore_ascii_case(self.raw) {
                    return None;
                }
                let rest = &normalized[self.raw.len()..];
                (!rest.is_empty()).then(|| classify_relative(rest))
            }
        }
    }
}

/// 根据非空相对路径是否包含 `/` 区分直接子项与更深层后代。
fn classify_relative(rel: &str) -> ScopeRelation {
    if rel.contains('/') {
        ScopeRelation::NestedDescendant
    } else {
        ScopeRelation::DirectChild
    }
}

/// 子序列匹配的字符跨度（首末距离 + 1）；未命中返回 None。
fn subsequence_span(haystack: &str, needle: &str) -> Option<u32> {
    let mut expected = needle.chars();
    let mut current = expected.next()?;
    let mut first: Option<u32> = None;
    for (position, ch) in haystack.chars().enumerate() {
        if ch != current {
            continue;
        }
        let position = u32::try_from(position).ok()?;
        let start = *first.get_or_insert(position);
        match expected.next() {
            Some(next) => current = next,
            None => return Some(position - start + 1),
        }
    }
    None
}

/// 提及插入文本：`@相对路径` 加尾随空格；目录带 `/`。
pub fn mention_insertion(entry: &MentionEntry) -> String {
    if entry.is_directory {
        format!("@{}/ ", entry.path)
    } else {
        format!("@{} ", entry.path)
    }
}

/// @ 提及整块删除范围：光标紧跟提及后的空白时返回（提及起点..光标），供 Backspace 一次删净。
///
/// 提及必须位于行首或空白之后且路径非空；光标不在空白后时返回 None（走普通退格）。
pub fn mention_deletion_range(text: &str, cursor: usize) -> Option<Range<usize>> {
    if cursor == 0 || cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    let previous = text[..cursor].chars().next_back()?;
    if previous != ' ' && previous != '\t' {
        return None;
    }
    let end = cursor - previous.len_utf8();
    mention_token_ranges(text)
        .into_iter()
        .find(|range| range.end == end)
        .map(|range| range.start..cursor)
}

/// 全文中的 @ 提及区间：`@` 位于行首或空白之后，路径非空；跳过代码围栏。
///
/// 与 `parse_references_in` 同一排除规则：围栏内的 `@abc` 是示例文本而非提及，
/// 既不作为快捷候选，也不按整块删除。
pub(crate) fn mention_token_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut index = 0;
    while let Some(offset) = text[index..].find('@') {
        let at = index + offset;
        let boundary = text[..at]
            .chars()
            .next_back()
            .is_none_or(|previous| previous.is_whitespace());
        if boundary && open_fence(&text[..at]).is_none() {
            let body_len = file_mention_body_len(text, at + 1);
            let end = at + 1 + body_len;
            if body_len > 0 {
                ranges.push(at..end);
            }
            index = end;
        } else {
            index = at + 1;
        }
    }
    ranges
}

/// `@` 之后路径正文的词法扫描长度（不含开头 `@`）：供高亮与提及提取共享同一套规则。
///
/// 在原有 `is_mention_query_char` 基础上，额外兼容常见文件路径形态：
/// - Windows 盘符冒号：`@C:\...` / `@D:/...`；
/// - 行号尾缀冒号：`@src/main.rs:42` / `@src/main.rs:10-20`；
/// - 路径内配对括号：`@src/app/(auth)/login.tsx`、`@pages/[id].tsx`、`@file(1).txt`（不吞外层 `(@a)` / `[@a]`）；
/// - 路径内二次 `@`：`@node_modules/@types/node/index.d.ts`、`@assets/icon@2x.png`（不放行 `@@foo`）。
pub(crate) fn file_mention_body_len(text: &str, body_start: usize) -> usize {
    let Some(rest) = text.get(body_start..) else {
        return 0;
    };
    // `@[refer-...` 保留给显式引用语法，缺路径/未闭合时不得降级为普通文件提及。
    if rest.starts_with("[refer-") {
        return 0;
    }
    let mut end = 0usize;
    let mut prev: Option<char> = None;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;

    for (rel, ch) in rest.char_indices() {
        let next_pos = rel + ch.len_utf8();
        if ch != '@' && is_mention_query_char(ch) {
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        if ch == '@'
            && prev
                .is_some_and(|p| matches!(p, '/' | '\\' | '-' | '_' | '.') || p.is_alphanumeric())
        {
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        if ch == ':' {
            let tail = &rest[next_pos..];
            let is_win_drive = rel == 1
                && prev.is_some_and(|p| p.is_ascii_alphabetic())
                && tail.starts_with(['\\', '/']);
            let is_line_suffix = rel > 0 && tail.as_bytes().first().is_some_and(u8::is_ascii_digit);
            if is_win_drive || is_line_suffix {
                end = next_pos;
                prev = Some(ch);
                continue;
            }
            break;
        }
        if ch == '(' && has_matching_delimiter(&rest[next_pos..], '(', ')') {
            paren_depth += 1;
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        if ch == ')' && paren_depth > 0 {
            paren_depth -= 1;
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        if ch == '[' && has_matching_delimiter(&rest[next_pos..], '[', ']') {
            bracket_depth += 1;
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        if ch == ']' && bracket_depth > 0 {
            bracket_depth -= 1;
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        break;
    }
    end
}

/// 在同一非空白词段内前瞻是否存在配对闭合括号，且括号内仅含合法路径字符（无 `,` / `:` 等中断标点），
/// 避免遇到 `@file(1,2).txt` 时吞入半截未闭合括号。
fn has_matching_delimiter(tail: &str, open: char, close: char) -> bool {
    let mut depth = 1usize;
    for ch in tail.chars() {
        if ch.is_whitespace() {
            return false;
        }
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return true;
            }
        } else if ch == '@' || !is_mention_query_char(ch) {
            return false;
        }
    }
    false
}

/// 光标紧跟 `@[refer-*](path) ` 末尾空白时一次性删除整段引用（含尾随空白）。
///
/// 与 `mention_deletion_range` 同构：只有标记完整结束于光标前的空白处才命中。
pub fn reference_deletion_range(text: &str, cursor: usize) -> Option<Range<usize>> {
    if cursor == 0 || cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    let previous = text[..cursor].chars().next_back()?;
    if previous != ' ' && previous != '\t' {
        return None;
    }
    let end = cursor - previous.len_utf8();
    parse_references_in(text, 0, end)
        .into_iter()
        .find(|reference| reference.range.end == end)
        .map(|reference| reference.range.start..cursor)
}

/// 行首标记匹配；返回类别与标记在行内的起始偏移（跳过前导空格）。
fn match_marker(line: &str) -> Option<(BlockTriggerKind, usize)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[indent..];
    if heading_marker(rest) {
        return Some((BlockTriggerKind::Heading, indent));
    }
    if unordered_marker(rest) {
        return Some((BlockTriggerKind::UnorderedList, indent));
    }
    if ordered_marker(rest) {
        return Some((BlockTriggerKind::OrderedList, indent));
    }
    if quote_marker(rest) {
        return Some((BlockTriggerKind::Quote, indent));
    }
    if fence_marker(rest) {
        return Some((BlockTriggerKind::CodeBlock, indent));
    }
    if rest == "|" {
        return Some((BlockTriggerKind::Table, indent));
    }
    None
}

/// 标题标记：1–6 个 `#`，可后随一个空格或行尾。
fn heading_marker(rest: &str) -> bool {
    let hashes = rest.bytes().take_while(|byte| *byte == b'#').count();
    (1..=6).contains(&hashes) && matches!(&rest[hashes..], "" | " ")
}
/// 无序列表标记：单个 `-`/`+`/`*`，可后随一个空格或行尾。
fn unordered_marker(rest: &str) -> bool {
    matches!(rest, "-" | "- " | "+" | "+ " | "*" | "* ")
}

/// 有序列表标记：`1.` 或 `1)`，可后随一个空格或行尾。
fn ordered_marker(rest: &str) -> bool {
    matches!(rest, "1." | "1. " | "1)" | "1) ")
}

/// 引用标记：单个 `>`，可后随一个空格或行尾。
fn quote_marker(rest: &str) -> bool {
    matches!(rest, ">" | "> ")
}

/// 围栏标记：至少 3 个同种 ` 或 `~`，行尾结束。
fn fence_marker(rest: &str) -> bool {
    let mut bytes = rest.bytes();
    let Some(marker) = bytes.next() else {
        return false;
    };
    if marker != b'`' && marker != b'~' {
        return false;
    }
    rest.len() >= 3 && bytes.all(|byte| byte == marker)
}

/// 上一行是否已是同类块头部；用于抑制自然续写时的弹窗。
fn continues_previous(text: &str, line_start_at: usize, kind: BlockTriggerKind) -> bool {
    let Some(before) = text[..line_start_at].strip_suffix('\n') else {
        return false;
    };
    let previous = before.rsplit('\n').next().unwrap_or_default();
    let rest = previous.trim_start_matches(' ');
    match kind {
        BlockTriggerKind::UnorderedList => {
            let bytes = rest.as_bytes();
            matches!(bytes.first(), Some(b'-' | b'+' | b'*'))
                && matches!(bytes.get(1), None | Some(b' '))
        }
        BlockTriggerKind::OrderedList => {
            let bytes = rest.as_bytes();
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            digits > 0
                && matches!(bytes.get(digits), Some(b'.' | b')'))
                && matches!(bytes.get(digits + 1), None | Some(b' '))
        }
        BlockTriggerKind::Quote => {
            let bytes = rest.as_bytes();
            bytes.first() == Some(&b'>') && matches!(bytes.get(1), None | Some(b' '))
        }
        BlockTriggerKind::Table => rest.starts_with('|'),
        BlockTriggerKind::Heading | BlockTriggerKind::CodeBlock => false,
    }
}

/// 前文未闭合的围栏（标记字符与长度）；无则 None。
pub(crate) fn open_fence(text: &str) -> Option<(u8, usize)> {
    let mut open: Option<(u8, usize)> = None;
    for line in text.lines() {
        let trimmed = line.trim_start_matches(' ');
        if line.len() - trimmed.len() > 3 {
            continue;
        }
        let Some(marker) = trimmed.bytes().next() else {
            continue;
        };
        if marker != b'`' && marker != b'~' {
            continue;
        }
        let len = trimmed.bytes().take_while(|byte| *byte == marker).count();
        if len < 3 {
            continue;
        }
        open = match open {
            None => Some((marker, len)),
            Some((open_marker, open_len)) if open_marker == marker && len >= open_len => None,
            current => current,
        };
    }
    open
}

/// 单行前缀内是否存在未闭合的行内反引号代码段。
pub(crate) fn inline_code_open(line_prefix: &str) -> bool {
    let bytes = line_prefix.as_bytes();
    let mut i = 0;
    let mut open_ticks: Option<usize> = None;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let count = i - start;
            match open_ticks {
                None => open_ticks = Some(count),
                Some(n) if n == count => open_ticks = None,
                Some(_) => {}
            }
        } else {
            i += 1;
        }
    }
    open_ticks.is_some()
}

/// 所在逻辑行的起始字节偏移。
fn line_start(text: &str, index: usize) -> usize {
    text[..index].rfind('\n').map_or(0, |offset| offset + 1)
}

/// 所在逻辑行的结束字节偏移。
fn line_end(text: &str, index: usize) -> usize {
    text[index..]
        .find('\n')
        .map_or(text.len(), |offset| index + offset)
}

#[cfg(test)]
mod tests;
