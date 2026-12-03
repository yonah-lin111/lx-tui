//! prompt 粘贴提案：候选识别、占位插入与引用/路径二级面板的纯状态转换。
//!
//! 路径粘贴先写入纯路径占位文本，再由面板把占位文本改写成引用格式或保持原样；
//! 取消（Esc/外部点击）回滚到粘贴前，不留下多余撤销步。

use std::ops::Range;

use crate::app::markdown::TrackedSpanKind;
use crate::app::paste::refer_kind;

use super::{EditKind, Prompt, Snapshot};

pub use crate::app::paste::{
    ExpandedPastes, PasteAction, PasteAnchor, PasteCandidate, PasteCandidateKind, PastePanel,
    TextPasteAction, TextPastePanel, TextPasteState,
};

/// 占位插入现场；取消时据此回滚（含撤销步、重做栈与保存态）。
#[derive(Debug)]
struct Staged {
    was_saved: bool,
    revision: u64,
    /// 占位插入前的重做栈：`record` 会清空它，取消必须原样还回。
    redo: Vec<Snapshot>,
}

/// 在途粘贴读取请求：请求代号、发起时修订号与锚点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingPaste {
    request: u64,
    revision: u64,
    anchor: PasteAnchor,
}

/// 粘贴状态机：在途请求、选择面板与占位插入现场。
#[derive(Debug, Default)]
pub struct PasteState {
    pending: Option<PendingPaste>,
    panel: Option<PastePanel>,
    staged: Option<Staged>,
    next_request: u64,
}

impl PasteState {
    /// 发起读取请求：取消旧面板/在途任务并登记新请求代号。
    pub fn begin(&mut self, revision: u64, anchor: PasteAnchor) -> u64 {
        self.panel = None;
        let request = self.next_request.wrapping_add(1);
        self.next_request = request;
        self.pending = Some(PendingPaste {
            request,
            revision,
            anchor,
        });
        request
    }

    /// 收束不进入面板的结果：请求在途且修订未变时清除在途状态并返回登记锚点。
    pub fn settle(&mut self, request: u64, revision: u64) -> Option<PasteAnchor> {
        let pending = self.pending?;
        if pending.request != request || pending.revision != revision {
            return None;
        }
        self.pending = None;
        Some(pending.anchor)
    }

    /// 记录占位插入现场。
    fn set_staged(&mut self, staged: Staged) {
        self.staged = Some(staged);
    }

    /// 取走占位插入现场。
    fn take_staged(&mut self) -> Option<Staged> {
        self.staged.take()
    }

    /// 丢弃占位插入现场（占位文本已被改写或整篇替换）。
    pub fn clear_staged(&mut self) {
        self.staged = None;
    }

    /// 写入面板（占位插入已完成后调用）。
    pub fn open(&mut self, panel: PastePanel) {
        self.pending = None;
        self.panel = Some(panel);
    }

    /// 当前面板。
    pub fn panel(&self) -> Option<&PastePanel> {
        self.panel.as_ref()
    }

    /// 当前面板（可变）。
    pub fn panel_mut(&mut self) -> Option<&mut PastePanel> {
        self.panel.as_mut()
    }

    /// 关闭面板与在途请求（整篇替换时使用；占位文本随整篇一起被替换）。
    pub fn close(&mut self) -> bool {
        let had = self.pending.is_some() || self.panel.is_some();
        self.pending = None;
        self.panel = None;
        self.staged = None;
        had
    }

    /// 关闭面板并作废在途请求；占位现场保留给调用方回滚。
    pub fn cancel(&mut self) -> bool {
        let had = self.pending.is_some() || self.panel.is_some();
        self.pending = None;
        self.panel = None;
        had
    }
}

impl Prompt {
    /// 当前粘贴面板。
    pub fn paste_panel(&self) -> Option<&PastePanel> {
        self.paste.panel()
    }

    /// 发起粘贴读取请求；返回请求代号。上一次占位插入先回滚。
    pub fn begin_paste_read(&mut self, anchor: PasteAnchor) -> u64 {
        self.paste_cancel();
        self.paste.begin(self.revision, anchor)
    }

