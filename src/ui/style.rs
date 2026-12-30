//! 语义样式 Token：默认沿用 codex 的终端原生 ANSI 配色（部分高亮/阅读色板除外）。
//! 默认不铺自绘背景；标签栏的选中行使用 ANSI-16 背景（`selected_item`），
//! 悬停行使用明确的深色高亮背景（`selection`）；浮层面板不铺背景色、配合清底保留终端透明（`overlay_panel`），
//! 浮层选中项使用显式高亮灰底白字（`overlay_selection`）。
//! 组件禁止直接写死颜色与修饰符。

use ratatui::style::{Color, Modifier, Style};

#[cfg(test)]
use crate::app::state::LxEntry;
use crate::detect::AgentState;

pub mod lx;
pub mod markdown;
pub mod todo;

pub use lx::*;
pub use lx::{chat_system_event, chat_user_prefix_with, chat_user_text_with};
pub use markdown::md_read_body;
pub use markdown::*;
pub use todo::*;

/// 正文。
pub fn text() -> Style {
    Style::default()
}

/// 次要信息：使用终端的 dim 修饰，自动适配明暗终端。
pub fn muted() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}

/// 强调/激活：codex 在明暗未知终端上的 accent（Cyan 加粗）。
pub fn accent() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
}

/// 分割线右上角按钮（`[▼]`/`[▲]`/`[↗]`）：与 Agents 折叠钮同款的强调色加粗。
pub fn divider_button() -> Style {
    accent()
}

/// 侧栏当前激活的普通本地工作区名称样式（高亮前景 + 加粗）。
pub fn workspace_active() -> Style {
    accent()
}

/// 侧栏当前启动路径（`is_initial`）工作区名称样式：柔和灰紫色（ANSI 256 色 139 `#af87af`），不加粗、不刺眼。
pub fn workspace_initial() -> Style {
    Style::default().fg(Color::Indexed(139))
}

/// 侧栏当前启动路径（`is_initial`）且处于激活态的工作区名称样式：同档柔和灰紫色加粗。
pub fn workspace_initial_active() -> Style {
    Style::default()
        .fg(Color::Indexed(139))
        .add_modifier(Modifier::BOLD)
}

/// 侧栏已打开的 Git worktree 分支/标题（不含 `├─`/`└─` 连接符）：
/// 非加粗青色，区别于普通白字工作区/主仓库、暗灰未打开 worktree 与加粗 `accent()` 标记。
pub fn workspace_worktree() -> Style {
    Style::default().fg(Color::Cyan)
}

/// 侧栏当前激活的 Git worktree 分支/标题：亮青色加粗，明确区别于未激活的青色 worktree。
pub fn workspace_worktree_active() -> Style {
    Style::default()
        .fg(Color::LightCyan)
        .add_modifier(Modifier::BOLD)
}

/// 侧栏远程工作区（Remote workspace）图标与名称样式：
/// 非加粗洋红，视觉上明确区别于本地白字工作区、青色 Git worktree 与红色失效项。
pub fn workspace_remote() -> Style {
    Style::default().fg(Color::Magenta)
}

/// 侧栏当前激活的远程工作区名称样式（可用时）：亮洋红加粗，与未激活远程项区分。
pub fn workspace_remote_active() -> Style {
    Style::default()
        .fg(Color::LightMagenta)
        .add_modifier(Modifier::BOLD)
}

/// shell 模式前缀：浅红色，明确区别于聊天的 accent。
pub fn shell_prompt() -> Style {
    Style::default().fg(Color::LightRed)
}

/// 分区边框：恒为 muted（暗灰），不随焦点变色。
pub fn border(_focused: bool) -> Style {
    muted()
}

/// 叠加在强调色边框上的灰字（显式前景 + dim）：prompt 顶边框页名、页重命名 `· ` 分隔符、
/// 浮层底注等。
///
/// `set_stringn` 只覆盖样式里显式给出的字段，`muted()` 不设前景，
/// 会把底层（聚焦态青色）边框前景带出来；这里显式重置前景。
///
/// 同样必须显式移除 BOLD：该文字叠加在聚焦态的 `accent()` 边框上，
/// 否则会继承边框的粗体，聚焦时无故变粗一档。
pub fn muted_on_border() -> Style {
    Style::default()
        .fg(Color::Reset)
        .add_modifier(Modifier::DIM)
        .remove_modifier(Modifier::BOLD)
}

