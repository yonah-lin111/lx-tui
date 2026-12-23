//! agent 步骤的用户可见文案：lx 聊天历史里**真实工具步骤行**
//! （`ui/main_content/lx/history/tool.rs`）与进程 / 计划卡片共用的图标 / 动词 / 计数标记
//! （同一份常量，多处渲染不得各写一份字符串）。
//!
//! 文案仍集中在 `text` 模块；拆到此子模块只为把 `text.rs` 控制在单文件行数上限内。
//! 本模块只放字符串，行结构与着色由渲染层负责。

/// 步骤图标（全部为单一显示宽度、跨平台可打印字符）。
///
/// 避免 emoji 与东亚宽字符（如 `☰`），防止在部分终端占两列破坏对齐；偏向几何符号。
pub const ICON_READ: &str = "≣";
pub const ICON_WRITE: &str = "+";
pub const ICON_EDIT: &str = "±";
pub const ICON_SEARCH: &str = "∇";
pub const ICON_WEB: &str = "⌘";

/// 直角树体的收口连接符（最后一行）。
pub const MARKER_TREE_LEAF: &str = "└─";
/// 树体中间行的连接符（`│`）：与 [`MARKER_TREE_LEAF`] 的 `└` 同列，连成一条树干。
pub const MARKER_TREE_BAR: &str = "│";
/// 工具卡片树形体（与 prompt list 同一套直角语法）。
///
/// 三条前缀**等宽 5 列**，内容一律从第 5 列起，与文件工具详情行的
/// [`TREE_LEAF`] 的 5 列前缀完全对齐：
///
/// ```text
///   ├─ $ cargo test
///   │  test one ... ok
///   └─ test result: ok
/// ```
///
/// - [`TREE_BRANCH`]：一个**节点**的首行，且后面还有节点（`├─`）；
/// - [`TREE_LEAF`]：最后一个节点的首行，收口（`└─`）；
/// - [`TREE_BAR`]：节点内部的续行（同一段输出的后续行），只画竖线。
///
/// `├` 与 `└` 落在同一列，节点首行因此连成一根主干；续行用 `│` 表示
/// 「还在上一个节点里」。三条前缀等宽，正文永远左对齐。
pub const TREE_BAR: &str = "  │  ";
pub const TREE_BRANCH: &str = "  ├─ ";
pub const TREE_LEAF: &str = "  └─ ";
/// 树体之外的同宽空白前缀：正文仍与树体内容左对齐，但不画连接符。
///
/// 命令卡片用它让「输出正文」继续缩进在参数之下的内容列，而不被 `│` / `└─` 包裹。
pub const TREE_PAD: &str = "     ";
/// 工具合并组内二级子树前缀（外层 5 列 + 内层 3 列 = 等宽 8 列）：
///
/// - `BRANCH_*`：组内非末调用（外层保留 `  │  `）；
/// - `LEAF_*`：组内末调用（外层留白 `     `）；
/// - `*_BRANCH` / `*_LEAF` / `*_BAR` / `*_PAD`：调用内部子节点的首行与续行。
pub const TREE_NESTED_BRANCH_BAR: &str = "  │  │  ";
pub const TREE_NESTED_BRANCH_BRANCH: &str = "  │  ├─ ";
pub const TREE_NESTED_BRANCH_LEAF: &str = "  │  └─ ";
pub const TREE_NESTED_BRANCH_PAD: &str = "  │     ";
pub const TREE_NESTED_LEAF_BAR: &str = "     │  ";
pub const TREE_NESTED_LEAF_BRANCH: &str = "     ├─ ";
pub const TREE_NESTED_LEAF_LEAF: &str = "     └─ ";
pub const TREE_NESTED_LEAF_PAD: &str = "        ";

/// 步骤动词的固定形式（`Read`）。工具行叙述**这次调用本身**，用现在式。
pub const VERB_READ: &str = "Read";

/// edit / write 标题里的增删行计数（紧跟文件名后，分色、颜色不由可变参数覆盖）。
pub const EDIT_DIFF_ADD: &str = "+12";
pub const EDIT_DIFF_DEL: &str = "-4";
pub const WRITE_ADD: &str = "+18";

// ===== 真实工具步骤行的方块标记 / 动词 / 计数标记 =====
//
// `ui/main_content/lx/history/tool.rs` 渲染真实工具调用时**只读**本组常量：动词与计数
// 标记不允许在渲染层再写一份字符串。行首状态标记自 G11 起改由 `history::StepMark`
// 的方块承担，不再使用按工具区分的类型图标。

/// 聊天历史每个 assistant 步骤左侧的状态标记：
/// **工具调用用方块**（`■`/`□`），**正文与思考用圆点**（`●`/`○`），
/// **子 agent 主动汇报用上三角**（`▲`/`△`）。
/// 方块代表「一次真实动作」，圆点代表「一段文字数据」，上三角代表「从子 agent
/// 回到主 agent 的汇报」——汇报不是主 agent 发起的工具调用，所以不复用方块。
///
/// 运行中两帧呼吸，终态静止；呼吸相位每 [`STEP_BREATH_TICKS`] 个 loading 帧翻转一次
/// （loading 帧 100ms → 约 400ms 一相，是“呼吸”而非闪烁）。
pub const STEP_MARK_FILLED: char = '■';
pub const STEP_MARK_HOLLOW: char = '□';
pub const STEP_MARK_DOT_FILLED: char = '●';
pub const STEP_MARK_DOT_HOLLOW: char = '○';
pub const STEP_MARK_TRIANGLE_FILLED: char = '▲';
pub const STEP_MARK_TRIANGLE_HOLLOW: char = '△';
pub const STEP_MARK_DIAMOND_FILLED: char = '◆';
pub const STEP_MARK_DIAMOND_HOLLOW: char = '◇';
pub const STEP_BREATH_TICKS: usize = 4;

