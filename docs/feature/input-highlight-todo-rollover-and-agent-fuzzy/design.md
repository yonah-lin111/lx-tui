# 输入框 `@` / 粘贴路径高亮修复、Todo 跨日自动更新与 New Agent 弹窗模糊匹配设计文档

> 状态：**已完成实现与单元测试验证（待用户确认是否合并到 `dev`）**
> 关联文档：[task.md](task.md)
> 目标目录：`docs/feature/input-highlight-todo-rollover-and-agent-fuzzy/`
> 参考基线：`/Users/yonah/projects/agent/opencode-v2`（`packages/cli-rs/crates/tui/src/prompt/autocomplete/parts.rs`、`packages/cli-rs/crates/tui/src/prompt/paste.rs`、`packages/tui/src/component/prompt/index.tsx`）

---

## 1. 背景与目标

本次迭代聚焦三项高频体验缺陷与效率优化，分别位于输入框高亮链路、右侧 `Todo` 日程面板与左侧 `Agents` 新建弹窗：

1. **`Prompt` 与 `lx` 输入框中 `@` 内容与粘贴路径高亮异常（后半截断亮 / 裸路径不亮）**（`src/app/markdown/`、`src/app/prompt/`、`src/app/state/lx/`、`src/event/paste.rs`、`src/platform/paste_path.rs`、`src/ui/markdown.rs`、`src/ui/right_panel/prompt/mod.rs`、`src/ui/main_content/lx/input.rs`）：
   - **现象与复现**：如参考截图所示，原地址 `"C:\Users\Lenovo\Desktop\eol config"` 经 `@` 引用形成 `@CLenovo\Desktop\eol config` 后，仅 `@CLenovo\Desktop\eol` 呈现黄色下划线高亮，空格后的 `config` 丢失高亮；同时，在含 Windows 盘符 `:`、路径括号 `()`/`[]`、路径内二次 `@`（如 `@types`）或通过 `PastePanel` 选择 `Insert path`、直接粘贴跨系统/远程路径时，均会出现半截断亮或整段不亮。
   - **目标**：参考 `opencode-v2` 的 Extmark 区间追踪思路，为 `Prompt`（含共享同一编辑器内核的 `Docs`）与 `Lx`（含主输入框、Web、BTW/Agents 追问框）引入轻量纯内存**弹性高亮区间追踪层 `TrackedSpans`**，同步覆盖 `@` 补全确认、字母快捷引用与三类路径粘贴场景，并补强词法扫描兜底，彻底消除半截断亮与裸路径不亮问题。
2. **右侧 `Todo` 面板跨日挂机后时间停留在昨天**（`src/platform/environment.rs`、`src/app/update/todo.rs`、`src/app/update/interaction.rs`、`src/app/update/chat/recap.rs`、`src/app/update/right_panel.rs`）：
   - **现象与复现**：应用跨零点常驻运行到第二天后，`Todo` 面板分割线日期（`yyyy/mm/dd`）、7 日周感知带的今日圆点 `•`、历史未完成顺延横幅（`! N past unfinished`）以及完成日期 `completed_date`、`/addTodo` 候选仍全部停留在昨天。
   - **目标**：接入零点精准唤醒（带 60s 休眠唤醒安全封顶）+ 事件循环/窗口重获焦点/切入 Todo Tab 的多路径日期校对，在跨日时按「智能跟随 + 编辑/拖拽保护」策略自动推进 `today_date` 与 `selected_date`。
3. **左侧 `Agents` 新建弹窗输入框支持模糊匹配**（`src/app/overlay/new_agent.rs`、`src/app/overlay/mod.rs`）：
   - **现象与复现**：`NewAgentDialog::filtered_indices()` 当前仅执行大小写不敏感子串 `.contains()`，不支持输入简写（如 `oc` → `opencode`、`cld` → `claude`、`cx` → `codex`），且按原顺序展示不做相关性排序。
   - **目标**：将 `NewAgentDialog` 拆为独立子模块 `src/app/overlay/new_agent.rs`，参考仓库现有分层模糊打分逻辑，实现「别名 + 可执行文件名（排除父目录噪声）」的有序子序列模糊打分与相关性降序排序，保持与全仓选择器一致的行高亮风格。

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 所属需求 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| 1 | 需求一（输入框高亮） | **高亮边界核心方案** | **方案 A：轻量区间追踪（Extmark 思路）+ 增强词法兜底** | 缓冲区保持纯文本不污染排版；通过 `@` 选入或路径粘贴产生精确 `Range<usize>` 区间，随编辑/撤销/重做自动维护；手打或从 DB 重载的文本由增强词法扫描兜底 |
| 2 | 需求一（输入框高亮） | **粘贴路径高亮覆盖范围** | **方案 A：三类路径粘贴场景全覆盖** | ① 本地存在路径（`PastePanel` 选 `Insert reference` 与 `Insert path`）均登记区间；② 光标紧跟 `@` 后粘贴路径自动剥离外层引号、与 `@` 合并登记整段 `FileMention`（不弹本地 `PastePanel`）；③ 跨系统/远程等本机不存在但符合严格路径形态的粘贴同样登记 `PastedPath` 高亮（排除 `/model` 等单斜杠命令防误判） |
| 3 | 需求一（输入框高亮） | **高亮区间的编辑与退格交互** | **方案 A：可局部编辑的弹性区间 + 末尾整块退格删除** | 光标可自由进入路径内部修改/划选；外部编辑自动平移；区间末尾追加非空白字符自动延伸、追加空白不吞后续正文；光标紧跟区间尾随空格按 `Backspace` 一键整块删净（含中间空格）；删掉开头 `@` 或插入换行自动解除区间退回词法扫描 |
| 4 | 需求二（Todo 跨日） | **跨日切换与打断边界** | **方案 A：智能跟随 + 编辑/拖拽保护** | 跨日前停在旧今日 → 自动切到新今日并清瞬态指针，昨日未完成项按现有逻辑弹出顺延横幅；停在历史某日 → 仅更新 `today_date` 与周条 `•`，不强行切走；跨日瞬间处于行内编辑或拖拽中 → 暂缓切换，结束编辑/拖拽后立即生效 |
| 5 | 需求三（New Agent 模糊） | **匹配字段、排序与 UI 风格** | **方案 A：分层模糊打分 + 相关性重排 + 排除父目录噪声 + 行高亮一致** | 匹配 `launch_names(kind)` 全部别名与 `command` 可执行文件名（剥离开发态 `'/Users/.../lx-tui' chat` 的父目录避免 `oc`/`ag` 误匹配）；精确 > 前缀 > 子串 > 有序子序列（紧密度加权），得分降序、同分保原序；保持仅行高亮、不做单字符变色 |