/// 面板边框标题：淡蓝色（Cyan + dim、不加粗），与分支状态同色系。
///
/// 标题样式叠加在边框样式之上，这里显式指定前景并移除粗体，
/// 保证焦点/浮层的强调色边框不会改变标题观感。
pub fn border_title() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::DIM)
        .remove_modifier(Modifier::BOLD)
}

/// 左侧 Agents 条目名称（已与右侧绑定 Prompt 同步打开，运行/存活态）：亮品红加粗，移除 DIM。
pub fn agent_name_synced() -> Style {
    Style::default()
        .fg(Color::Magenta)
        .add_modifier(Modifier::BOLD)
        .remove_modifier(Modifier::DIM)
}

/// 左侧 Agents 条目 `exited` 名称（已与右侧绑定 Prompt 同步打开）：柔和灰紫色（ANSI 256 色 139 `#af87af`），不加粗。
pub fn agent_name_exited_synced() -> Style {
    Style::default()
        .fg(Color::Indexed(139))
        .remove_modifier(Modifier::BOLD)
        .remove_modifier(Modifier::DIM)
}

/// Agent ↔ Prompt 配对同步图标（已同步态）：品红加粗，显式移除 DIM 防止继承边框暗灰。
pub fn agent_prompt_synced() -> Style {
    Style::default()
        .fg(Color::Magenta)
        .add_modifier(Modifier::BOLD)
        .remove_modifier(Modifier::DIM)
}

/// Agent ↔ Prompt 配对同步图标（未同步态，边框分割线上）：重置前景并移除 DIM/BOLD，
/// 视觉上与工具栏未打开的 `[rec]`（默认前景色）保持一致。
pub fn agent_prompt_bound_on_border() -> Style {
    Style::default()
        .fg(Color::Reset)
        .remove_modifier(Modifier::DIM)
        .remove_modifier(Modifier::BOLD)
}

/// lx 主输入框顶边框沙箱权限模式色（显式去掉继承的 DIM/BOLD、无背景色）：
/// `Read Only` 绿、`Workspace Write` 黄、`Full Access` 红。
pub fn sandbox_mode_on_border(mode: crate::config::sandbox::SandboxMode) -> Style {
    use crate::config::sandbox::SandboxMode;
    let fg = match mode {
        SandboxMode::ReadOnly => Color::Green,
        SandboxMode::WorkspaceWrite => Color::Yellow,
        SandboxMode::DangerFullAccess => Color::Red,
    };
    Style::default()
        .fg(fg)
        .remove_modifier(Modifier::DIM)
        .remove_modifier(Modifier::BOLD)
}

/// lx 主输入框顶边框工作模式色（显式去掉 DIM/BOLD、无背景色）：
/// `plan` 青色强调、`build` 默认前景色。
pub fn work_mode_on_border(mode: crate::chat::work_mode::WorkMode) -> Style {
    let fg = match mode {
        crate::chat::work_mode::WorkMode::Plan => Color::Cyan,
        crate::chat::work_mode::WorkMode::Build => Color::Reset,
    };
    Style::default()
        .fg(fg)
        .remove_modifier(Modifier::DIM)
        .remove_modifier(Modifier::BOLD)
}

/// 边框上的正文（页重命名输入、页控件空白位）：显式重置前景，
/// 避免继承聚焦态边框的强调色；不带 dim，保证可编辑内容清晰。
pub fn text_on_border() -> Style {
    Style::default().fg(Color::Reset)
}

/// 主题强调色填充（Cyan 底、黑字、加粗）；激活标签使用。
pub fn selected_item() -> Style {
    Style::default()
        .fg(Color::Black)
        .bg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
}

/// 标签与工作区列表内挂起 `ask`/等待介入的 `?` 标记：对齐 lx 工具运行中柔琥珀黄（`CHAT_STEP_AMBER` `#de8f54`，显式去掉继承的 DIM），背景跟随宿主底色。
pub fn tab_ask_marker() -> Style {
    Style::default()
        .fg(lx::CHAT_STEP_AMBER)
        .remove_modifier(Modifier::DIM)
}

/// 列表/菜单当前项：高亮中灰底（Indexed 240）纯白字（Indexed 255）；侧栏悬停/拖拽与终端选区使用，与右键菜单 hover 对齐。
pub fn selection() -> Style {
    Style::default()
        .fg(Color::Indexed(255))
        .bg(Color::Indexed(240))
}