/// 真实工具步骤行的固定动词（设计 §10：`Read` / `Search` / `Edit` / `Write`）。
///
/// 历史行叙述**这次调用本身**，故用现在式；`read` 与 [`VERB_READ`] 同形，直接复用，
/// 不另写一份字符串。
pub const VERB_TOOL_READ: &str = VERB_READ;
pub const VERB_TOOL_SEARCH: &str = "Search";
pub const VERB_TOOL_GLOB: &str = "Glob";
pub const VERB_TOOL_EDIT: &str = "Edit";
pub const VERB_TOOL_WRITE: &str = "Write";
/// `web_search` 卡片动词。
pub const VERB_TOOL_WEB_SEARCH: &str = "Web search";
/// MCP 工具卡片与合并组头动词：身份卡不再把 `server · tool` 当动词。
pub const VERB_MCP: &str = "MCP";

/// 工具行 diff 计数的前缀（绿 `+N` / 红 `-N`）。
pub const TOOL_DIFF_ADD_PREFIX: &str = "+";
pub const TOOL_DIFF_REMOVE_PREFIX: &str = "-";

/// 工具输出/搜索结果行内与块尾统一的截断标记（不带省略号）。
pub const INLINE_TRUNCATED: &str = "[truncated]";

/// `search` 截断提示（旧常量保留给非工具卡片或测试引用）。
pub const SEARCH_TRUNCATED: &str = "results truncated";

/// `web_search` 运行中的标题状态（多条查询时前面再拼 `N queries`）。
pub const WEB_SEARCHING: &str = "Searching…";

/// 联网搜索的查询条数：`2 queries` / `1 query`。
pub fn queries_label(count: usize) -> String {
    if count == 1 {
        "1 query".to_string()
    } else {
        format!("{count} queries")
    }
}

/// 联网搜索请求的结果条数：`8 results` / `1 result`。
pub fn results_count_label(count: usize) -> String {
    if count == 1 {
        "1 result".to_string()
    } else {
        format!("{count} results")
    }
}

/// `edit` 部分成功的尾部标记：本次补丁里有 hunk 应用后内容与原文相同（无实际变更）。
pub const TOOL_PARTIAL: &str = "partial";

/// `search` 命中数后缀（单复数分开，避免 `1 matches` 这类错句）。
pub const TOOL_MATCH_ONE: &str = "match";
pub const TOOL_MATCH_MANY: &str = "matches";

/// `read` 结果种类（只来自结果体，不按路径猜）：`file` / `folder` / `image`。
pub const READ_KIND_FILE: &str = "file";
pub const READ_KIND_DIR: &str = "folder";
pub const READ_KIND_IMAGE: &str = "image";

/// 用户消息下方引用树分支的类型前缀（冒号后跟引用名）。
/// 用户消息下方附件引用树前缀（`@` 提及统一带 `@<Tab>: `，剪贴板粘贴图片保持 `Image: `）。
pub const USER_REF_FILE_PREFIX: &str = "@File: ";
pub const USER_REF_FOLDER_PREFIX: &str = "@Folder: ";
pub const USER_REF_IMAGE_PREFIX: &str = "Image: ";
pub const USER_REF_AT_IMAGE_PREFIX: &str = "@Image: ";
pub const USER_REF_SKILL_PREFIX: &str = "@Skills: ";
pub const USER_REF_MCP_PREFIX: &str = "@MCP: ";
pub const USER_REF_SUBAGENT_PREFIX: &str = "@Subagents: ";
pub const USER_REF_EXTERNAL_PREFIX: &str = "@External: ";
pub const USER_REF_REMOTE_PREFIX: &str = "@Remote: ";

/// 助手消息下方生成图片的预览类型前缀（冒号后跟带下划线的预览图文件名）。
pub const ASSISTANT_REF_IMAGE_PREVIEW_PREFIX: &str = "Image (preview): ";
/// 助手生成图片右侧的原图下载按钮文案。
pub const ASSISTANT_IMAGE_DOWNLOAD_ORIGINAL: &str = "[Download original]";
pub const ASSISTANT_IMAGE_DOWNLOADING: &str = "[downloading...]";
pub const ASSISTANT_IMAGE_DOWNLOADED: &str = "[✓ Downloaded]";

/// 目录读取的条目数：`12 files` / `1 file`。
pub fn read_dir_count(count: usize) -> String {
    let suffix = if count == 1 { "file" } else { "files" };
    format!("{count} {suffix}")
}

/// 结果/输出在执行或存储阶段已被限制：只能说明"不全"，不编造省略行数。
pub const OUTPUT_LIMITED: &str = "output limited";

/// `search` 的搜索模式：加引号，便于与路径区分（`"测试"`）。
pub fn pattern_label(pattern: &str) -> String {
    format!("\"{pattern}\"")
}

