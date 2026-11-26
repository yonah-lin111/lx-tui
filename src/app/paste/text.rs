//! 文本粘贴二级面板状态机与候选检测。

use std::borrow::Cow;

use super::PasteAnchor;
use super::folded::{FoldedKind, MAX_FOLDED_BYTES};

/// 文本粘贴面板操作：原文粘贴，或按内置/自定义类型折叠粘贴。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextPasteAction {
    Raw,
    Fold(FoldedKind),
}

impl TextPasteAction {
    /// 内置折叠粘贴便捷构造器。
    pub fn text() -> Self {
        Self::Fold(FoldedKind::Text)
    }

    pub fn code() -> Self {
        Self::Fold(FoldedKind::Code)
    }

    pub fn log() -> Self {
        Self::Fold(FoldedKind::Log)
    }

    /// 若为折叠粘贴动作，返回对应的折叠语义类型。
    pub fn folded_kind(&self) -> Option<&FoldedKind> {
        match self {
            Self::Raw => None,
            Self::Fold(kind) => Some(kind),
        }
    }

    /// 面板条目展示文案：`Paste raw` / `Paste text` / `Paste code` / `Paste log` / `Paste <name>`。
    pub fn label(&self) -> Cow<'static, str> {
        match self {
            Self::Raw => Cow::Borrowed(crate::ui::text::TEXT_PASTE_ACTION_RAW),
            Self::Fold(FoldedKind::Text) => Cow::Borrowed(crate::ui::text::TEXT_PASTE_ACTION_TEXT),
            Self::Fold(FoldedKind::Code) => Cow::Borrowed(crate::ui::text::TEXT_PASTE_ACTION_CODE),
            Self::Fold(FoldedKind::Log) => Cow::Borrowed(crate::ui::text::TEXT_PASTE_ACTION_LOG),
            Self::Fold(kind) => Cow::Owned(format!("Paste {}", kind.chip_word())),
        }
    }
}

/// 经过净化后的文本粘贴候选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextPasteCandidate {
    /// 用于折叠编码的 `trim()` 后正文（已 sanitize）。
    pub content: String,
    /// 用于 `Paste raw` 的完整正文（已 sanitize，保留首尾空白）。
    pub full_text: String,
    /// `content` 的逻辑行数。
    pub line_count: usize,
    /// `content` 是否超过 `MAX_FOLDED_BYTES`（256 KiB）。
    pub too_large: bool,
}

/// 检测一段粘贴文本是否满足行数阈值（`trim()` 后逻辑行数 `>= min_lines`）。
pub fn text_paste_candidate(raw: &str, min_lines: usize) -> Option<TextPasteCandidate> {
    let full_text = crate::app::prompt::text::sanitize(raw);
    let trimmed = full_text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let line_count = trimmed.split('\n').count();
    if line_count < min_lines.max(1) {
        return None;
    }
    let too_large = trimmed.len() > MAX_FOLDED_BYTES;
    Some(TextPasteCandidate {
        content: trimmed.to_string(),
        full_text,
        line_count,
        too_large,
    })
}

/// 文本粘贴二级面板。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextPastePanel {
    /// 用于折叠的 `trim()` 后正文。
    pub content: String,
    /// 用于原文插入的归一化完整文本。
    pub full_text: String,
    /// 正文逻辑行数。
    pub line_count: usize,
    /// 提案锚点（请求时刻的选区或光标）。
    pub anchor: PasteAnchor,
    /// 是否超过单块折叠上限（256 KiB）。
    pub too_large: bool,
    /// 面板条目列表：固定前 4 项（Raw / Text / Code / Log）+ 配置中的自定义项。
    pub actions: Vec<TextPasteAction>,
    active: usize,
    /// 滚轮显式滚动的视口起点；键盘 `move_active` 后清空，窗口重新跟随高亮。
    viewport: Option<usize>,
}

impl TextPastePanel {
    /// 组装文本粘贴面板并把高亮落在首个可用项（默认 `Paste raw`）。
    pub fn new(
        content: String,
        full_text: String,
        anchor: PasteAnchor,
        custom_names: &[String],
    ) -> Self {
        let line_count = content.split('\n').count().max(1);
        let too_large = content.len() > MAX_FOLDED_BYTES;
        let mut actions = Vec::with_capacity(4 + custom_names.len());
        actions.push(TextPasteAction::Raw);
        actions.push(TextPasteAction::text());
        actions.push(TextPasteAction::code());
        actions.push(TextPasteAction::log());
        for name in custom_names {
            if let Some(kind) = FoldedKind::from_name(name) {
                actions.push(TextPasteAction::Fold(kind));
            }
        }
        let mut panel = Self {
            content,
            full_text,
            line_count,
            anchor,
            too_large,
            actions,
            active: 0,
            viewport: None,
        };
        panel.active = panel.first_enabled();
        panel
    }