---

## 3. 总体架构、模块拆分与 1000 行红线预算

### 3.1 生产代码 1000 行红线控制

经 `wc -l` 实测，`src/app/prompt.rs`（982 行）、`src/app/prompt/mention.rs`（996 行）与 `src/app/state/lx.rs`（968 行）均已接近 1000 行上限。本方案采用**新增独立子模块承载核心逻辑 + 原文件极薄接线**策略，同时借需求三把 `NewAgentDialog` 从 `src/app/overlay/mod.rs`（915 行）拆出到独立文件，确保**所有生产文件严格 ≤ 1000 行**：

| 模块/文件 | 性质 | 现有行数 | 预计改动 | 改后行数 | 职责 |
|---|---|---|---|---|---|
| `src/app/markdown/spans.rs` | **新建** | 0 | +260 | ~260 | `TrackedSpanKind`、`TrackedSpan`、`TrackedSpans`（插入、编辑偏移同步、弹性伸缩、不变量校验、尾部整块退格、二分命中） |
| `src/app/markdown.rs` | 修改 | 858 | +55 | ~913 | 导出 `spans`；新增共享词法长度函数 `file_mention_len`（支持 Windows 盘符 `:`、行号 `:N`、平衡 `()`/`[]`、路径内 `@`），统一供 `mention_token_ranges` 与 `ui::markdown` 调用 |
| `src/app/prompt.rs` | 修改 | 982 | +14 | ~996 | `Prompt` / `Snapshot` / `PromptHistory` 增加 `spans: TrackedSpans` 字段；`splice_text` 同步偏移；`backspace` 优先查 `spans.deletion_range`；`tracked_spans()` 只读导出 |
| `src/app/prompt/paste.rs` | 修改 | 305 | +95 | ~400 | `paste_stage` / `paste_confirm` 登记路径/引用区间；新增 `paste_path_like`（跨机/远端路径粘贴）与 `paste_path_after_at`（`@` 后粘贴路径合并）；`restore_staged` 恢复快照 `spans` |
| `src/app/prompt/panel.rs` | 修改 | ~260 | +18 | ~278 | `mention_confirm` / `refer_confirm` 确认插入后登记对应 `TrackedSpanKind` |
| `src/app/prompt/mention.rs` | 修改 | 996 | +2 | ~998 | `format_reference` 回退分支统一走 `encode_path`（避免未转义 `)` 破坏引用高亮） |
| `src/app/state/lx.rs` | 修改 | 968 | +16 | ~984 | `Lx` / `LxSnapshot` 增加 `spans: TrackedSpans`；`tracked_spans()` 只读导出；清空/设置输入同步清 `spans` |
| `src/app/state/lx/edit.rs` | 修改 | ~580 | +38 | ~618 | 新增 `splice_input` 统一改写入口同步 `self.spans`；`backspace` 优先查 `spans.deletion_range`；`undo`/`redo` 恢复 `spans` |
| `src/app/state/lx/panels.rs` | 修改 | 717 | +88 | ~805 | `mention_confirm` / `paste_open` / `paste_confirm` 登记区间；新增 `paste_path_like` 与 `paste_path_after_at`；`Lx::refer_confirm` 在 `refer.rs` 同步登记 |
| `src/app/state/lx/refer.rs` | 修改 | ~160 | +10 | ~170 | `refer_confirm` 确认插入后登记 `TrackedSpan` |
| `src/app/state/lx/mention.rs` | 修改 | 836 | +4 | ~840 | `format_reference` 回退分支统一走 `encode_path` |
| `src/app/state/lx/mention/external.rs` | 修改 | ~450 | +4 | ~454 | `format_external_insert` 经 `encode_path` 转义 |
| `src/platform/paste_path.rs` | 修改 | 342 | +95 | ~437 | 新增 `parse_path_like_text`（纯语法跨平台路径形态解析，含防 `/model` 单斜杠误判） |
| `src/platform/mod.rs` | 修改 | ~140 | +2 | ~142 | 重导出 `parse_path_like_text` 与 `seconds_until_next_local_midnight` |
| `src/event/paste.rs` | 修改 | 579 | +70 | ~649 | `handle_terminal_paste` / `handle_lx_paste_for` / `handle_docs_paste` 接入 `@` 后路径粘贴合并与跨系统/远程路径形态粘贴高亮 |
| `src/ui/markdown.rs` | 修改 | 708 | -8 / +14 | ~714 | `file_mention_end` 委托给 `app::markdown::file_mention_len`，导出 `tracked_span_token_kind` 映射函数 |
| `src/ui/right_panel/prompt/mod.rs` | 修改 | 776 | +24 | ~800 | `paint_row` 传入 `prompt.tracked_spans()`，在非芯片、非代码保护区优先命中 `TrackedSpans` 再回退 `tokens` |
| `src/ui/main_content/lx/input.rs` | 修改 | 475 | +24 | ~499 | `paint_line` 传入 `lx.tracked_spans()`（Shell 模式传空），与 Prompt 完全一致的高亮优先级 |
| `src/platform/environment.rs` | 修改 | ~330 | +42 | ~372 | 新增 `seconds_until_next_local_midnight()` 及纯函数 `seconds_until_midnight_from_hms` |
| `src/app/update/todo.rs` | 修改 | 887 | +38 | ~925 | 新增 `sync_todo_today_date` / `sync_todo_today_date_to`（含编辑/拖拽保护与瞬态指针清理）；`apply_todo_list` 前同步日期 |
| `src/app/update/interaction.rs` | 修改 | 560 | +18 | ~578 | `tick` 调用 `sync_todo_today_date`；`next_deadline` 纳入零点唤醒 + 60s 休眠封顶 |
| `src/app/update/chat/recap.rs` | 修改 | 474 | +3 | ~477 | `on_terminal_focus_gained` 调用 `sync_todo_today_date` |
| `src/app/update/right_panel.rs` | 修改 | ~155 | +5 | ~160 | `select_right_tab` 切入（含同 tab 聚焦）`RightTab::Todo` 时即时校对日期 |
| `src/app/overlay/new_agent.rs` | **新建** | 0 | +185 | ~185 | 从 `overlay/mod.rs` 迁出 `NewAgentDialog`，新增 `command_match_target` + 分层模糊打分排序 |
| `src/app/overlay/mod.rs` | 修改 | 915 | -108 / +2 | ~809 | 声明 `mod new_agent; pub use new_agent::NewAgentDialog;`，移除原内联定义 |