/// `search` 的搜索范围连接词（`"pat" in path` 里的 `in`）。
///
/// 渲染层把它作为**独立的一段**（dim）放在 pattern 与 path 之间，窄宽度时整段让位
/// （review P2-7：三段的着色粒度与 codex 一致）。不要把它拼进 pattern 或 path ——
/// 拼成一段后只能对整串做中间省略，窄宽度会把 pattern 切碎。
pub const IN_SCOPE_SEP: &str = "in ";

/// 命中 / 条目数：`3 matches`、`1 match`。
pub fn matches_label(count: usize) -> String {
    let suffix = if count == 1 {
        TOOL_MATCH_ONE
    } else {
        TOOL_MATCH_MANY
    };
    format!("{count} {suffix}")
}

/// 合并工具组头：`3 calls` / `1 call`。
pub fn group_calls_label(count: usize) -> String {
    let suffix = if count == 1 { "call" } else { "calls" };
    format!("{count} {suffix}")
}

/// 快照工具组头：`3 updates` / `1 update`。
pub fn group_updates_label(count: usize) -> String {
    let suffix = if count == 1 { "update" } else { "updates" };
    format!("{count} {suffix}")
}

/// 合并组头失败调用计数：`2 failed`。
pub fn group_failed_label(count: usize) -> String {
    format!("{count} {}", crate::ui::text::LX_CHAT_TOOL_FAILED)
}

/// 合并组头中断调用计数：`1 interrupted`。
pub fn group_interrupted_label(count: usize) -> String {
    format!("{count} {}", crate::ui::text::LX_CHAT_TOOL_INTERRUPTED)
}

/// 合并组头运行中调用计数：`1 running`。
pub fn group_running_label(count: usize) -> String {
    format!("{count} {}", crate::ui::text::LX_CHAT_TOOL_RUNNING)
}

/// 合并组头取消调用计数：`2 cancelled`。
pub fn group_cancelled_label(count: usize) -> String {
    format!("{count} cancelled")
}

// ===== 工具折叠摘要（Claude Code 风格单行摘要）=====
//
// `ui/main_content/lx/history/tool_summary.rs` 用它拼装单行英文摘要：
// 分句在 `tool_summary` 聚合层按固定语义顺序拼接，这里只负责每个分句的时态与单复数。

/// 折叠态摘要行的行首指示符（与 `● ` / `■ ` 同宽 2 列，点击该行文字区域展开，绘制时压暗）。
pub const SUMMARY_COLLAPSED_PREFIX: &str = "» ";
/// 展开态摘要行的行首指示符（与 `» ` 镜像配对、与 `● ` / `■ ` 同宽 2 列，点击该行文字区域收起，绘制时压暗）。
pub const SUMMARY_EXPANDED_PREFIX: &str = "« ";
/// 摘要语义段之间的连接符（思考 / 探索 / 命令 / 外部工具）。
pub const SUMMARY_SECTION_SEP: &str = " · ";
/// 摘要同段子项之间的连接符（如 `3 files, 2 searches`）。
pub const SUMMARY_CLAUSE_SEP: &str = ", ";
/// 运行中摘要句尾的省略号（U+2026）。
pub const SUMMARY_ELLIPSIS: &str = "…";

/// 思考分句：进行中 `thinking`；已完成 `thought for 1.2s`；无时间戳 `thought`。
pub fn summary_thought_label(running: bool, duration_ms: i64) -> String {
    if running {
        return "thinking".to_string();
    }
    if duration_ms > 0 {
        return format!("thought for {}", super::format_duration(duration_ms));
    }
    "thought".to_string()
}

/// 读取分句：`reading 2 files` / `read 2 files`。
pub fn summary_read_label(count: usize, running: bool) -> String {
    let suffix = if count == 1 { "file" } else { "files" };
    let verb = if running { "reading" } else { "read" };
    format!("{verb} {count} {suffix}")
}

/// 搜索分句：`searching 2 patterns` / `searched 2 patterns`。
pub fn summary_search_label(count: usize, running: bool) -> String {
    let suffix = if count == 1 { "pattern" } else { "patterns" };
    let verb = if running { "searching" } else { "searched" };
    format!("{verb} {count} {suffix}")
}

/// 联网搜索分句：`searching the web (2)` / `searched the web (2)`。
pub fn summary_web_search_label(count: usize, running: bool) -> String {
    let verb = if running {
        "searching the web"
    } else {
        "searched the web"
    };
    if count == 1 {
        verb.to_string()
    } else {
        format!("{verb} ({count})")
    }
}

