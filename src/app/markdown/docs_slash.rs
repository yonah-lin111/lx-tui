//! Docs 全局编辑器的 `/` 纯 Markdown 命令：5 个内置笔记模板与自定义命令过滤。

use super::{CommandSource, SlashInsertion, SlashItem, SlashScope, slash_score};

/// Docs 内置纯 Markdown 模板标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocsSlashId {
    Note,
    Meeting,
    Checklist,
    Table,
    Callout,
}

impl DocsSlashId {
    /// 全部 Docs 内置模板（按面板展示顺序）。
    pub const ALL: [DocsSlashId; 5] = [
        DocsSlashId::Note,
        DocsSlashId::Meeting,
        DocsSlashId::Checklist,
        DocsSlashId::Table,
        DocsSlashId::Callout,
    ];

    /// 命令名（不含 `/`）。
    pub fn name(self) -> &'static str {
        match self {
            DocsSlashId::Note => "note",
            DocsSlashId::Meeting => "meeting",
            DocsSlashId::Checklist => "checklist",
            DocsSlashId::Table => "table",
            DocsSlashId::Callout => "callout",
        }
    }

    /// 面板右侧简要说明。
    pub fn preview(self) -> &'static str {
        match self {
            DocsSlashId::Note => "Heading & bullets",
            DocsSlashId::Meeting => "Agenda & action items",
            DocsSlashId::Checklist => "Markdown task list",
            DocsSlashId::Table => "2-column table",
            DocsSlashId::Callout => "Quote callout block",
        }
    }
}

/// Docs 内置模板保留名（自定义命令不得占用）。
pub const DOCS_RESERVED_NAMES: [&str; 5] = ["note", "meeting", "checklist", "table", "callout"];

/// 返回 Docs 内置模板正文与插入后光标相对起点的字节偏移。
pub fn docs_slash_content(id: DocsSlashId) -> (String, usize) {
    match id {
        DocsSlashId::Note => ("# \n\n- ".to_string(), 2),
        DocsSlashId::Meeting => (
            "# Meeting: \n\n## Agenda\n\n- \n\n## Notes\n\n- \n\n## Action Items\n\n- [ ] "
                .to_string(),
            11,
        ),
        DocsSlashId::Checklist => ("- [ ] \n- [ ] \n- [ ] ".to_string(), 6),
        DocsSlashId::Table => (
            "| Column 1 | Column 2 |\n| --- | --- |\n|  |  |".to_string(),
            2,
        ),
        DocsSlashId::Callout => ("> **Note:** ".to_string(), 12),
    }
}

/// Docs `/` 候选过滤：5 个内置纯 Markdown 模板 + 用户自定义纯 Markdown 命令（不带 `&&&`/`+++`）。
pub fn docs_slash_filter(custom: &[SlashItem], query: &str) -> Vec<SlashItem> {
    let query = query.to_lowercase();
    let mut candidates: Vec<SlashItem> = DocsSlashId::ALL
        .into_iter()
        .map(SlashItem::docs_builtin)
        .collect();
    candidates.extend(
        custom
            .iter()
            .filter(|item| matches!(item.insertion, SlashInsertion::Raw(_)))
            .cloned(),
    );
    let mut scored: Vec<(u32, usize, SlashItem)> = candidates
        .into_iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let score = slash_score(&item, &query);
            (score > 0).then_some((score, index, item))
        })
        .collect();
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

impl SlashItem {
    /// Docs 内置纯 Markdown 模板候选。
    pub fn docs_builtin(id: DocsSlashId) -> Self {
        Self {
            name: id.name().to_string(),
            source: CommandSource::BuiltIn,
            insertion: SlashInsertion::DocsBuiltin(id),
            preview: id.preview().to_string(),
            scope: SlashScope::Global,
            selectable: true,
        }
    }
}