> - **数据库 Schema 零变更**：不修改 `src/db/migration.rs` 与 `SCHEMA_VERSION`。
> - **依赖方向合规**：`ui -> app` 只读访问 `tracked_spans()`；`app` 不引入 `ui`、`event`、`pty`；所有 OS `localtime_r` 逻辑严格收敛在 `src/platform/environment.rs` 内并按 `#[cfg(unix)]` 门控。
> - **无新增第三方依赖**：延续纯 Rust 零外部 crate 方案。

---

## 4. 需求一详细设计：`Prompt` / `Lx` 输入框 `@` 内容与粘贴路径高亮修复

### 4.1 根因拆解（对照截图与源码）

1. **无区间追踪 + 词法字符集过严**：
   - 现有 `src/ui/markdown.rs:688-705` 的 `file_mention_end` 与 `src/app/markdown.rs:538-564` 的 `mention_token_ranges` 共用 `is_mention_query_char`（`src/app/markdown.rs:355-378`），遇**任何空白字符**以及 `:` `(` `)` `[` `]` `{` `}` `,` `@` 即强制中断。
   - 截图示例 `@CLenovo\Desktop\eol config` 中，遇到 `eol` 后的空格即断亮，尾部 `config` 退回普通白色；若是完整 Windows 路径 `@C:\Users\Lenovo\Desktop\eol config`，在 `C` 后的 `:` 就会当场截断，只剩 `@C` 亮。
2. **裸粘贴路径无高亮机制**：
   - `PastePanel` 选 `PasteAction::Path` 时仅保留纯路径文本；粘贴跨系统/远程等本机磁盘不存在的路径时，`candidates_from_paths` 因 `std::fs::metadata` 失败返回 `None`，直接落入 `insert_str` 纯文本；而 `scan_inline` 没有任何裸路径高亮分支。
3. **`@` 后紧跟粘贴路径无合并归一**：
   - 用户先敲 `@` 再粘贴 `"C:\Users\Lenovo\Desktop\eol config"` 时，若命中本地文件会误弹 `PastePanel` 并在 `@` 与路径间插入多余空格；若未命中本地文件则保留外层双引号并直接落纯文本，导致整段既带引号又截断不亮。
4. **少数 `@[refer-*]` 回退分支未转义 `)`**：
   - `src/app/prompt/mention.rs:706, 714`、`src/app/state/lx/mention.rs:692, 704` 与 `src/app/state/lx/mention/external.rs:85-106` 在构造 `@[refer-*](...)` 时未统一经 `encode_path` 转义，路径含 `)` 时会被 `find_closing_paren` 提前闭合。

### 4.2 轻量区间追踪模型：`src/app/markdown/spans.rs`

参考 `opencode-v2` 的 `Extmarks` 区间管理思路，但不引入阻塞光标的硬原子块，而是设计为**可局部编辑的弹性区间集合 `TrackedSpans`**，所有偏移均为**原始文本（raw text）UTF-8 字节偏移**，与 `Projection::display_to_raw` 完全同坐标系：

```rust
// src/app/markdown/spans.rs
use std::ops::Range;

use super::refer::{ReferKind, reference_at};

/// 编辑器追踪的高亮区间类型（纯内存视图辅助，随撤销/重做快照同步）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackedSpanKind {
    /// `@` 面板选入、字母快捷引用或 `@` 后粘贴合并产生的 `@...` 提及。
    FileMention,
    /// 通过粘贴产生的纯路径（本地 `PasteAction::Path` 或跨系统/远端路径粘贴）。
    PastedPath,
    /// 显式引用标记 `@[refer-*](...)`。
    Reference(ReferKind),
}

/// 单条高亮追踪区间：覆盖原文 `[range.start, range.end)`（不含尾随分隔空格）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedSpan {
    pub range: Range<usize>,
    pub kind: TrackedSpanKind,
}

/// 有序且互不重叠的追踪区间集合。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackedSpans {
    items: Vec<TrackedSpan>,
}
```

核心操作与不变量设计：

1. **插入与去重叠（`insert`）**：
   - 忽略空区间或包含 `\n` 的非法区间；
   - 移除所有与新区间相交的旧区间（`span.range.start < range.end && span.range.end > range.start`），按 `range.start` 有序插入，维持「严格递增、互不重叠」不变量。
2. **编辑偏移同步（`apply_edit(edit_start, edit_end, inserted, new_text)`）**：
   - 任何 `text.replace_range(edit_start..edit_end, inserted)` 之后**立即调用**；
   - 设 `delta = inserted.len() as isize - (edit_end - edit_start) as isize`，逐条更新：

```rust
impl TrackedSpans {
    /// 同步一次原文区间替换 `edit_start..edit_end -> inserted` 对所有追踪区间的影响。
    pub fn apply_edit(
        &mut self,
        edit_start: usize,
        edit_end: usize,
        inserted: &str,
        new_text: &str,
    ) {
        if self.items.is_empty() {
            return;
        }
        let added = inserted.len();
        let removed = edit_end.saturating_sub(edit_start);
        let delta = added as isize - removed as isize;
        let has_newline = inserted.contains('\n');
        let has_whitespace = inserted.chars().any(char::is_whitespace);

        let mut next = Vec::with_capacity(self.items.len());
        for span in self.items.drain(..) {
            let s = span.range.start;
            let e = span.range.end;

            // 1. 编辑严格在区间之后：不受影响。
            if edit_start > e {
                if validate_span(new_text, s..e, span.kind) {
                    next.push(span);
                }
                continue;
            }

            // 2. 在区间右边界纯插入：
            //    - 追加空白（如路径后打空格继续写句子）→ 不吞后续正文；
            //    - 追加单行非空白路径字符（如 `eol config` 后补 `\a.txt`）→ 自动延伸区间。
            if edit_start == e && edit_end == e {
                let new_end = if !inserted.is_empty() && !has_whitespace {
                    e + added
                } else {
                    e
                };
                if validate_span(new_text, s..new_end, span.kind) {
                    next.push(TrackedSpan {
                        range: s..new_end,
                        kind: span.kind,
                    });
                }
                continue;
            }

            // 3. 编辑严格在区间之前（含紧贴区间左边界纯插入）：整体平移。
            if edit_end <= s {
                let Some(ns) = shift_offset(s, delta) else {
                    continue;
                };
                let Some(ne) = shift_offset(e, delta) else {
                    continue;
                };
                if validate_span(new_text, ns..ne, span.kind) {
                    next.push(TrackedSpan {
                        range: ns..ne,
                        kind: span.kind,
                    });
                }
                continue;
            }

            // 4. 编辑整块覆盖区间，或在区间内部插入换行：直接解除该条书签。
            if (edit_start <= s && edit_end >= e) || has_newline {
                continue;
            }

            // 5. 编辑落在区间内部或部分跨越左/右边界：按新边界伸缩并做合法性校验。
            let new_start = if edit_start < s {
                // 跨越左边界：保留右半剩余部分从替换结束处起算。
                edit_start + added
            } else {
                s
            };
            let new_end = if edit_end > e {
                // 跨越右边界：原尾被删，仅当替换文本非空白时延伸。
                if !inserted.is_empty() && !has_whitespace {
                    edit_start + added
                } else {
                    edit_start
                }
            } else {
                let Some(shifted) = shift_offset(e, delta) else {
                    continue;
                };
                shifted
            };

            if validate_span(new_text, new_start..new_end, span.kind) {
                next.push(TrackedSpan {
                    range: new_start..new_end,
                    kind: span.kind,
                });
            }
        }
        self.items = next;
    }
}

/// 校验更新后的区间是否仍满足对应语义不变量；不满足即退回词法扫描。
fn validate_span(text: &str, range: Range<usize>, kind: TrackedSpanKind) -> bool {
    if range.start >= range.end
        || range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        return false;
    }
    let slice = &text[range.start..range.end];
    if slice.contains('\n') || slice.trim().is_empty() {
        return false;
    }
    match kind {
        TrackedSpanKind::FileMention => slice.starts_with('@') && slice.len() > 1,
        TrackedSpanKind::PastedPath => true,
        TrackedSpanKind::Reference(expected) => reference_at(text, range.start)
            .is_some_and(|parsed| parsed.kind == expected && parsed.range.end == range.end),
    }
}
```