    /// 写入读取结果：请求与修订匹配时按登记的锚点先占位插入纯路径文本再打开面板。
    ///
    /// 占位插入与后续格式改写同属一步撤销；触碰受保护行时不写入也不打开面板。
    pub fn paste_stage(&mut self, request: u64, candidates: Vec<PasteCandidate>) -> bool {
        if candidates.is_empty() {
            return false;
        }
        let Some(anchor) = self.paste.settle(request, self.revision) else {
            return false;
        };
        let (start, end) = self.snap_paste_anchor(anchor);
        if start > end
            || !self.text.is_char_boundary(start)
            || !self.text.is_char_boundary(end)
            || self.protected_edit(start, end)
        {
            return false;
        }
        let plain: Vec<String> = candidates
            .iter()
            .map(|candidate| candidate.path.to_string_lossy().into_owned())
            .collect();
        let references: Option<Vec<String>> = candidates
            .iter()
            .map(|candidate| {
                crate::app::markdown::format_reference(refer_kind(candidate.kind), &candidate.path)
            })
            .collect();
        let insertion = self.paste_insertion(start, &plain);
        let was_saved = self.is_saved;
        let revision = self.revision;
        let redo = std::mem::take(&mut self.redo);
        if !self.replace_at(start, end, &insertion) {
            self.redo = redo;
            return false;
        }
        self.spans.register_pasted_segments(
            start,
            &insertion,
            &plain,
            TrackedSpanKind::PastedPath,
            &self.text,
        );
        let reference = references
            .map(|references| self.paste_insertion(start, &references))
            .filter(|reference| !reference.is_empty());
        self.paste.set_staged(Staged {
            was_saved,
            revision,
            redo,
        });
        let panel = PastePanel::new(
            request,
            candidates,
            start..start + insertion.len(),
            reference,
        );
        self.paste.open(panel);
        true
    }

    /// 键盘移动粘贴面板高亮；返回是否消费。
    pub fn paste_move(&mut self, delta: isize) -> bool {
        self.paste
            .panel_mut()
            .is_some_and(|panel| panel.move_active(delta))
    }

    /// 鼠标悬停粘贴面板条目；返回是否变化。
    pub fn paste_set_active(&mut self, index: usize) -> bool {
        self.paste
            .panel_mut()
            .is_some_and(|panel| panel.set_active(index))
    }

    /// Esc 取消粘贴面板：回滚占位插入；返回是否消费。
    pub fn paste_escape(&mut self) -> bool {
        self.paste_cancel()
    }

    /// 确认粘贴面板操作：引用改写占位文本，路径保持占位文本。
    pub fn paste_confirm(&mut self, action: PasteAction) -> bool {
        let Some(panel) = self.paste.panel().cloned() else {
            return false;
        };
        if !panel.enabled(action) {
            return false;
        }
        if action == PasteAction::Reference {
            let Some(reference) = panel.reference else {
                return false;
            };
            if !self.rewrite_at(&panel.inserted, &reference) {
                return false;
            }
            self.spans
                .register_pasted_references(panel.inserted.start, &reference, &self.text);
        }
        self.paste.cancel();
        self.paste.clear_staged();
        true
    }

    /// 跨系统/远程路径形态粘贴：无本地候选面板，直接按空白分隔插回缓冲并登记 `PastedPath` 高亮。
    pub fn paste_path_like(&mut self, anchor: PasteAnchor, paths: &[String]) -> bool {
        if paths.is_empty() || paths.iter().any(String::is_empty) {
            return false;
        }
        let (start, end) = self.snap_paste_anchor(anchor);
        if start > end
            || !self.text.is_char_boundary(start)
            || !self.text.is_char_boundary(end)
            || self.protected_edit(start, end)
        {
            return false;
        }
        let insertion = self.paste_insertion(start, paths);
        if !self.replace_at(start, end, &insertion) {
            return false;
        }
        self.spans.register_pasted_segments(
            start,
            &insertion,
            paths,
            TrackedSpanKind::PastedPath,
            &self.text,
        );
        true
    }

    /// 原样粘贴单行未加引号的远程/不存在 Unix 路径：不改写反斜杠、不追加多余空白，
    /// 直接落库并登记 `TrackedSpanKind::PastedPath`（不含尾随空白，且不吞并前邻区间）。
    pub fn paste_verbatim_path(&mut self, anchor: PasteAnchor, raw_path: &str) -> bool {
        if raw_path.is_empty() || raw_path.contains('\n') {
            return false;
        }
        let span_len = raw_path.trim_end_matches([' ', '\t']).len();
        if span_len == 0 {
            return false;
        }
        let (start, end) = self.snap_paste_anchor(anchor);
        if start > end
            || !self.text.is_char_boundary(start)
            || !self.text.is_char_boundary(end)
            || self.protected_edit(start, end)
        {
            return false;
        }
        self.break_group();
        self.record(EditKind::Other);
        self.splice_text_no_extend(start, end, raw_path);
        self.cursor = start + raw_path.len();
        self.clear_other_panels();
        self.scroll_cursor_into_view();
        self.spans.insert(
            start..start + span_len,
            TrackedSpanKind::PastedPath,
            &self.text,
        );
        true
    }

