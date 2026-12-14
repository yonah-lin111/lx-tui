//! lx 输入框的历史浏览状态机：游标、进入浏览前的草稿与编辑锁。
//!
//! 只做纯状态转换：历史条目来自全局 [`crate::app::state::PromptHistory`]，
//! 本模块不持有条目、不查库、不做 IO。接管与编辑锁条件对齐 `opencode-v2`：
//! - `↑` 只在光标位于全文最开头、`↓` 只在光标位于全文末尾时接管；
//! - 浏览态下若当前输入非空且与所处历史条目文本不同，锁定禁止 `↑`/`↓` 切换且不丢弃 `draft`；
//! - 若将文本改回原样或删空（`""`），编辑锁自动解除，可继续翻历史并恢复原 `draft`。

use crate::app::state::PromptHistoryEntry;

/// 历史浏览状态：游标与进入浏览前的本地草稿（含 `TrackedSpans` 与 `!` 模式前缀）。
#[derive(Debug, Default)]
pub(crate) struct HistoryBrowse {
    /// 当前浏览位置（`None` 表示未在浏览）。
    index: Option<usize>,
    /// 进入浏览时暂存的草稿；越过最新一条时原样恢复。
    draft: PromptHistoryEntry,
}

impl HistoryBrowse {
    /// 是否处于浏览态。
    pub(crate) fn browsing(&self) -> bool {
        self.index.is_some()
    }

    /// 当前浏览位置。
    pub(crate) fn index(&self) -> Option<usize> {
        self.index
    }

    /// 退出浏览态（不改输入框文本）。
    pub(crate) fn end(&mut self) {
        self.index = None;
        self.draft = PromptHistoryEntry::default();
    }

    /// 进入浏览态并暂存当前草稿。
    pub(crate) fn begin(&mut self, draft: PromptHistoryEntry) {
        self.index = None;
        self.draft = draft;
    }

    /// 移动游标到指定条目。
    pub(crate) fn set_index(&mut self, index: usize) {
        self.index = Some(index);
    }

    /// 越过最新一条：清除游标并交出暂存草稿。
    pub(crate) fn take_draft(&mut self) -> PromptHistoryEntry {
        self.index = None;
        std::mem::take(&mut self.draft)
    }
}

/// 一次历史切换的结果：由 [`decide`] 判定，交给调用方写回输入框。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HistoryMove {
    /// 显示第 `index` 条历史；光标按方向落到文首（↑）或文末（↓）。
    Entry {
        index: usize,
        entry: PromptHistoryEntry,
        cursor_at_start: bool,
    },
    /// 越过最新一条：恢复进入浏览前暂存的草稿（光标置末尾）。
    Draft,
}

/// 按方向判定这次按键是否由历史接管，并给出要显示的条目。
///
/// `direction` 为 `-1`（↑）或 `1`（↓）。不接管时返回 `None`，调用方回落光标移动。
///
/// 接管条件（对齐 `opencode-v2`）：
/// - 历史为空 → 不接管；
/// - `↑` 且光标不在全文最开头 → 不接管；`↓` 且光标不在全文末尾 → 不接管；
/// - 未在浏览态时 `↓` → 不接管（无可恢复的"更新的一条"）；
/// - 浏览态下当前序列化输入非空且与所处历史条目文本不同 → 触发编辑锁，不接管且保留 `draft`；
/// - 已在最旧一条继续 `↑` → 不接管（钳住不循环）。
pub(super) fn decide(
    browse: &HistoryBrowse,
    entries: &[PromptHistoryEntry],
    direction: i8,
    input: &str,
    serialized_input: &str,
    cursor: usize,
) -> Option<HistoryMove> {
    if entries.is_empty() {
        return None;
    }
    let up = direction < 0;
    if up && cursor != 0 {
        return None;
    }
    if !up && cursor != input.len() {
        return None;
    }
    match browse.index() {
        // 未在浏览：只有向上才进入历史，并暂存当前草稿。
        None if !up => None,
        None => {
            let index = entries.len() - 1;
            Some(HistoryMove::Entry {
                index,
                entry: entries[index].clone(),
                // `↑` 恢复后光标在文首，才能继续 `↑` 向前翻。
                cursor_at_start: true,
            })
        }
        Some(current) => {
            // 若历史列表因外部变更缩短至 `<= current`，防越界误判：
            // 向上钳制到最新一条，向下才恢复草稿。
            if current >= entries.len() {
                return if up {
                    let index = entries.len() - 1;
                    Some(HistoryMove::Entry {
                        index,
                        entry: entries[index].clone(),
                        cursor_at_start: true,
                    })
                } else {
                    Some(HistoryMove::Draft)
                };
            }
            // opencode-v2 编辑锁：浏览态下非空且文本被修改时阻止切换，保护未提交修改不丢失。
            if !serialized_input.is_empty() && entries[current].text.as_str() != serialized_input {
                return None;
            }
            let next = current as isize + direction as isize;
            if next < 0 {
                return None;
            }
            if next as usize >= entries.len() {
                // 越过最新一条：恢复进入浏览前的草稿。
                return Some(HistoryMove::Draft);
            }
            let index = next as usize;
            Some(HistoryMove::Entry {
                index,
                entry: entries[index].clone(),
                // `↑` 落文首、`↓` 落文末：保证连续同向按键都能继续切换。
                cursor_at_start: up,
            })
        }
    }
}