3. **尾部整块退格（`deletion_range(&self, text, cursor)`）**：
   - 与现有 `mention_deletion_range` 保持完全一致的触发条件：光标前紧邻 `' '` 或 `'\t'`，且紧挨该空白之前正好是某条 `TrackedSpan` 的 `range.end` 时，返回 `Some(span.range.start..cursor)`；
   - 若光标停在 `span.range.end`（无尾随空格，说明用户在微调路径末尾字符）或区间内部，返回 `None` 走单字符退格。
4. **O(log N) 渲染查询（`span_at(&self, raw_pos)`）**：
   - `let idx = self.items.partition_point(|s| s.range.start <= raw_pos);`
   - 检查 `idx.checked_sub(1)` 对应项的 `range.contains(&raw_pos)`。

### 4.3 `Prompt` 与 `Lx` 编辑器集成

- **`Prompt`（`src/app/prompt.rs`、`paste.rs`、`panel.rs`）**：
  - `Prompt`、`Snapshot`、`PromptHistory` 均增加 `spans: TrackedSpans` 字段；
  - `Prompt::splice_text` 改为：
    ```rust
    fn splice_text(&mut self, from: usize, to: usize, insert: &str) {
        self.text.replace_range(from..to, insert);
        self.spans.apply_edit(from, to, insert, &self.text);
    }
    ```
  - 所有全量替换/清空路径（`set_text` / `clear` / `load_text`）同步 `self.spans.clear()`；`restore` / `restore_staged` / `save_history` / `restore_history` 同步恢复 `spans`；
  - `Prompt::backspace` 中，在折叠 token 整块删除之后、`mention_deletion_range` 之前，增加 `self.spans.deletion_range(&self.text, self.cursor)` 优先判定；
  - `Prompt::rewrite_at`（用于 `PasteAction::Reference` 改写占位文本）也走 `splice_text`，改写后再登记新引用区间。
- **`Lx`（`src/app/state/lx.rs`、`edit.rs`、`panels.rs`、`refer.rs`）**：
  - `Lx` 与 `LxSnapshot` 增加 `spans: TrackedSpans` 字段；
  - 在 `src/app/state/lx/edit.rs` 提取唯一改写原语 `pub(super) fn splice_input(&mut self, range: Range<usize>, insert: &str)`，将 `edit.rs`、`panels.rs`、`refer.rs`、`shell.rs` 等处直接调用 `self.input.replace_range` / `insert` / `insert_str` / `remove` 收敛为走 `splice_input`（或在 `clear` / `take_input` / `set_input` 同步 `self.spans.clear()`）；
  - `Lx::backspace` 在 `token_ending_at` 之后、`mention_deletion_range` 之前，优先查 `self.spans.deletion_range(&self.input, self.cursor)`；
  - `Lx::undo` / `redo` 随 `LxSnapshot` 同步还原 `spans`。

### 4.4 粘贴路径三类场景全覆盖

#### 4.4.1 跨平台纯语法路径形态解析（`src/platform/paste_path.rs`）

现有 `parse_path_text` 依赖 `Path::new(...).is_absolute()`，在 macOS 上无法识别 Windows 路径 `"C:\Users\Lenovo\Desktop\eol config"`，且 `candidates_from_paths` 要求磁盘存在。
新增纯函数 `parse_path_like_text(text: &str) -> Option<Vec<String>>`：

```rust
// src/platform/paste_path.rs

/// 纯语法路径形态解析（不检查磁盘存在，支持跨 OS / 远端路径）。
///
/// 每一行（剥离末尾 `\r\n`）必须符合以下任一路径形态：
/// 1. `file://` URI（解码为本机/Windows 路径）；
/// 2. Windows 盘符路径：`X:\...` 或 `X:/...`（无论当前宿主是否 Windows）；
/// 3. Windows UNC 路径：`\\server\share...`；
/// 4. 家目录路径：`~/...`（至少 1 个非空后续字符）；
/// 5. Unix 绝对路径：`/...` 且**至少包含第二段 `/`**（如 `/etc/hosts`、`/opt/my app/a.conf`），
///    显式排除 `/model`、`/cd`、`/resume` 等单斜杠命令文本，防止误把斜杠命令当作路径高亮。
pub fn parse_path_like_text(text: &str) -> Option<Vec<String>> {
    if text.is_empty() {
        return None;
    }
    let text = text
        .strip_suffix('\n')
        .map(|rest| rest.strip_suffix('\r').unwrap_or(rest))
        .unwrap_or(text);
    if text.is_empty() {
        return None;
    }
    let mut paths = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            return None;
        }
        paths.push(parse_path_like_line(line)?);
    }
    (!paths.is_empty()).then_some(paths)
}