    /// 折叠芯片边界对齐：粘贴锚点落入或覆盖折叠芯片时扩展到完整 token 边界。
    fn snap_paste_anchor(&self, anchor: PasteAnchor) -> (usize, usize) {
        let (start, end) = anchor.range();
        let end = end.min(self.text.len());
        if start > end {
            return (start, end);
        }
        let snapped = crate::app::paste::snap_pasted_range(&self.text, start..end);
        (snapped.start, snapped.end)
    }

    /// 光标紧跟 `@` 后粘贴路径：直接拼在已有 `@` 之后（首条不补前导空格，后续按 ` @` 拼接），
    /// 并把每条 `@<path>` 登记为 `TrackedSpanKind::FileMention`。
    pub fn paste_path_after_at(&mut self, anchor: PasteAnchor, paths: &[String]) -> bool {
        if paths.is_empty() || paths.iter().any(String::is_empty) {
            return false;
        }
        let (start, end) = anchor.range();
        if start != end {
            return false;
        }
        let Some(at) = crate::app::markdown::at_mention_paste_boundary(&self.text, start) else {
            return false;
        };
        if self.protected_edit(start, start) {
            return false;
        }
        let insertion = format!("{} ", paths.join(" @"));
        if !self.replace_at(start, start, &insertion) {
            return false;
        }
        let first_end = at.saturating_add(1).saturating_add(paths[0].len());
        self.spans
            .insert(at..first_end, TrackedSpanKind::FileMention, &self.text);
        let mut pos = first_end.saturating_add(1);
        for path in &paths[1..] {
            let span_end = pos.saturating_add(1).saturating_add(path.len());
            self.spans
                .insert(pos..span_end, TrackedSpanKind::FileMention, &self.text);
            pos = span_end.saturating_add(1);
        }
        true
    }

    /// 取消粘贴面板：回滚占位插入并关闭；返回是否消费。
    pub fn paste_cancel(&mut self) -> bool {
        let staged = self.paste.take_staged();
        let had = self.paste.cancel();
        if let Some(staged) = staged {
            self.restore_staged(staged);
            return true;
        }
        had
    }

    /// 回滚占位插入：弹出该步快照、恢复重做栈、保存态与修订号，编辑痕迹归零且不弹出补全面板。
    fn restore_staged(&mut self, staged: Staged) {
        if let Some(snapshot) = self.undo.pop() {
            self.text = snapshot.text;
            self.cursor = snapshot.cursor;
            self.spans = snapshot.spans;
            self.last_edit = None;
        }
        self.clear_other_panels();
        self.scroll_cursor_into_view();
        self.redo = staged.redo;
        self.is_saved = staged.was_saved;
        self.revision = staged.revision;
        self.autosave = None;
    }

    /// 构造粘贴插入文本：左邻非空白先补空格，末尾补空格。
    pub(super) fn paste_insertion(&self, at: usize, parts: &[String]) -> String {
        let mut insert = parts.join(" ");
        let left_blank = self.text[..at]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        if !left_blank {
            insert.insert(0, ' ');
        }
        insert.push(' ');
        insert
    }

    /// 占位插入/直接插入：一次可撤销编辑，并压制其他面板。
    pub(super) fn replace_at(&mut self, start: usize, end: usize, insert: &str) -> bool {
        if start > end
            || !self.text.is_char_boundary(start)
            || !self.text.is_char_boundary(end)
            || self.protected_edit(start, end)
        {
            return false;
        }
        self.break_group();
        self.record(EditKind::Other);
        self.splice_text(start, end, insert);
        self.cursor = start + insert.len();
        self.clear_other_panels();
        self.scroll_cursor_into_view();
        true
    }

    /// 同一步内的格式改写（占位文本 → 引用文本）：不新增撤销步。
    fn rewrite_at(&mut self, range: &Range<usize>, insert: &str) -> bool {
        if range.end > self.text.len()
            || !self.text.is_char_boundary(range.start)
            || !self.text.is_char_boundary(range.end)
        {
            return false;
        }
        self.splice_text(range.start, range.end, insert);
        self.cursor = range.start + insert.len();
        self.clear_other_panels();
        self.scroll_cursor_into_view();
        true
    }

    /// 清空互斥的编辑器面板；粘贴面板自身不由这里管理。
    pub(super) fn clear_other_panels(&mut self) {
        self.clear_preview_selection();
        self.panel = None;
        self.slash = None;
        self.mention.clear();
        self.refer = None;
        self.panel_suppressed = true;
    }
}