/// 浮层内选中/悬停项：使用高亮中灰背景（Indexed 240）与高亮白字（Indexed 255）。
pub fn overlay_selection() -> Style {
    Style::default()
        .fg(Color::Indexed(255))
        .bg(Color::Indexed(240))
}

/// 模态主按钮（实心强调色胶囊块：Cyan 底、黑字、加粗；对齐 herdr 的 primary action button）。
pub fn button_primary() -> Style {
    Style::default()
        .fg(Color::Black)
        .bg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
}

/// 模态危险确认主按钮（实心红底、亮白字、加粗；对齐 herdr 的 destructive action button）。
pub fn button_danger() -> Style {
    Style::default()
        .fg(Color::Indexed(255))
        .bg(Color::Red)
        .add_modifier(Modifier::BOLD)
}

/// 模态次级按钮（实心暗灰 surface 底、亮白字、加粗；对齐 herdr 的 surface0 action button）。
pub fn button_secondary() -> Style {
    Style::default()
        .fg(Color::Indexed(255))
        .bg(Color::Indexed(238))
        .add_modifier(Modifier::BOLD)
}

/// 模态单行输入框底条（实心暗色 surface 底、亮白字；对齐 herdr 的 surface0 输入条）。
pub fn modal_input() -> Style {
    Style::default()
        .fg(Color::Indexed(255))
        .bg(Color::Indexed(236))
}

/// 模态单行输入框占位文字（实心暗色 surface 底上的暗灰字）。
pub fn modal_input_placeholder() -> Style {
    Style::default()
        .fg(Color::Indexed(244))
        .bg(Color::Indexed(236))
}

/// 右键菜单项行内待确认态：深红底（Indexed 160）配亮白字（Indexed 255）加粗，对齐 lx-agent 的 dangerActive。
pub fn menu_confirm() -> Style {
    Style::default()
        .fg(Color::Indexed(255))
        .bg(Color::Indexed(160))
        .add_modifier(Modifier::BOLD)
}

/// Toast 提示框三档语义色（边框与右上角 `[✕]` 共用）：默认沿用浮层强调色，
/// warning 黄、danger 红——与模态弹窗/右键菜单同一套视觉语言（强调色边框）。
pub fn toast_border(kind: crate::app::toast::ToastKind) -> Style {
    use crate::app::toast::ToastKind;
    match kind {
        ToastKind::Default => accent(),
        ToastKind::Warning => Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
        ToastKind::Danger => Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
    }
}

/// Toast 标题色：与边框同色系，降为 dim 且不加粗（对齐浮层标题 `border_title`）。
pub fn toast_title(kind: crate::app::toast::ToastKind) -> Style {
    toast_border(kind)
        .remove_modifier(Modifier::BOLD)
        .add_modifier(Modifier::DIM)
}

/// 右侧容器顶边框标签页的激活项：深青蓝实心块（Indexed 24）+ 近白字 + 加粗。
///
/// 刻意**不复用** [`selected_item`]：那一套是顶部标签栏的"青底黑字"，
/// 同一屏上两处撞色会让人分不清哪一个是"当前工作区标签"、哪一个是"当前右侧面板"。
/// 这里用同色系（青）的深底并配亮字，既与容器边框呼应，又在亮度上明显区别于顶部标签栏。
pub fn right_tab_active() -> Style {
    Style::default()
        .fg(Color::Indexed(255))
        .bg(Color::Indexed(24))
        .add_modifier(Modifier::BOLD)
}

/// 右侧容器顶边框标签页的悬停项（未激活）：比激活块更暗一档的青灰底 + 常规字。
///
/// 悬停只是"指针在这里"，不该和激活同样醒目，因此不加粗。
pub fn right_tab_hover() -> Style {
    Style::default()
        .fg(Color::Indexed(252))
        .bg(Color::Indexed(237))
}

/// 状态：失败（Red）。
pub fn error() -> Style {
    Style::default().fg(Color::Red)
}

/// prompt 保存状态点：已保存 Green、未保存 Yellow。
pub fn status_dot(saved: bool) -> Style {
    Style::default().fg(if saved { Color::Green } else { Color::Yellow })
}

/// 临时提示词保存状态点：恒灰（草稿不参与自动保存）。
pub fn status_dot_draft() -> Style {
    Style::default().fg(Color::DarkGray)
}