fn is_path_like(s: &str) -> bool {
    if s.is_empty() || s.contains('\0') {
        return false;
    }
    let bytes = s.as_bytes();
    // Windows 盘符：`C:\...` 或 `C:/...`
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return true;
    }
    // Windows UNC：`\\host\share`
    if let Some(rest) = s.strip_prefix("\\\\") {
        return rest.find('\\').is_some_and(|i| i > 0 && i + 1 < rest.len());
    }
    // 家目录：`~/...`
    if let Some(rest) = s.strip_prefix("~/") {
        return !rest.is_empty();
    }
    // Unix 绝对路径：排除 `//注释` 及单段斜杠命令 `/model`
    if let Some(rest) = s.strip_prefix('/') {
        return !rest.starts_with('/') && rest.contains('/');
    }
    false
}
```

#### 4.4.2 三类粘贴场景的分派顺序（`src/event/paste.rs`）

在 `handle_terminal_paste`（Prompt）、`handle_docs_paste`（Docs）与 `handle_lx_paste_for`（Lx，非 `shell_mode`/`plain`/`SlashPanel::Cd`）中采用统一三步分派：

1. **优先检测「光标紧跟 `@` 后粘贴路径」**：
   - 判断条件：无反向跨行选区，且粘贴插入点 `insert_at` 前紧邻单个有效 `@` 边界（`text[..insert_at]` 以 `@` 结尾，且 `@` 之前为行首 / 空白 / `[`，且不在代码围栏内）；
   - 若 `parse_path_like_text(&text)` 返回 `Some(paths)`：
     - 调用编辑器 `paste_path_after_at(paths)`：
       - 第 1 条路径紧接已有 `@` 插入（去掉外层引号，**不在 `@` 与路径间补空格**），末尾补 1 个空格，登记 `TrackedSpanKind::FileMention` 覆盖 `at..at + 1 + path.len()`；
       - 若多行路径，其余每条以 `@<path>` 空格拼接并各自登记 `TrackedSpanKind::FileMention`；
     - 压制补全面板、关闭其他瞬时面板，**不弹 `PastePanel`**，直接返回。
2. **本机存在路径（走既有 `PastePanel` 流程）**：
   - `parse_path_text(&text)` + `candidates_from_paths(&paths)` 命中时：
     - `paste_stage` / `paste_open` 写入占位裸路径文本时，为每条路径的精确字节区间登记 `TrackedSpanKind::PastedPath`；
     - 用户选 `PasteAction::Path`：保留占位文本及其 `TrackedSpanKind::PastedPath` 区间（全段高亮）；
     - 用户选 `PasteAction::Reference`：`rewrite_at` 改写为 `@[refer-*](...)` 后，为每个引用区间登记 `TrackedSpanKind::Reference(kind)`；
     - 用户按 `Esc` 取消：`restore_staged` / 撤销快照自动回滚文本与 `spans`。
3. **跨系统 / 远程 / 本机不存在的纯路径形态粘贴**：
   - 当本机存在性校验未命中，但 `parse_path_like_text(&text)` 命中 `Some(paths)`：
     - 调用编辑器 `paste_path_like(paths)`（对齐 `paste_insertion` 空格补齐规则，单步撤销），为每条路径精确字节区间登记 `TrackedSpanKind::PastedPath`，不弹本地引用面板。
4. **其余粘贴**：原样走长文本折叠粘贴或普通缩进文本粘贴逻辑。

### 4.5 增强词法兜底扫描器（`src/app/markdown.rs` + `src/ui/markdown.rs`）

对于**纯手打**的 `@...` 或从数据库/历史重新载入（无内存 `TrackedSpans`）的文本，将 `file_mention_end` 与 `mention_token_ranges` 统一收口到 `src/app/markdown.rs` 的单一扫描函数 `file_mention_len(text: &str, at: usize) -> Option<usize>`：

- **前边界**：`at == 0` 或前一个字符为 `ch.is_whitespace() || ch == '['`（保持与 `ui::markdown` 一致）；
- **正文扫描规则**：
  1. 允许 `is_mention_query_char(ch)`；
  2. **允许 Windows 盘符冒号 `:`**：当 `end == at + 2`（即 `@` 后紧跟单个 ASCII 字母）且后续紧邻 `:\` 或 `:/` 时，允许吞入 `:`；
  3. **允许行号冒号 `:digits` / `:digits-digits`**：当已读到非空路径体，遇到 `:` 且后续紧跟 ASCII 数字（可选 `-数字`）时，允许吞入整段行号；
  4. **允许路径内二次 `@`**：如 `@node_modules/@types/node/index.d.ts`、`@assets/icon@2x.png`（前一个字符为 `/`、`\` 或字母数字时允许 `@`）；
  5. **允许平衡括号 `(...)` / `[...]`**：遇到 `(` 或 `[` 时记录嵌套深度 +1 并继续扫描；遇到 `)` 或 `]` 时仅在对应深度 > 0 时吞入并深度 -1（遇到未配对的 `)`/`]` 如 `(@src/main.rs)` 立即停止，不吞外层括号！）；
  6. 仍遇空白、中文标点、未配对括号及句子标点（`,` `;` `!` `?`）停止；末尾单独句点 `.` 不吞（仅当不在扩展名内时保持与现有测试一致，或保持 `is_mention_query_char` 对 `.` 的现有行为以免破坏既有单测）。
- **同步修复 `@[refer-*]` 未转义回退**：
  - `src/app/prompt/mention.rs`、`src/app/state/lx/mention.rs`、`src/app/state/lx/mention/external.rs` 中所有拼装 `@[refer-*](...)` 的位置统一使用 `encode_path`，防止路径中的 `)` 提前闭合高亮。

### 4.6 渲染层接管与优先级（`Prompt` 与 `Lx`）

在 `src/ui/markdown.rs` 新增映射函数：

```rust
/// 将追踪高亮区间种类映射为编辑器渲染 TokenKind。
pub fn tracked_span_token_kind(kind: markdown::TrackedSpanKind) -> TokenKind {
    match kind {
        markdown::TrackedSpanKind::FileMention | markdown::TrackedSpanKind::PastedPath => {
            TokenKind::FileMention
        }
        markdown::TrackedSpanKind::Reference(refer) => refer_token(refer),
    }
}
```

在 `src/ui/right_panel/prompt/mod.rs::paint_row` 与 `src/ui/main_content/lx/input.rs::paint_line` 中，非折叠芯片（`SegmentKind::Plain`）分支的高亮查找逻辑统一为：

```rust
let raw_pos = proj.display_to_raw(disp_pos);
let raw_line = raw_line_starts
    .partition_point(|&start| start <= raw_pos)
    .saturating_sub(1);
let line_start = raw_line_starts.get(raw_line).copied().unwrap_or(0);
let rel_raw = raw_pos.saturating_sub(line_start);
let lex_token = tokens
    .get(raw_line)
    .and_then(|line_tokens| {
        line_tokens
            .iter()
            .find(|token| token.range.contains(&rel_raw))
    });