/// 合并只读探索语义段（`read` / `search` / `web_search` / `curr_time`）：
/// - 单一探索类别且正在运行：使用精准进行时（`reading 2 files` / `searching 1 pattern` / `searching the web` / `checking time`）；
/// - 多类并存或全部完成：统一归组为 `exploring ...` / `explored ...`（如 `explored 3 files, 2 searches`）。
#[allow(clippy::too_many_arguments)]
pub fn summary_explore_label(
    read_count: usize,
    read_running: bool,
    search_count: usize,
    search_running: bool,
    web_search_count: usize,
    web_search_running: bool,
    curr_time_count: usize,
    curr_time_running: bool,
) -> Option<String> {
    let kinds = usize::from(read_count > 0)
        + usize::from(search_count > 0)
        + usize::from(web_search_count > 0)
        + usize::from(curr_time_count > 0);
    if kinds == 0 {
        return None;
    }
    let any_running = read_running || search_running || web_search_running || curr_time_running;
    if kinds == 1 && any_running {
        if read_count > 0 {
            return Some(summary_read_label(read_count, true));
        }
        if search_count > 0 {
            return Some(summary_search_label(search_count, true));
        }
        if web_search_count > 0 {
            return Some(summary_web_search_label(web_search_count, true));
        }
        return Some(summary_curr_time_label(curr_time_count, true));
    }

    let mut items = Vec::with_capacity(kinds);
    if read_count > 0 {
        let unit = if read_count == 1 { "file" } else { "files" };
        items.push(format!("{read_count} {unit}"));
    }
    if search_count > 0 {
        let unit = if search_count == 1 {
            "search"
        } else {
            "searches"
        };
        items.push(format!("{search_count} {unit}"));
    }
    if web_search_count > 0 {
        let unit = if web_search_count == 1 {
            "web search"
        } else {
            "web searches"
        };
        items.push(format!("{web_search_count} {unit}"));
    }
    if curr_time_count > 0 {
        if curr_time_count == 1 {
            items.push("time".to_string());
        } else {
            items.push(format!("{curr_time_count} time checks"));
        }
    }
    let verb = if any_running { "exploring" } else { "explored" };
    Some(format!("{verb} {}", items.join(SUMMARY_CLAUSE_SEP)))
}

/// 命令分句：`running 2 commands` / `ran 2 commands`。
pub fn summary_shell_label(count: usize, running: bool) -> String {
    let suffix = if count == 1 { "command" } else { "commands" };
    let verb = if running { "running" } else { "ran" };
    format!("{verb} {count} {suffix}")
}

/// MCP 分句（按 server 聚合）：`calling codegraph (2)` / `called codegraph`。
pub fn summary_mcp_label(server: &str, count: usize, running: bool) -> String {
    let verb = if running { "calling" } else { "called" };
    if count == 1 {
        format!("{verb} {server}")
    } else {
        format!("{verb} {server} ({count})")
    }
}

/// `curr_time` 分句：`checking time (2)` / `checked time (2)`。
pub fn summary_curr_time_label(count: usize, running: bool) -> String {
    let verb = if running {
        "checking time"
    } else {
        "checked time"
    };
    if count == 1 {
        verb.to_string()
    } else {
        format!("{verb} ({count})")
    }
}

/// 未知工具分句（按工具名聚合）：`calling my_tool (2)` / `called my_tool`。
pub fn summary_tool_label(name: &str, count: usize, running: bool) -> String {
    let verb = if running { "calling" } else { "called" };
    if count == 1 {
        format!("{verb} {name}")
    } else {
        format!("{verb} {name} ({count})")
    }
}

/// 把一句话的首个 ASCII 字母大写，其余字符原样保留。
///
/// 摘要分句按固定顺序拼接后，只有整句首字母需要大写
/// （`called mcp, ran 1 shell command` → `Called mcp, ran 1 shell command`）。
pub fn capitalize_ascii_sentence(text: &str) -> String {
    let Some((index, ch)) = text.char_indices().find(|(_, ch)| ch.is_ascii_alphabetic()) else {
        return text.to_string();
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..index]);
    out.push(ch.to_ascii_uppercase());
    out.push_str(&text[index + ch.len_utf8()..]);
    out
}

/// 新增行数：`+12`。
pub fn added_label(count: usize) -> String {
    format!("{TOOL_DIFF_ADD_PREFIX}{count}")
}

/// 删除行数：`-4`。
pub fn removed_label(count: usize) -> String {
    format!("{TOOL_DIFF_REMOVE_PREFIX}{count}")
}

/// markdown 渲染器识别的代码块语言标记（代码块头部 `language: xxx` 的取值）。
pub const MD_LANG: &str = "rust";

/// 一份覆盖全部 markdown 格式的样例文档（供渲染器测试与 `md` 相关用例共用）。
///
/// 用真实 markdown 源码写出，渲染器负责把标记“吃掉”并按主流 coding agent
/// 的做法重排（含代码块的轻量语法高亮）。
pub const MD_SAMPLE: &str = "\
# Heading 1
## Heading 2
### Heading 3
#### Heading 4
##### Heading 5
###### Heading 6
**bold** *italic* ***both*** ~~strike~~ `code`
- bullet one
  - nested bullet
1. ordered one
- [x] done task
- [ ] open task
> quoted line one
```rust
// compute the greeting
fn main() {
    let name: String = \"world\".to_string();
    println!(\"hello, {name} {42}\");
}
```
    indented code