/// 浮层标题：正文加粗。
pub fn strong() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}

/// 边框上的标签前缀：窗格 `ws:`/`agent:`、prompt 底边框 `b:`/`wt:`/`ws:` 的前缀。
///
/// 淡青（Cyan + dim、**不加粗**），与 [`border_title`] 同色系，且失焦/聚焦完全一致：
/// 焦点只由边框框线颜色表达，前缀不应跟着变亮变粗。
///
/// BOLD 必须显式移除：这些前缀叠加写入边框单元格，
/// `Cell::set_style` 只覆盖样式里给出的字段，仅用 [`accent`] 会把边框的粗体一并带出来。
pub fn border_label_prefix() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::DIM)
        .remove_modifier(Modifier::BOLD)
}

/// 边框上的标签值：窗格 `ws:`/`agent:` 的值、prompt 底边框 `b:`/`wt:`/`ws:` 的值。
///
/// 恒为默认前景 + dim，**不随面板焦点变色**：聚焦只由边框框线颜色表达，
/// 标签值不应跟着变青（用户要求"移除聚焦变蓝、保留原本的默认颜色"）。
///
/// 前景与 BOLD 必须显式重置：这些文字直接叠加写入边框单元格，
/// `Cell::set_style` 只覆盖样式里给出的字段，仅用 [`muted`] 会把聚焦边框的
/// Cyan + BOLD 一并继承出来。
pub fn border_label_value() -> Style {
    Style::default()
        .fg(Color::Reset)
        .add_modifier(Modifier::DIM)
        .remove_modifier(Modifier::BOLD)
}

/// Agent 状态圆点：Working 绿、Blocked 黄、Idle 次要信息（Unknown 同 Idle）。
pub fn agent_status(state: AgentState) -> Style {
    match state {
        AgentState::Working => Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD),
        AgentState::Blocked => Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
        AgentState::Idle | AgentState::Unknown => muted(),
    }
}

/// 侧栏工作区条目的运行中 loading 动画样式（复用 Working 绿色加粗，hover 保留前景）。
pub fn workspace_working_spinner() -> Style {
    agent_status(AgentState::Working)
}

/// Agent 步骤状态标记：成功柔翠绿 `#56b88e` 加粗、失败珊瑚红 `#d96b6b` 加粗、警告琥珀金 `#deb052` 加粗。
pub fn agent_ok() -> Style {
    Style::default()
        .fg(Color::Rgb(0x56, 0xb8, 0x8e))
        .add_modifier(Modifier::BOLD)
}

/// Agent 步骤失败/中断标记（柔化珊瑚红 `#d96b6b` 加粗）。
pub fn agent_fail() -> Style {
    Style::default()
        .fg(Color::Rgb(0xd9, 0x6b, 0x6b))
        .add_modifier(Modifier::BOLD)
}

/// Agent 通知的警告标记（柔化琥珀金 `#deb052` 加粗）：本轮未完成等需要留意、但非失败的情况。
pub fn agent_warn() -> Style {
    Style::default()
        .fg(Color::Rgb(0xde, 0xb0, 0x52))
        .add_modifier(Modifier::BOLD)
}

/// Agent 步骤子细节/输出：次要信息（dim 输出）。
pub fn agent_step_detail() -> Style {
    muted()
}

/// 折叠态“…”省略提示：与正文区分、统一斜体。
pub fn fold_hint() -> Style {
    muted().add_modifier(Modifier::ITALIC)
}

/// diff 新增行计数与前缀：Green。
pub fn agent_added() -> Style {
    Style::default().fg(Color::Green)
}

/// diff 删除行计数与前缀：Red。
pub fn agent_removed() -> Style {
    Style::default().fg(Color::Red)
}

/// diff 新增行的**整行底色**（深绿 `#213A2B`，取自 codex 的真彩兜底调色板）。
///
/// 与 [`agent_added`] 分工不同：前景色说明「这是新增」，底色说明「这一行的范围
/// 到哪」——只染前景时，空行与行尾的空白看不出属于哪一边。新增/删除行各自铺满
/// **整行宽度**，上下文行不铺（codex 同口径）。
pub fn agent_added_bg() -> Style {
    Style::default().bg(Color::Rgb(0x21, 0x3a, 0x2b))
}