let style = if matches!(
    lex_token.map(|t| t.kind),
    Some(TokenKind::CodeFence | TokenKind::CodeBlock | TokenKind::InlineCode)
) {
    // 代码块与行内反引号保护区优先级高于追踪区间，避免用户后续包进代码围栏后样式错乱。
    token_style(lex_token.unwrap().kind) // 实际实现使用 if let Some(t) = lex_token，严禁 unwrap()
} else if let Some(span) = tracked_spans.span_at(raw_pos) {
    token_style(crate::ui::markdown::tracked_span_token_kind(span.kind))
} else {
    lex_token.map_or_else(style::text, |token| token_style(token.kind))
};
```

> 注意：生产代码中严格禁止 `unwrap()`，上述伪代码落地时使用 `if let Some(token) = lex_token && matches!(...)` 安全写法。

### 4.7 边界与不变量检查表

- **标题行 `# ...` 与引用行 `> ...` 内使用 `@` / 粘贴路径**：由于 `tracked_spans.span_at(raw_pos)` 优先级高于普通 `Heading`/`Quote` token，即使在标题或引用行中粘贴/提及路径，依然可以完整高亮。
- **多行软折行与中文宽字符**：`TrackedSpan.range` 与 `raw_pos = proj.display_to_raw(disp_pos)` 均为原文 UTF-8 字节偏移，软折行跨 2~N 行或前后存在中文/emoji 时，高亮在每一续行上无缝衔接。
- **Shell 模式 / Plain 模式**：`Lx::shell_mode()` 下绘制传 `&TrackedSpans::default()`，且粘贴直接走原字面量逻辑，不误染 Shell 脚本。
- **`/cd` 二级面板打开期间**：粘贴路径仍按原规则只做字面量插入（`skip_path_paste = true`），不弹出参照面板也不强加高亮。
- **折叠粘贴芯片共存**：`SegmentKind::Chip` 分支早于 `TrackedSpans` 判断；折叠粘贴芯片展开/折叠时，`proj.display_to_raw` 仍把芯片之外的 Plain 字符精确映射回原文偏移，两者互不干扰。

---

## 5. 需求二详细设计：`Todo` 面板跨日时间自动更新判断

### 5.1 根因确认

1. `TodoPanel::new()`（`src/app/state/todo.rs:216-242`）仅在进程启动时调一次 `today_date()` 并同时写入 `today_date` 与 `selected_date`。
2. `TodoPanel::set_today_date()`（`src/app/state/todo/schedule.rs:40-51`）已具备「更新 `today_date`、清空 `dismissed_rollovers`、若停在旧今日则同步 `select_date(today)`」的完整能力，但在生产代码中**零调用点**。
3. 主事件循环空闲等待上限为 `IDLE_WAIT = 3600s`（`src/event/mod.rs:60`），且 macOS 系统休眠期间 `std::time::Instant` 会暂停计时；若不把零点唤醒与有界周期封顶纳入 `next_deadline`，挂机过夜在无用户交互时可能迟迟不刷新。

### 5.2 平台层距本地零点秒数计算（`src/platform/environment.rs`）

遵守「OS 专属代码只允许出现在 `src/platform/`」规范，在 `src/platform/environment.rs` 新增：

```rust
// src/platform/environment.rs

/// 距离下一个本地零点（`00:00:00`）的剩余秒数（范围 `1..=86_400`）。
///
/// Unix 下走 `localtime_r` 按本机时区计算；非 Unix 或系统调用失败时退回 UTC 零点。
pub fn seconds_until_next_local_midnight() -> u64 {
    #[cfg(unix)]
    {
        if let Some(secs) = unix::seconds_until_next_local_midnight() {
            return secs;
        }
    }
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let elapsed = now_secs % 86_400;
    86_400 - elapsed
}

/// 纯函数：根据本地 `HH:MM:SS` 计算距次日零点的剩余秒数（闰秒 `sec == 60` 安全钳制）。
pub(crate) fn seconds_until_midnight_from_hms(hour: i32, min: i32, sec: i32) -> u64 {
    let h = hour.clamp(0, 23) as u64;
    let m = min.clamp(0, 59) as u64;
    let s = sec.clamp(0, 59) as u64;
    let elapsed = h * 3_600 + m * 60 + s;
    86_400 - elapsed
}
```

Unix 实现复用同一套 `localtime_r` 逻辑：

```rust
// src/platform/environment.rs (mod unix)
pub(super) fn seconds_until_next_local_midnight() -> Option<u64> {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let time = libc::time_t::try_from(secs).ok()?;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let res = unsafe { libc::localtime_r(&time, &mut tm) };
    if res.is_null() {
        return None;
    }
    Some(super::seconds_until_midnight_from_hms(
        tm.tm_hour, tm.tm_min, tm.tm_sec,
    ))
}
```

### 5.3 状态层跨日同步与编辑/拖拽保护（`src/app/update/todo.rs`）

新增无 IO 可测入口 `sync_todo_today_date_to(state, today)` 与生产入口 `sync_todo_today_date(state)`：

```rust
// src/app/update/todo.rs

/// 校对 Todo 面板今日日期基准；跨日时按「智能跟随 + 编辑/拖拽保护」策略推进，返回是否变化。
pub fn sync_todo_today_date(state: &mut AppState) -> bool {
    let today = crate::db::todo::today_date();
    sync_todo_today_date_to(state, &today)
}

/// 可注入目标日期的纯状态跨日同步（便于单元测试覆盖跨日/历史日/编辑中/拖拽中）。
pub(crate) fn sync_todo_today_date_to(state: &mut AppState, today: &str) -> bool {
    if today.is_empty() || state.todo.today_date() == today {
        return false;
    }
    // 跨日瞬间若正在行内编辑或拖拽排序：暂缓切换，避免 select_date 丢弃未保存草稿或破坏拖拽索引；
    // 编辑提交/取消或松手后的下一轮事件循环 tick 会立刻完成补同步。
    if state.todo.is_editing() || state.todo_drag.is_some() {
        return false;
    }
    let was_viewing_today = state.todo.is_viewing_today();
    state.todo.set_today_date(today);
    if was_viewing_today {
        // 跟随切换了 selected_date：同步清理指向旧日期行索引的瞬态交互指针。
        state.todo_row_click = None;
        state.todo_hover = None;
        state.todo_scroll_drag = None;
        state.todo_input_drag = false;
    }
    true
}
```

同时在 `apply_todo_list(state, items)` 调用 `state.todo.replace(items)` 之前补充调用 `sync_todo_today_date(state)`，保证数据重载同样对齐当日。

### 5.4 多路径触发与唤醒调度

1. **主循环周期推进（`src/app/update/interaction.rs::tick`）**：
   - 每次 `tick` 执行 `let todo_date_synced = super::todo::sync_todo_today_date(state);` 并并入返回值（驱动 `dirty = true` 重绘）。