    /// 折叠操作是否可用（正文非空且未超 256 KiB）。
    pub fn collapse_enabled(&self) -> bool {
        !self.content.is_empty() && !self.too_large
    }

    /// 指定操作是否可用。
    pub fn enabled(&self, action: &TextPasteAction) -> bool {
        match action {
            TextPasteAction::Raw => !self.full_text.is_empty(),
            TextPasteAction::Fold(_) => self.collapse_enabled(),
        }
    }

    /// 供 `CommandPanelView.disabled` 使用的禁用掩码。
    pub fn disabled_mask(&self) -> Vec<bool> {
        self.actions
            .iter()
            .map(|action| !self.enabled(action))
            .collect()
    }

    /// 按下标获取对应动作。
    pub fn action_at(&self, index: usize) -> Option<&TextPasteAction> {
        self.actions.get(index)
    }

    /// 当前高亮索引。
    pub fn active(&self) -> usize {
        self.active
    }

    /// 滚轮显式滚动的视口起点。
    pub fn viewport(&self) -> Option<usize> {
        self.viewport
    }

    /// 滚轮滚动可见窗口：显式视口从 `base` 起偏移并钳制（不循环），高亮不动。
    pub fn scroll(&mut self, delta: isize, base: usize, visible: usize) -> bool {
        let visible = visible.max(1);
        let max_start = self.actions.len().saturating_sub(visible);
        let current = self.viewport.unwrap_or(base).min(max_start);
        let next = (current as isize + delta).clamp(0, max_start as isize) as usize;
        if next == current && self.viewport.is_some() {
            return false;
        }
        self.viewport = Some(next);
        next != current
    }

    /// 当前高亮操作（仅返回可用项）。
    pub fn active_action(&self) -> Option<TextPasteAction> {
        self.actions
            .get(self.active)
            .filter(|action| self.enabled(action))
            .cloned()
    }

    /// 鼠标悬停：仅接受可用项。
    pub fn set_active(&mut self, index: usize) -> bool {
        let Some(action) = self.actions.get(index) else {
            return false;
        };
        if !self.enabled(action) || self.active == index {
            return false;
        }
        self.active = index;
        true
    }

    /// 键盘上下移动高亮：跳过禁用项并清除显式滚轮视口；无可移动项返回 `false`。
    pub fn move_active(&mut self, delta: isize) -> bool {
        if self.actions.is_empty() {
            return false;
        }
        let len = self.actions.len() as isize;
        let mut index = self.active as isize;
        for _ in 0..len {
            index = (index + delta.signum()).rem_euclid(len);
            if self.enabled(&self.actions[index as usize]) {
                let next = index as usize;
                if next == self.active {
                    return self.viewport.take().is_some();
                }
                self.active = next;
                self.viewport = None;
                return true;
            }
        }
        false
    }

    /// 首个可用项索引；全禁用时为 0。
    fn first_enabled(&self) -> usize {
        self.actions
            .iter()
            .position(|action| self.enabled(action))
            .unwrap_or(0)
    }
}

/// 长文本粘贴状态机（不预先改写缓冲区，仅维护选择面板）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TextPasteState {
    panel: Option<TextPastePanel>,
}

impl TextPasteState {
    /// 打开面板。
    pub fn open(&mut self, panel: TextPastePanel) {
        self.panel = Some(panel);
    }

    /// 当前面板。
    pub fn panel(&self) -> Option<&TextPastePanel> {
        self.panel.as_ref()
    }

    /// 当前面板（可变）。
    pub fn panel_mut(&mut self) -> Option<&mut TextPastePanel> {
        self.panel.as_mut()
    }

    /// 取走当前面板（确认时使用）。
    pub fn take(&mut self) -> Option<TextPastePanel> {
        self.panel.take()
    }

    /// 关闭面板；原先打开时返回 `true`。
    pub fn cancel(&mut self) -> bool {
        self.panel.take().is_some()
    }
}

#[cfg(test)]
mod tests;