/// diff 删除行的整行底色（深红 `#4A221D`，同为 codex 的真彩兜底值）。
pub fn agent_removed_bg() -> Style {
    Style::default().bg(Color::Rgb(0x4a, 0x22, 0x1d))
}

/// 浮层面板基础样式：不铺设背景色（配合 `clear` 清底保持终端原生透明底色），使用终端默认前景色。
pub fn overlay_panel() -> Style {
    Style::default()
}

/// 目录条目（`@` 提及面板与引用文件夹内容弹窗）：黄色，与文件条目一眼区分，不使用蓝色。
pub fn directory() -> Style {
    Style::default().fg(Color::Yellow)
}

/// 用户聊天消息整块底色（低饱和暗蓝，Indexed）：跨行一致、不抢正文。
pub fn chat_user_bg() -> Style {
    Style::default().bg(Color::Indexed(236))
}

/// 流中 steer 插入的用户消息整块底色（低饱和暗海蓝 `#1b2a38`，复用会话标题胶囊同款柔和暗底，与普通用户消息和 `/rewind` 选中区分）。
pub fn chat_user_steer_bg() -> Style {
    Style::default().bg(LX_STEER_USER_BG)
}

/// 子 agent 面板私聊追问整块底色（低饱和暗夜紫，与普通消息 / steer 区分）。
pub fn chat_user_private_bg() -> Style {
    Style::default().bg(LX_PRIVATE_USER_BG)
}

/// BTW 线程用户消息整块底色（低饱和暗琥珀，与主会话 / steer / 私聊区分）。
pub fn chat_user_btw_bg() -> Style {
    Style::default().bg(LX_BTW_USER_BG)
}

/// 撤销选中的最新用户消息整块底色（深青蓝，与普通用户消息区分）。
pub fn chat_user_target_bg() -> Style {
    Style::default().bg(Color::Indexed(24))
}

/// 通知原因行的连接符（`└─`）：供应商同款灰色（[`chat_provider`]）+ 加粗。
pub fn chat_notice_connector() -> Style {
    chat_provider().add_modifier(Modifier::BOLD)
}

/// 状态行模型名：与 lx 页三个模式入口标签**同款**的粉→蓝逐字符渐变 + 加粗
/// （入口标签的 `selected` 态）。端点固定用 Native 的 `218→117`；`position`/`length`
/// 按**显示字符**计，渐变按整条标签取样，软换行不会改变某个字符的颜色。
pub fn model_label_style(position: usize, length: usize) -> Style {
    lx_entry_label_style(crate::app::state::LxEntry::Native, position, length, true)
}

/// 状态行供应商名：与本轮统计行（assistant 消息底部）同款次要信息色。
pub fn chat_provider() -> Style {
    muted()
}

/// 状态行思考等级（variant）：**加粗黄字**，对齐 opencode 的
/// `theme.text.feedback.warning.base` + `BOLD`。
///
/// 用终端原生 `Color::Yellow` 而非 RGB 琥珀：状态行文字随终端主题适配，
/// 避免额外引入与终端冲突的暖色 RGB。
pub fn chat_variant() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

/// 命令面板分组标题（如 `/model` 的 `Recent` / `All models`）：暖黄色加粗高亮，
/// 与 `accent()` 蓝色当前生效项、`text()` 白色普通项、`muted()` 暗灰次要信息形成清晰层次。
pub fn panel_section_header() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

/// lx 输入框上方 loading 的**扫描高亮色**：按 `Native Agent` 标签的 4 档渐变循环
/// （`218` 粉 → `182` 淡紫 → `153` 浅蓝 → `117` 天蓝），加粗。
///
/// 每 `LOADING_FRAME_INTERVAL`（100ms）换一档，与扫描窗口同步推进——视觉上是
/// 颜色沿 `Working...` 从左到右流过。
pub fn chat_loading_scan(phase: usize) -> Style {
    let cycle = crate::ui::text::agent::native_label_cycle();
    let index = cycle.get(phase % cycle.len()).copied().unwrap_or(117);
    Style::default()
        .fg(Color::Indexed(index))
        .add_modifier(Modifier::BOLD)
}

/// 后台任务 composer 上方 loading 的静态底色：默认前景 + dim。
pub fn task_loading_base() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}

/// 后台任务 composer 上方 loading 的扫描窗口：默认前景 + bold，不改变色相。
pub fn task_loading_scan() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}

#[cfg(test)]
mod tests;