2. **空闲唤醒截止时间（`src/app/update/interaction.rs::next_deadline`）**：
   - 定义 `const TODO_CLOCK_POLL_CAP: Duration = Duration::from_secs(60);`；
   - 计算：
     ```rust
     // Todo 跨日零点唤醒：临近零点时精准在 00:00:01 唤醒；同时以 60s 封顶，
     // 兜底 macOS/Linux 系统休眠导致 `Instant` 暂停后醒来未触发 FocusGained 的场景。
     let todo_midnight_secs = crate::platform::seconds_until_next_local_midnight().saturating_add(1);
     let todo_day_rollover = Some(
         Instant::now() + std::time::Duration::from_secs(todo_midnight_secs).min(TODO_CLOCK_POLL_CAP),
     );
     ```
   - 纳入 `next_deadline` 的 `.min()` 数组。当系统日期未变时，`tick` 仅做一次 `localtime_r` 与 10 字节字符串比较并返回 `false`，**零重绘、零 IO**。
3. **窗口重获焦点（`src/app/update/chat/recap.rs::on_terminal_focus_gained`）**：
   - 追加 `changed |= crate::app::update::todo::sync_todo_today_date(state);`，笔记本合盖过夜次日点回终端瞬间立刻刷新，零延迟。
4. **切入 Todo Tab（`src/app/update/right_panel.rs::select_right_tab`）**：
   - 在 `tab == RightTab::Todo` 时（含已在 Todo Tab 但重新点击聚焦的场景）同步调用 `changed |= super::todo::sync_todo_today_date(state);`。

### 5.5 跨日边界场景矩阵

| 场景 | 跨日前状态 | 跨日后预期结果 |
|---|---|---|
| 挂机过夜停留在昨天 | `selected == today == D1`，D1 有 2 条未完成 | `today = D2`，`selected = D2`，顶部显示 `D2`，周条 `•` 移至 `D2`，弹出 `! 2 past unfinished [move to today]` |
| 挂机前停在历史某天 | `today == D1`，`selected == D0`（3 天前） | `today = D2`，`selected` 保持 `D0` 不被切走；周条 `•` 与跨周高亮正确反映 `D2` |
| 零点正在行内编辑 Todo | `todo.is_editing() == true` | 零点不打断、不丢字；回车提交或 `Esc` 取消后，下一帧 `tick` 立即完成跨日更新 |
| 零点正在拖拽 Todo 排序 | `todo_drag.is_some()` | 零点不打断拖拽；松手结束拖拽后，下一帧 `tick` 立即完成跨日更新 |
| 电脑休眠过夜次日唤醒 | 系统时钟跨过 00:00 | 焦点切回瞬间由 `FocusGained` 触发立即更新；即便未失焦也会在 ≤60s 内唤醒更新 |
| 跨周日→周一 / 跨月 / 跨年 | 周日停在 `today` | `week_dates` 自动滚动到新一周，顶部 `yyyy/mm/dd` 与 `< DD-DD >` 同步更新 |

---

## 6. 需求三详细设计：左侧 `Agents` 新建弹窗模糊匹配

### 6.1 模块拆分与父目录噪声问题

- **模块迁移**：将 `NewAgentDialog` 从 `src/app/overlay/mod.rs`（915 行）拆入独立模块 `src/app/overlay/new_agent.rs`，并在 `src/app/overlay/mod.rs` 保留 `pub use new_agent::NewAgentDialog;`，与同目录 `bind_session.rs`、`bind_worktree.rs`、`move_todo.rs`、`new_workspace.rs`、`remote_connect.rs` 完全对齐。
- **开发态绝对路径噪声陷阱**：`src/detect/mod.rs:91-97` 中，当 PATH 未安装 `lx` 时内置兜底 `command` 为 `format!("{} chat", shell_quote_path(&exe))`（如 `'/Users/yonah/projects/agent/lx-tui/target/debug/lx-tui' chat`）。若直接对完整 `command` 跑子序列模糊匹配，输入 `oc`（命中 `projects`）或 `ag`（命中 `agent`）会误匹配 `lx`。

### 6.2 候选目标提取与分层模糊打分实现（`src/app/overlay/new_agent.rs`）