| Left | Center | Right |
|:-----|:------:|------:|
| a    | b      | c     |
---
[OpenAI](https://openai.com) <https://example.com>
![logo](https://example.com/logo.png)
";

/// lx 页 `Native Agent` 标签渐变的**去重色序列**（218 粉 → 182 淡紫 → 153 浅蓝 → 117 天蓝）。
///
/// 输入框上方 loading 的扫描高亮按这 4 档循环换色（`style::chat_loading_scan`），
/// 保证「loading 的色 = Native 入口标签的色」，不引入第二套品牌色。
pub fn native_label_cycle() -> &'static [u8] {
    &[218, 182, 153, 117]
}

// ===== 进程 / 计划卡片文案（`history/tool/command.rs` 与 `plan.rs` 共用）=====

use crate::app::state::{InteractionAction, ProcessStateView};

/// `exec_command` 卡片动词。
pub const VERB_EXEC_COMMAND: &str = "Run command";
/// `write_stdin` 卡片动词（按动作区分）。
pub const VERB_READ_OUTPUT: &str = "Read command output";
pub const VERB_SEND_INPUT: &str = "Send input";
pub const VERB_STOP_COMMAND: &str = "Stop command";
/// `update_plan` 卡片动词。
pub const VERB_UPDATE_PLAN: &str = "Plan";
/// `change_directory` 工具卡片动词与详情标签。
pub const VERB_CHANGE_DIR: &str = "Change directory";
pub const CWD_TOOL_FROM_LABEL: &str = "from:";
pub const CWD_TOOL_TO_LABEL: &str = "to:";
pub const CWD_TOOL_REASON_LABEL: &str = "reason:";
pub const CWD_TOOL_UNCHANGED: &str = "already in directory";
/// `enter_plan` / `request_build` 系统工具卡片动词与详情标签。
pub const VERB_ENTER_PLAN: &str = "Enter plan";
pub const VERB_REQUEST_BUILD: &str = "Request build";
pub const WORK_MODE_DOCS_LABEL: &str = "docs:";
pub const WORK_MODE_REASON_LABEL: &str = "reason:";
pub const WORK_MODE_READ_ONLY: &str = "read-only";

/// 历史内**行内动作文字**（常态次要色、悬停默认前景，见 `style::chat_action_label`）。
///
/// 文件差异卡片的展开/收起入口：折叠态是树体末尾的常驻一行（有省略时 `… more changes`，
/// 没有省略时 `Show full diff`），展开态同一行变成 `collapse`。点击展开、点正文或
/// 这一行收起；正文保留聊天选区，**拖拽选中不折叠**。
pub const FILE_DIFF_OMITTED: &str = "… more changes";
/// 折叠态没有省略时仍可展开：入口文案换成明确的动作。
pub const FILE_DIFF_SHOW_ALL: &str = "Show full diff";
/// 折叠态被省略的行数：`… 421 more lines` / `… 1 more line`。
///
/// 取代原先的 `… more changes`：用户要求「把折叠文案换成剩余行数」——数字直接
/// 回答「点开还能看到多少」，比一句没有量的提示有用。
pub fn file_diff_more_lines(count: usize) -> String {
    let suffix = if count == 1 { "line" } else { "lines" };
    format!("… {count} more {suffix}")
}

/// 展开态树体末尾的收起入口。
pub const FILE_DIFF_COLLAPSE: &str = "collapse";

/// 运行中命令卡片末行的**整卡点击引导**：点击打开后台任务面板看完整实时输出。
///
/// 这是「点整张卡」的提示，不是一行按钮；终态卡片不画这一行，改画省略行数。
pub const TASK_OPEN_GUIDE: &str = "open task panel · live output";

/// 前台运行中命令卡片末行引导：除打开任务面板外，附带 `Ctrl+B` 转后台快捷键说明。
pub const TASK_OPEN_AND_BACKGROUND_GUIDE: &str =
    "open task panel · live output · ctrl+b background";

/// 按是否支持 `Ctrl+B` 转入后台选取运行中命令卡片的引导文案。
pub const fn running_task_guide(can_background: bool) -> &'static str {
    if can_background {
        TASK_OPEN_AND_BACKGROUND_GUIDE
    } else {
        TASK_OPEN_GUIDE
    }
}

/// 进程状态词（文字，不只靠颜色）。
pub const STATE_STARTING: &str = "Starting";
pub const STATE_RUNNING: &str = "Running";
pub const STATE_STOPPED: &str = "Stopped";
pub const STATE_TIMED_OUT: &str = "Timed out";
pub const STATE_INTERRUPTED: &str = "Interrupted";
pub const STATE_FAILED: &str = "Failed";

/// 树体命令行的提示符前缀（`$ cargo test`）。
pub const COMMAND_PROMPT_PREFIX: &str = "$ ";

/// 消息列表里的耗时：`1.2s` / `2m 3s` / `850ms`（只用已停住的时长）。
pub fn duration_label(ms: u64) -> String {
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    let seconds = ms as f64 / 1_000.0;
    if seconds < 60.0 {
        format!("{seconds:.1}s")
    } else {
        let total = ms / 1_000;
        format!("{}m {}s", total / 60, total % 60)
    }
}

/// 更早的输出已被丢弃：`… 512 earlier bytes dropped`。
///
/// 这是**执行阶段**的事实，不是 UI 折叠；不参与"还能展开多少行"的计算。
pub fn dropped_bytes_label(bytes: u64) -> String {
    format!("… {bytes} earlier bytes dropped")
}

/// cwd 次要信息前缀。
pub const CWD_PREFIX: &str = "cwd:";
/// 输入预览前缀。
pub const INPUT_PREFIX: &str = "stdin:";
/// 计划完成计数后缀。
pub const PLAN_COMPLETED_SUFFIX: &str = "completed";
/// 空计划文案。
pub const PLAN_EMPTY: &str = "Plan cleared";

// ===== 文件工具差异卡片 =====

