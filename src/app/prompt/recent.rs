//! 最近修改页面的派生模型：跨条目汇总已入库页，按修改时间倒序供底部抽屉渲染。

use crate::app::markdown::TemplateStatus;
use crate::platform::format_relative_time;

use super::{
    PromptEditing, PromptPage, PromptPageId, PromptPanel, page_display_title, page_title_status,
};

/// 抽屉展开时至少保留的条目高度；记录不足时也留出第二行位置。
pub const RECENT_MIN_VISIBLE_ENTRIES: usize = 2;
/// 参与排序的最近页面上限。
pub const MAX_RECENT_PAGES: usize = 20;

/// 抽屉一行（渲染占 2 行）：条目、页、显示标题、状态与相对时间。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentPageRow {
    pub item_id: i64,
    pub page_id: PromptPageId,
    pub prompt_name: String,
    pub page_title: String,
    pub status: Option<TemplateStatus>,
    pub updated_at: i64,
    pub time_label: String,
    /// 是否为当前正在编辑的条目 + 页。
    pub current: bool,
}

/// 实时编辑上下文：编辑目标、当前页与实时正文（用于抽屉里的标题实时刷新）。
pub type LiveEditor<'a> = (PromptEditing, PromptPageId, &'a str);

/// 页面正文是否具备进入 `recent` 的资格：去首尾空白后非空。
///
/// 覆盖：新建空白页、添加模板块后删除变空、手动清空正文（含仅剩空格/换行/制表符）。
fn has_recent_content(content: &str) -> bool {
    !content.trim().is_empty()
}

/// 读取页面参与 `recent` 投影的有效正文：
/// 当前正在编辑的已入库页优先读实时编辑器正文，其余页读已保存正文。
fn effective_page_content<'a>(
    item_id: i64,
    page: &'a PromptPage,
    live: Option<LiveEditor<'a>>,
) -> &'a str {
    match live {
        Some((PromptEditing::Item(live_item), live_page, text))
            if live_item == item_id && live_page == page.id =>
        {
            text
        }
        _ => page.content.as_str(),
    }
}

/// 汇总当前工作区全部非空已入库页，按 `updated_at` 倒序（同刻按页 id 倒序），截断到 20 条。
pub fn recent_page_rows(
    panel: &PromptPanel,
    live: Option<LiveEditor<'_>>,
    now_secs: i64,
) -> Vec<RecentPageRow> {
    let mut rows = Vec::new();
    for item in panel.tree.items() {
        for (index, page) in item.pages.iter().enumerate() {
            if page.id.saved().is_none() {
                continue;
            }
            let content = effective_page_content(item.id, page, live);
            if !has_recent_content(content) {
                continue;
            }
            let (_, status) = page_title_status(content);
            let current = matches!(
                live,
                Some((PromptEditing::Item(item_id), page_id, _))
                    if item_id == item.id && page_id == page.id
            );
            rows.push(RecentPageRow {
                item_id: item.id,
                page_id: page.id,
                prompt_name: item.name.clone(),
                page_title: page_display_title(page, index, content),
                status,
                updated_at: page.updated_at,
                time_label: format_relative_time(page.updated_at, now_secs),
                current,
            });
        }
    }
    rows.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| right.page_id.saved().cmp(&left.page_id.saved()))
    });
    rows.truncate(MAX_RECENT_PAGES);
    rows
}

/// 具备进入 `recent` 资格的非空已入库页总数（与 `recent_page_rows` 使用同一过滤口径）。
///
/// 抽屉几何会按 `MAX_RECENT_PAGES` 截断后再计算高度。
pub fn recent_page_count(panel: &PromptPanel, live: Option<LiveEditor<'_>>) -> usize {
    panel
        .tree
        .items()
        .iter()
        .map(|item| {
            item.pages
                .iter()
                .filter(|page| {
                    page.id.saved().is_some()
                        && has_recent_content(effective_page_content(item.id, page, live))
                })
                .count()
        })
        .sum()
}

#[cfg(test)]
mod tests;