```rust
// src/app/overlay/new_agent.rs
use std::path::Path;

use crate::detect::InstalledAgent;

use super::TextInput;

/// 左侧栏 Agents「New agent」单选模态弹窗状态。
#[derive(Debug)]
pub struct NewAgentDialog {
    pub workspace: usize,
    pub agents: Vec<InstalledAgent>,
    /// 搜索输入；空串显示全部候选。
    pub query: TextInput,
    /// 当前高亮行（`filtered_indices` 中的下标）；空列表时为 0 且不指向任何条目。
    pub selected: usize,
    /// 滚轮/滚动条滚动后的显式窗口起点；键盘移动、点选或改搜索词后清空。
    pub viewport: Option<usize>,
}

impl NewAgentDialog {
    /// 搜索命中的候选下标：对稳定名称、启动别名及可执行文件名做模糊打分，
    /// 按得分降序排列，同分保持原安装顺序；空查询保持原始顺序。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.text().trim().to_lowercase();
        if query.is_empty() {
            return (0..self.agents.len()).collect();
        }
        let mut scored: Vec<(usize, u32)> = self
            .agents
            .iter()
            .enumerate()
            .filter_map(|(index, agent)| {
                agent_match_score(agent, &query).map(|score| (index, score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored.into_iter().map(|(index, _)| index).collect()
    }
}

/// 从启动命令中提取用于模糊匹配的命令名（剥离引号、参数与父目录路径）。
///
/// 例如：`'/Users/yonah/projects/agent/lx-tui/target/debug/lx-tui' chat` → `lx-tui`；
/// `opencode2` → `opencode2`。
fn command_match_target(command: &str) -> &str {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return "";
    }
    let first = if let Some(rest) = trimmed.strip_prefix('\'') {
        rest.split('\'').next().unwrap_or(rest)
    } else if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest)
    } else {
        trimmed.split_whitespace().next().unwrap_or(trimmed)
    };
    Path::new(first)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(first)
}

/// 计算单个已安装 Agent 相对小写查询词的最高模糊得分；未命中返回 None。
fn agent_match_score(agent: &InstalledAgent, query: &str) -> Option<u32> {
    let mut best: Option<u32> = None;
    let names = crate::detect::launch_names(agent.kind);
    for (idx, name) in names.iter().enumerate() {
        let lower = name.to_lowercase();
        if let Some(score) = fuzzy_field_score(&lower, query) {
            // 主名称（index 0）在完全同分时略优于次级别名（+1 tie-breaker）。
            let adjusted = if idx == 0 {
                score.saturating_add(1)
            } else {
                score
            };
            best = Some(best.map_or(adjusted, |cur| cur.max(adjusted)));
        }
    }
    let cmd = command_match_target(&agent.command).to_lowercase();
    if !cmd.is_empty()
        && let Some(score) = fuzzy_field_score(&cmd, query)
    {
        let adjusted = score.saturating_add(1);
        best = Some(best.map_or(adjusted, |cur| cur.max(adjusted)));
    }
    best
}

/// 单个小写目标串的分层模糊打分：精确 > 前缀 > 连续子串 > 有序子序列（紧密度 + 词边界加权）。
fn fuzzy_field_score(target: &str, query: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(100);
    }
    if target == query {
        return Some(5_000);
    }
    if target.starts_with(query) {
        let tail_penalty = u32::try_from(target.len().saturating_sub(query.len()))
            .unwrap_or(u32::MAX)
            .min(500);
        return Some(4_000 - tail_penalty);
    }
    if let Some(pos) = target.find(query) {
        let pos_penalty = u32::try_from(pos).unwrap_or(u32::MAX).min(500);
        return Some(3_000 - pos_penalty);
    }
    let (span, boundary_hits) = subsequence_metrics(target, query)?;
    let span_penalty = u32::try_from(span).unwrap_or(u32::MAX).saturating_mul(10);
    let boundary_bonus = u32::try_from(boundary_hits)
        .unwrap_or(u32::MAX)
        .saturating_mul(40);
    Some(
        2_000_u32
            .saturating_add(boundary_bonus)
            .saturating_sub(span_penalty)
            .max(100),
    )
}

/// 有序子序列匹配：返回 `(匹配字符跨度 span, 命中词边界次数)`；不匹配返回 None。
///
/// 词边界定义为首字符或紧跟 `-` / `_` 之后的字符（例如 `open-code` 的 `o`/`c`、`lx-tui` 的 `l`/`t`）。
fn subsequence_metrics(target: &str, query: &str) -> Option<(usize, usize)> {
    let mut query_chars = query.chars();
    let mut current = query_chars.next()?;
    let mut start = None;
    let mut end = 0usize;
    let mut boundary_hits = 0usize;
    let mut prev: Option<char> = None;

    for (pos, ch) in target.chars().enumerate() {
        if ch == current {
            if start.is_none() {
                start = Some(pos);
            }
            if prev.is_none_or(|p| p == '-' || p == '_') {
                boundary_hits += 1;
            }
            end = pos;
            match query_chars.next() {
                Some(next) => current = next,
                None => return Some((end - start.unwrap_or(end) + 1, boundary_hits)),
            }
        }
        prev = Some(ch);
    }
    None
}
```

### 6.3 排序与 UI 交互说明

- **选区与视口行为不变**：每次 `dialog.query` 文本改变时，现有 `apply_new_agent_key` 已调用 `dialog.normalize_selection()` 将 `selected = 0`、`viewport = None`，因此模糊排序后的最高分候选自动成为当前高亮项，直接按 `Enter` 即可启动。
- **UI 渲染不变**：`src/ui/overlay/new_agent.rs` 通过 `dialog.filtered_indices()` 读取下标并渲染整行高亮，与 `/model`、`/`、`@` 面板视觉完全一致。

---

## 7. 测试策略与验证计划

严格遵守「修复 bug 必须先补复现测试，再改代码」与「测试严格跟随被测模块拆分」规范：

1. **需求一单元测试**：
   - `src/app/markdown/spans/tests.rs`（新建）：覆盖 `insert` 去重叠、`apply_edit` 全部 6 种位置分支（前置平移、后置不动、尾端非空白延伸、尾端空白不吞正文、内部增删伸缩、删除开头 `@`/插入换行自动解除）、`deletion_range` 尾随空格整块删除 vs 内部单字符退格、`span_at` 二分查找；
   - `src/platform/paste_path/tests.rs`：覆盖 `parse_path_like_text` 对 Windows 盘符（含空格与引号）、UNC、`~/`、Unix 多段绝对路径、`file://` 的识别，以及对 `/model`、`/cd`、`//comment`、普通句子的拒绝；
   - `src/app/markdown/tests.rs` & `src/ui/markdown/tests.rs`：覆盖增强词法对 `@C:\Users\Lenovo\Desktop\eol`、`@src/app/(auth)/login.tsx`、`@pages/[id].tsx`、`@src/main.rs:42`、`@node_modules/@types/node/index.d.ts`、`(@src/main.rs)` 不吞外括号的扫描；
   - `src/ui/right_panel/prompt/tests/` & `src/ui/main_content/lx/tests/`：复现并验证 `@CLenovo\Desktop\eol config`、`@` 后粘贴 `"C:\Users\Lenovo\Desktop\eol config"`、`PasteAction::Path` 裸路径、跨机路径粘贴在单行与多行软折行下**全段高亮**（尾部 `config` 同样带 `markdown_file_mention()` 样式），以及 Undo/Redo 后高亮不丢失、尾随空格 `Backspace` 一次删净、Shell 模式不高亮。
2. **需求二单元测试**：
   - `src/platform/environment/tests.rs`（或既有测试模块）：覆盖 `seconds_until_midnight_from_hms` 的 `00:00:00`、`23:59:59`、`12:30:00`、闰秒 `23:59:60` 边界；
   - `src/app/update/todo/tests.rs`（或新建子场景测试文件控制单文件 < 1000 行）：覆盖 `sync_todo_today_date_to` 的 5 大场景（旧今日自动跟随 + 清瞬态指针 + 弹出顺延横幅、历史日不切走只更新 `today_date`、编辑中暂缓与提交后补同步、拖拽中暂缓与松手后补同步、同日调用返回 `false`），以及 `next_deadline` 返回非空且 `<= 60s`。
3. **需求三单元测试**：
   - `src/app/overlay/new_agent/tests.rs`（新建）：覆盖空查询保原序、精确/前缀/子串/子序列分层排序（`oc` → `opencode`、`cld` → `claude`、`cx` → `codex`、`ag`/`ant` → `agy`、`lt` → `lx`、`c` → `codex`/`claude` 优先于 `opencode`）、开发态绝对路径 `'/Users/yonah/projects/agent/lx-tui/target/debug/lx-tui' chat` 不被 `oc`/`ag`/`cd` 误匹配、大小写不敏感与无匹配空结果。
4. **验证命令**：
   - 受影响模块精准单测 → 全量校验：
     ```bash
     cargo fmt --check
     cargo clippy --all-targets -- -D warnings
     cargo test
     ```
   - 交互外观部分留待用户执行 `cargo run` 实机验收。