/// 文件没有内容差异（纯移动、覆盖为相同内容、补丁无实际变更）。
pub const FILE_DIFF_NO_CHANGES: &str = "No content changes";
/// 差异正文被存储预算截断（计数仍是完整值，展开也补不回来）。
pub const FILE_DIFF_TRUNCATED: &str = "Diff truncated";
/// 差异正文来自超限输入的线性简化脚本（可能比最小编辑脚本多）。
pub const FILE_DIFF_SIMPLIFIED: &str = "Diff simplified";
/// hunk 之间的分隔（不直接铺 `@@`）。
pub const FILE_DIFF_HUNK_SEP: &str = "⋮";
/// 末行无换行的元信息行（不计入增删）。
pub const FILE_DIFF_NO_FINAL_NEWLINE: &str = "No newline at end of file";
/// 无法生成文本差异（二进制 / 非 UTF-8 / 读取失败 / 结构非法）。
pub const FILE_DIFF_UNAVAILABLE: &str = "Diff unavailable";
/// 移动的两端连接符：`旧 → 新`。
pub const FILE_DIFF_MOVE_SEP: &str = " → ";
/// 计数未知（旧内容不可解码，删除后无从比较）。
pub const FILE_DIFF_COUNTS_UNKNOWN: &str = "(?)";

/// 因整体 JSON 预算被省略摘要的文件数：`3 files omitted` / `1 file omitted`。
pub fn file_diff_omitted_files(count: usize) -> String {
    let suffix = if count == 1 {
        "file omitted"
    } else {
        "files omitted"
    };
    format!("{count} {suffix}")
}

/// 差异不可用的原因（稳定原因码 → 用户可见说明，不暴露内部细节）。
pub fn file_diff_unavailable(reason: &str) -> &'static str {
    match reason {
        "binary" => "Diff unavailable: binary file",
        "not_utf8" => "Diff unavailable: not UTF-8",
        "read_failed" => "Diff unavailable: read failed",
        _ => FILE_DIFF_UNAVAILABLE,
    }
}

/// 计划三态标记（ASCII，与模型结果同一口径）。
pub const PLAN_PENDING: &str = "[ ]";
pub const PLAN_IN_PROGRESS: &str = "[>]";
pub const PLAN_COMPLETED: &str = "[x]";

/// 进程状态 → 固定文案。
pub fn proc_state_label(state: ProcessStateView) -> &'static str {
    match state {
        ProcessStateView::Starting => STATE_STARTING,
        ProcessStateView::Running => STATE_RUNNING,
        ProcessStateView::Exited { code } => {
            if code.is_some_and(|code| code != 0) {
                STATE_FAILED
            } else {
                // 退出码 0 由调用方追加 `Exited 0`，这里只给失败/成功分档。
                STATE_RUNNING
            }
        }
        ProcessStateView::Stopped => STATE_STOPPED,
        ProcessStateView::TimedOut => STATE_TIMED_OUT,
        ProcessStateView::Interrupted => STATE_INTERRUPTED,
        ProcessStateView::Failed => STATE_FAILED,
    }
}

/// 退出状态标签：`Exited 0` / `exit 2`。
pub fn proc_exit_label(state: ProcessStateView) -> String {
    match state {
        ProcessStateView::Exited { code } => match code {
            Some(0) => "Exited 0".to_string(),
            Some(code) => format!("exit {code}"),
            None => "Exited".to_string(),
        },
        other => proc_state_label(other).to_string(),
    }
}

/// `write_stdin` 动作动词。
pub fn interaction_verb(action: InteractionAction) -> &'static str {
    match action {
        InteractionAction::ReadOutput => VERB_READ_OUTPUT,
        InteractionAction::SendInput => VERB_SEND_INPUT,
        InteractionAction::StopCommand => VERB_STOP_COMMAND,
    }
}

/// 计划完成计数：`1/3 completed`。
pub fn plan_progress(completed: usize, total: usize) -> String {
    format!("{completed}/{total} {PLAN_COMPLETED_SUFFIX}")
}

/// 计划步骤标记。
pub fn plan_marker(status: crate::app::state::PlanStepView) -> &'static str {
    match status {
        crate::app::state::PlanStepView::Pending => PLAN_PENDING,
        crate::app::state::PlanStepView::InProgress => PLAN_IN_PROGRESS,
        crate::app::state::PlanStepView::Completed => PLAN_COMPLETED,
    }
}

/// 详情行：`cwd: /path`。
pub fn cwd_label(cwd: &str) -> String {
    format!("{CWD_PREFIX} {cwd}")
}

// ===== `ask` 面板 / 卡片文案（`main_content/lx/ask.rs` 与 `history/tool/ask.rs` 共用）=====

/// `ask` 卡片动词。
pub const VERB_TOOL_ASK: &str = "Ask";
pub const VERB_TOOL_CURR_TIME: &str = "Current time";
pub const VERB_TOOL_SPAWN_AGENT: &str = "Spawn agent";
pub const VERB_TOOL_SEND_INPUT: &str = "Send agent input";
pub const VERB_TOOL_INTERRUPT_AGENT: &str = "Interrupt agent";
pub const VERB_TOOL_RESUME_AGENT: &str = "Resume agent";
pub const VERB_TOOL_WAIT_AGENTS: &str = "Wait agents";
pub const VERB_TOOL_CLOSE_AGENT: &str = "Close agent";
pub const VERB_TOOL_LIST_AGENTS: &str = "List agents";
pub const VERB_TOOL_CANCEL_AGENT_INPUT: &str = "Cancel agent input";
/// 子 agent 主动汇报块的标题（工具卡片格式）。
pub const VERB_TOOL_SUBAGENT_REPORT: &str = "Subagent report";
pub const VERB_TOOL_SHELL_REPORT: &str = "Shell report";
pub const VERB_TOOL_PREVIEW: &str = "Preview";
pub const VERB_TOOL_PREVIEW_REPORT: &str = "Preview report";
pub const CTRL_B_BACKGROUND_HINT: &str = "ctrl+b background";
/// 委派卡片：角色与任务首行之间的分隔。
pub const SPAWN_ROLE_SEP: &str = " · ";
/// `spawn_agent(fork_context=true)` 卡片尾部的标记。
pub const FORKED_CONTEXT_TAG: &str = "forked";
/// `wait_agent` 摘要里的目标计数单位。
pub const AGENTS_LABEL: &str = "agents";
pub const WAIT_TIMED_OUT: &str = "timed out";
/// 用户主动停止过等待目标：等待已按停止终态结算。
pub const WAIT_STOPPED: &str = "stopped";
/// 全部等待时的单行标签。
pub const WAIT_ALL: &str = "All";
/// wait 条件：等待本会话全部子 agent。
pub const WAIT_SCOPE_ALL: &str = "all";
/// wait 条件：等待任意一个目标结束。
pub const WAIT_SCOPE_ANY: &str = "any";
/// wait 条件：显式目标计数（单数 / 复数）。
pub const WAIT_TARGET_ONE: &str = "1 target";
pub const WAIT_TARGETS_SUFFIX: &str = "targets";
/// wait 条件：`wait_for=all` 会越过单次 timeout 继续等到全部结束。
pub const WAIT_UNTIL_DONE: &str = "until done";
/// 展开态报告正文段落标签。
pub const WAIT_REPORT: &str = "Report";
/// 汇报块正文标题（工具卡片语法，单独一条 `└─`）。
pub const REPORT_LABEL: &str = "Report:";
/// 展开态报告里的变更文件列表前缀。
pub const CHANGED_FILES_LABEL: &str = "Changed files:";
pub const AGENT_ID_LABEL: &str = "agent_id:";
pub const PREVIOUS_STATUS_LABEL: &str = "previous:";
/// 面板顶线标题与预览区标题（全英文）。
pub const ASK_TITLE: &str = "Ask";
pub const ASK_TITLE_REVIEW: &str = "Review";
pub const ASK_PREVIEW_TITLE: &str = "Preview";
/// Tab 已答/未答状态图标。
pub const ASK_TAB_DONE: &str = "✓";
pub const ASK_TAB_TODO: &str = "○";
/// 选项标记：单选圆点、多选方框、高亮前缀。
pub const ASK_SINGLE_ON: &str = "(•)";
pub const ASK_SINGLE_OFF: &str = "( )";
pub const ASK_MULTI_ON: &str = "[x]";
pub const ASK_MULTI_OFF: &str = "[ ]";
pub const ASK_CURSOR: &str = "❯";
/// 原地行内输入的「其他」占位符（编辑态为空、非编辑态无内容时显示）。
pub const ASK_OTHER_LABEL: &str = "Other...";
/// 0 选项纯自由文本题的编辑框占位符（自动进入编辑态，无需命中 `Other...`）。
pub const ASK_ANSWER_PLACEHOLDER: &str = "Type your answer…";
/// 底栏键位：带 tab 的单选/多选流程、单题单选、`Submit` 汇总四种形态。
pub const ASK_FOOTER_KEYS: &str = "⇆ tab · ↑↓ select · ↵ confirm";
pub const ASK_FOOTER_KEYS_MULTI: &str = "⇆ tab · ↑↓ select · ↵ toggle";
pub const ASK_FOOTER_KEYS_SINGLE: &str = "↑↓ select · ↵ submit";
/// 0 选项纯自由文本题：直接键入，回车提交。
pub const ASK_FOOTER_KEYS_FREE_TEXT: &str = "type answer · ↵ submit";
pub const ASK_FOOTER_KEYS_CONFIRM: &str = "⇆ tab · ↑↓ scroll · ↵ submit";
/// 按当前题预设选项数量动态生成带数字快捷键提示的底栏文案（无预设选项时回退默认文案）。
pub fn ask_footer_keys_for_options(
    option_count: usize,
    multi: bool,
    single_select_only: bool,
) -> String {
    if option_count == 0 {
        return if single_select_only {
            ASK_FOOTER_KEYS_SINGLE.to_string()
        } else if multi {
            ASK_FOOTER_KEYS_MULTI.to_string()
        } else {
            ASK_FOOTER_KEYS.to_string()
        };
    }
    let range = if option_count == 1 {
        "1".to_string()
    } else {
        format!("1-{option_count}")
    };
    if single_select_only {
        format!("{range} / ↑↓ select · ↵ submit")
    } else if multi {
        format!("⇆ tab · {range} / ↑↓ select · ↵ toggle")
    } else {
        format!("⇆ tab · {range} / ↑↓ select · ↵ confirm")
    }
}
/// tab 栏最后一格：问答回顾 + 提交。
pub const ASK_TAB_SUBMIT: &str = " Submit ";
pub const ASK_FOOTER_CANCEL: &str = "esc cancel";
pub const ASK_FOOTER_CANCEL_ARMED: &str = "esc again to cancel";
/// 提交按钮放行失败：还有题目没作答。
pub const ASK_TOAST_ANSWER_REQUIRED: &str = "select an answer first";
/// 卡片状态文字：等待作答（运行中）。
pub const ASK_WAITING: &str = "waiting for you";
/// 异步提问卡片待答状态（使用 `async` 区分异步提问，不再使用 `pending`）。
pub const ASK_ASYNC_PENDING: &str = "async";
/// 异步提问面板标题标签（`Ask · async`）。
pub const ASK_ASYNC_TITLE_TAG: &str = "async";
/// 异步提问答案回注系统卡片标题（`◆ Async answer`）。
pub const ASK_ASYNC_ANSWER_TITLE: &str = "Async answer";
/// 异步提问通知条快捷键提示（单行 `? n question · shift + →`）。
pub const ASK_ASYNC_NOTICE_HINT: &str = "shift + →";
/// 异步提问展开态底栏右侧快捷键提示（单条：收起 / 取消）。
pub const ASK_ASYNC_FOOTER_HIDE: &str = "shift+←/esc hide · ^d dismiss";
/// 异步提问展开态底栏右侧快捷键提示（多条：左右切换 / 收起 / 取消）。
pub const ASK_ASYNC_FOOTER_MULTI: &str = "shift+←/→ switch · esc hide · ^d dismiss";
pub fn ask_async_notice_title(count: usize) -> String {
    let noun = if count == 1 { "question" } else { "questions" };
    format!("{count} {noun}")
}
pub fn ask_async_notice(count: usize) -> String {
    format!(
        "? {} · {ASK_ASYNC_NOTICE_HINT}",
        ask_async_notice_title(count)
    )
}
/// 异步提问答案投递失败（无绑定会话 / 落库失败）时的窗格内提示。
pub const ASK_ASYNC_DELIVERY_FAILED: &str = "async answer could not be delivered";
/// 步边界给模型的英文提醒（不重复堆叠）。
pub fn ask_async_pending_reminder(count: usize) -> String {
    let noun = if count == 1 { "question" } else { "questions" };
    format!(
        "Pending async {noun}: {count} (user will answer later). Continue working; do not repeat them."
    )
}
/// 历史里的空答案（异常数据兜底，不画成空行）。
pub const ASK_NO_ANSWER: &str = "(no answer)";

/// 卡片标题的题数：`2 questions` / `1 question`。
pub fn ask_question_count(count: usize) -> String {
    let suffix = if count == 1 { "question" } else { "questions" };
    format!("{count} {suffix}")
}

/// 问答对的题号前缀（1-based）：`Q1: `。
pub fn ask_question_prefix(index: usize) -> String {
    format!("Q{}: ", index.saturating_add(1))
}

/// 问答对的答案前缀（1-based）：`A1: `。
pub fn ask_answer_prefix(index: usize) -> String {
    format!("A{}: ", index.saturating_add(1))
}

// ===== `@External` 提及与二级模型选择面板文案 =====

/// `@External` Tab 底部快捷键提示。
pub const LX_MENTION_FOOTER_EXTERNAL: &str =
    "↑↓ select · Shift+Enter models · Enter insert · ←→ tab · Esc close";
/// `@External` 模型搜索框空态占位符。
pub const EXTERNAL_MODEL_SEARCH_PLACEHOLDER: &str = "Filter or enter model id...";
/// `@External` 自定义模型候选行前缀与右侧标签。
pub const EXTERNAL_MODEL_CUSTOM_PREFIX: &str = "Use custom model: ";
pub const EXTERNAL_MODEL_CUSTOM_TAG: &str = "custom";
/// `@External` 模型列表为空时的操作提示。
pub const EXTERNAL_MODEL_EMPTY_HINT: &str = "Type a model id and press Enter";
/// `@External` 目录项详情中的默认模型标签前缀。
pub const EXTERNAL_DEFAULT_MODEL_PREFIX: &str = "default: ";
/// 切换外部实例模型时的窗格 toast 前缀。
pub const EXTERNAL_MODEL_SWITCHING_PREFIX: &str = "Switching model to ";
/// 保存目录默认模型时的窗格 toast 前缀。
pub const EXTERNAL_MODEL_DEFAULT_PREFIX: &str = "Default model for ";

/// `@External` 自定义模型候选行文案：`Use custom model: <id>`。
pub fn external_model_custom_label(model_id: &str) -> String {
    format!("{EXTERNAL_MODEL_CUSTOM_PREFIX}{model_id}")
}

/// `@External` 目录项详情的默认模型片段：`default: <model>`。
pub fn external_default_model_detail(model: &str) -> String {
    format!("{EXTERNAL_DEFAULT_MODEL_PREFIX}{model}")
}

/// 切换外部实例模型 toast 文案：`Switching model to <model>`。
pub fn external_model_switching_toast(model: &str) -> String {
    format!("{EXTERNAL_MODEL_SWITCHING_PREFIX}{model}")
}

/// 保存目录默认模型 toast 文案：`Default model for <provider>: <model>`。
pub fn external_model_default_toast(provider: &str, model: &str) -> String {
    format!("{EXTERNAL_MODEL_DEFAULT_PREFIX}{provider}: {model}")
}

#[cfg(test)]
mod tests;
