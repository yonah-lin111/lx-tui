//! lx 页专属样式：品牌渐变、AI Web 站点品牌渐变、聊天步骤/工具行配色与会话标题胶囊配色。

use ratatui::style::{Color, Modifier, Style};

use crate::app::state::{AiWebSite, LxEntry};

use super::muted;

// ===== 聊天步骤 / 工具行的配色（H1 · Crisp Slate 柔化低眩光 TrueColor 色板）=====
//
// lx 聊天历史里同时存在两类着色信息，与 Crisp Slate 正文色板协调且互不撞色：
//   A. **步骤结构**（方块 / 圆点 / 上三角 / 菱形 / 参数 / 状态）——本组 `chat_*` token（柔化 H1 RGB）：
//      ① 已完成工具（`■` / 动词 / `▲ Subagent report` / 空闲子 agent）：柔翠绿 `#56b88e`；
//      ② 运行中步骤（`□` / `Plan [>]` / 运行中 `◇` / 运行中子 agent）：柔琥珀橙 `#de8f54`；
//      ③ 工具可变参数（路径 / 搜索模式 / 命令 / 搜索范围）：柔麦黄 `#dfc17a`；
//      ④ 思考头（`●` / `Thinking` / `Thought`）：折叠态柔紫粉 `#a6748a`、展开态柔玫瑰粉 `#d48aa8`；
//      ⑤ 系统事件（已完成 `◆` 卡 / 跃迁箭头 `→`）与用户 `> ` 前缀：柔青蓝 `#5ca8cc` + 加粗（`sysBold = true`）；
//      ⑥ 其余元信息与行内动作：`muted()`（终端 dim，无色相），动作文字悬停升为默认前景。
//   B. **正文高亮**（markdown / 代码）——Crisp Slate 阅读色板（12 枚 token），
//      与上述柔化步骤及状态色（含 `agent_fail` `#d96b6b`、`agent_warn` `#deb052`）完全不相交。

/// 工具结构色（已完成）：柔翠绿（`#56b88e`）。
const CHAT_STEP_GREEN: Color = Color::Rgb(0x56, 0xb8, 0x8e);
/// 思考结构色（展开态）：柔玫瑰粉（`#d48aa8`）。
const CHAT_STEP_MAGENTA: Color = Color::Rgb(0xd4, 0x8a, 0xa8);
/// 思考结构色（折叠态）：柔紫粉（`#a6748a`）。
const CHAT_STEP_PINK_SOFT: Color = Color::Rgb(0xa6, 0x74, 0x8a);
/// 工具运行中色：柔琥珀橙（`#de8f54`）。
const CHAT_STEP_AMBER: Color = Color::Rgb(0xde, 0x8f, 0x54);
/// 工具参数浅黄：柔麦黄（`#dfc17a`），常驻、不压暗。
const CHAT_TOOL_PARAM_YELLOW: Color = Color::Rgb(0xdf, 0xc1, 0x7a);
/// 系统事件结构色：柔青蓝（`#5ca8cc`）。
const CHAT_STEP_SYSTEM: Color = Color::Rgb(0x5c, 0xa8, 0xcc);
/// Ask 卡片 `Qn:` 前缀：深麦黄（`#b89246`），与题干柔麦黄 `#dfc17a` 形成同色系深浅层次。
const CHAT_ASK_QUESTION_PREFIX: Color = Color::Rgb(0xb8, 0x92, 0x46);
/// Ask 卡片 `An:` 前缀：深岩灰（`#9aa6ba`，对齐 Crisp Slate `QUOTE`），与回答亮岩灰 `#dce2ec` 形成同色系深浅层次。
const CHAT_ASK_ANSWER_PREFIX: Color = Color::Rgb(0x9a, 0xa6, 0xba);

/// 正文块的方块：运行中（呼吸）——Crisp Slate 正文冷岩板灰 + 加粗。
pub fn chat_step_mark_running_body() -> Style {
    super::md_read_body().add_modifier(Modifier::BOLD)
}

/// 正文块的方块：已完成——Crisp Slate 正文冷岩板灰、不加粗。
pub fn chat_step_mark_done_body() -> Style {
    super::md_read_body()
}

/// 正文块的头部文案：运行中——Crisp Slate 正文冷岩板灰、不加粗。
pub fn chat_step_label_running_body() -> Style {
    super::md_read_body()
}

/// 正文块的头部文案：已完成——Crisp Slate 正文冷岩板灰、不加粗。
pub fn chat_step_label_done_body() -> Style {
    super::md_read_body()
}

/// 用户消息（含普通、steer、私聊、BTW、置顶行）纯文本样式：Crisp Slate 正文冷岩板灰叠加消息底色。
pub fn chat_user_text_with(bg: Style) -> Style {
    super::md_read_body().patch(bg)
}

/// 已完成系统事件（`◆` 标题与跃迁箭头 `→`）：柔青蓝 `#5ca8cc` + 加粗（`sysBold = true`）。
pub fn chat_system_event() -> Style {
    Style::default()
        .fg(CHAT_STEP_SYSTEM)
        .add_modifier(Modifier::BOLD)
}

/// 用户消息与置顶行 `> ` 前缀：系统柔青蓝 `#5ca8cc` + 加粗，叠加消息底色。
pub fn chat_user_prefix_with(bg: Style) -> Style {
    chat_system_event().patch(bg)
}

/// Ask 卡片问题前缀（`Qn: `）：深麦黄 `#b89246` + 加粗。
pub fn chat_ask_question_prefix() -> Style {
    Style::default()
        .fg(CHAT_ASK_QUESTION_PREFIX)
        .add_modifier(Modifier::BOLD)
}

/// Ask 卡片问题题干：柔麦黄 `#dfc17a`。
pub fn chat_ask_question_text() -> Style {
    Style::default().fg(CHAT_TOOL_PARAM_YELLOW)
}

/// Ask 卡片回答前缀（`An: `）：深岩灰 `#9aa6ba` + 加粗。
pub fn chat_ask_answer_prefix() -> Style {
    Style::default()
        .fg(CHAT_ASK_ANSWER_PREFIX)
        .add_modifier(Modifier::BOLD)
}

/// Ask 卡片回答正文：Crisp Slate 亮冷岩板灰 `#dce2ec`。
pub fn chat_ask_answer_text() -> Style {
    super::md_read_body()
}

/// Ask 卡片无回答占位（`(no answer)`）：压暗次要信息。
pub fn chat_ask_no_answer() -> Style {
    muted()
}

/// 思考块的方块：运行中（呼吸）——折叠态柔紫粉、展开柔玫瑰粉加粗。
pub fn chat_step_mark_running_thinking(expanded: bool) -> Style {
    if expanded {
        Style::default()
            .fg(CHAT_STEP_MAGENTA)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(CHAT_STEP_PINK_SOFT)
            .add_modifier(Modifier::BOLD)
    }
}

/// 思考块的方块：已完成——折叠态柔紫粉、展开柔玫瑰粉（不加粗）。
pub fn chat_step_mark_done_thinking(expanded: bool) -> Style {
    if expanded {
        Style::default().fg(CHAT_STEP_MAGENTA)
    } else {
        Style::default().fg(CHAT_STEP_PINK_SOFT)
    }
}

/// 思考块的头部文案：运行中——折叠态柔紫粉、展开柔玫瑰粉（不加粗）。
pub fn chat_step_label_running_thinking(expanded: bool) -> Style {
    if expanded {
        Style::default().fg(CHAT_STEP_MAGENTA)
    } else {
        Style::default().fg(CHAT_STEP_PINK_SOFT)
    }
}

/// 思考块的头部文案：已完成——折叠态柔紫粉、展开柔玫瑰粉（不加粗）。
pub fn chat_step_label_done_thinking(expanded: bool) -> Style {
    if expanded {
        Style::default().fg(CHAT_STEP_MAGENTA)
    } else {
        Style::default().fg(CHAT_STEP_PINK_SOFT)
    }
}

/// 工具行的方块：运行中（呼吸）——柔翠绿加粗。
pub fn chat_step_mark_running() -> Style {
    Style::default()
        .fg(CHAT_STEP_GREEN)
        .add_modifier(Modifier::BOLD)
}

/// 工具行的方块：已完成——同款柔翠绿、不加粗。
pub fn chat_step_mark_done() -> Style {
    Style::default().fg(CHAT_STEP_GREEN)
}

/// 工具运行中的方块：柔琥珀橙加粗。
pub fn chat_step_mark_alive() -> Style {
    Style::default()
        .fg(CHAT_STEP_AMBER)
        .add_modifier(Modifier::BOLD)
}

/// 工具运行中的动词与状态文字：同档柔琥珀橙、不加粗。
pub fn chat_step_label_alive() -> Style {
    Style::default().fg(CHAT_STEP_AMBER)
}

/// 工具行的头部文案：运行中——柔琥珀橙（不加粗）。
pub fn chat_step_label_running() -> Style {
    Style::default().fg(CHAT_STEP_AMBER)
}

/// 工具行的头部文案：已完成——柔翠绿（不加粗）。
pub fn chat_step_label_done() -> Style {
    Style::default().fg(CHAT_STEP_GREEN)
}

/// 首页 `AGENTS.md` 资源计数：品牌冰蓝（与 `mcp` 柔翠绿、`skills` 柔麦黄区分）。
pub fn chat_agents_md() -> Style {
    Style::default().fg(LX_SKY_BLUE)
}

/// `@` 面板 `Subagents` 存活实例（`Active`）样式：按运行状态分色（`running` 柔琥珀橙、`blocked` 警告黄、`idle` 柔翠绿）。
pub fn mention_subagent_active(status: &str) -> Style {
    match status {
        "running" => Style::default().fg(CHAT_STEP_AMBER),
        "blocked" => Style::default().fg(Color::Yellow),
        _ => Style::default().fg(CHAT_STEP_GREEN),
    }
}

/// `@` 面板 `Subagents` 内置角色（`explorer` / `executor` / `monitor`）样式：品牌冰蓝（`Indexed 117`）。
pub fn mention_subagent_builtin() -> Style {
    Style::default().fg(LX_SKY_BLUE)
}

/// `@` 面板 `Subagents` 自定义角色（User / Project）样式：品牌柔粉（`Indexed 218`）。
pub fn mention_subagent_custom() -> Style {
    Style::default().fg(LX_PINK)
}

/// 工具行的固定动词（`Read` / `Search` / `Edit` / `Write`）：已完成——柔翠绿、不加粗。
pub fn chat_tool_verb() -> Style {
    Style::default().fg(CHAT_STEP_GREEN)
}

/// 工具行的固定动词：运行中——与方块同档柔琥珀橙。
pub fn chat_tool_verb_running() -> Style {
    Style::default().fg(CHAT_STEP_AMBER)
}

/// 工具行的可变参数（路径 / 搜索模式 / 命令 / 搜索范围）：柔麦黄 `#dfc17a`、常驻。
pub fn chat_tool_param() -> Style {
    Style::default().fg(CHAT_TOOL_PARAM_YELLOW)
}

/// 工具展开块的整行背景（参考 Claude Code 的深色卡片底）。
pub fn chat_expanded_bg() -> Style {
    Style::default().bg(Color::Indexed(CHAT_EXPANDED_BG))
}

/// 展开块的整行底色。
const CHAT_EXPANDED_BG: u8 = 236;

/// 工具折叠摘要组（大折叠）展开后内容区的整行背景（参考 Claude Code 暗色展开块，
/// 比普通用户消息底色 `Indexed 236` 略暗半档，避免与用户提问气泡混淆）。
pub fn chat_summary_expanded_bg() -> Style {
    Style::default().bg(Color::Indexed(CHAT_SUMMARY_EXPANDED_BG))
}

/// 大折叠展开内容区整行底色：`Indexed 235`（`#262626`）。
const CHAT_SUMMARY_EXPANDED_BG: u8 = 235;

/// 工具行的只读元信息（`read` 的行范围）：退回 `muted()`。
pub fn chat_tool_range() -> Style {
    muted()
}

/// lx 输入框上方 loading 行文案：次要信息。
pub fn chat_loading_label() -> Style {
    muted()
}

/// loading 行右端「回到底部」按钮：常态次要信息、悬停亮白。
pub fn chat_jump_bottom(hovered: bool) -> Style {
    if hovered {
        Style::default().fg(Color::Indexed(252))
    } else {
        muted()
    }
}

/// 补充块边框：固定品红（覆盖父块状态色）。
pub fn supple_border() -> Style {
    Style::default().fg(Color::LightMagenta)
}

/// 块操作按钮（补充块）：常态次要信息。
pub fn block_button() -> Style {
    muted()
}

/// lx 页品牌主粉：logo `p` 像素与 Native 入口渐变起点（`Indexed 218`）。
pub const LX_PINK: Color = Color::Indexed(218);

/// lx 页品牌天空蓝：logo `b` 像素、Native 入口渐变终点与首页 `AGENTS.md` 计数（`Indexed 117`）。
pub const LX_SKY_BLUE: Color = Color::Indexed(117);

/// lx 页品牌 logo 像素色：按像素字符映射 256 色（仅 lx 页使用，不影响其余区域的 ANSI 槽位规则）。
///
/// `k` 描边藏青、`p` 主体粉、`n` 深粉、`b` 天空蓝、`c` 冰蓝高光、`w` 高光白；其余字符视为透明。
pub fn logo_pixel(ch: char) -> Option<Color> {
    match ch {
        'k' => Some(Color::Indexed(17)),
        'p' => Some(LX_PINK),
        'n' => Some(Color::Indexed(168)),
        'b' => Some(LX_SKY_BLUE),
        'c' => Some(Color::Indexed(195)),
        'w' => Some(Color::Indexed(231)),
        _ => None,
    }
}

/// lx 页入口标签的渐变端点色（粉 → 蓝），取该入口 logo 的两主色（字标 L 侧粉、X 侧蓝）。
pub fn lx_entry_gradient(entry: LxEntry) -> (Color, Color) {
    match entry {
        LxEntry::Native => (LX_PINK, LX_SKY_BLUE),
        LxEntry::Hybrid => (Color::Indexed(168), Color::Indexed(195)),
        LxEntry::Automation => (Color::Indexed(195), Color::Indexed(168)),
        LxEntry::AiWeb => (LX_SKY_BLUE, LX_PINK),
    }
}

/// lx 页入口标签第 `position` 个字符（共 `length` 个）的样式：粉→蓝渐变取色，选中加粗。
pub fn lx_entry_label_style(
    entry: LxEntry,
    position: usize,
    length: usize,
    selected: bool,
) -> Style {
    let (from, to) = lx_entry_gradient(entry);
    let t = if length <= 1 {
        0.0
    } else {
        position as f32 / (length - 1) as f32
    };
    let base = Style::default().fg(lerp_indexed(from, to, t));
    if selected {
        base.add_modifier(Modifier::BOLD)
    } else {
        base
    }
}

/// AI Web 站点标签的品牌渐变端点色（256 色 cube 段）。
///
/// - `Deepseek`：深海钴蓝（`Indexed 63`, `#5f5fff`）→ 电光青蓝（`Indexed 39`, `#00afff`）
/// - `Gemini`  ：星光蓝（`Indexed 69`, `#5f87ff`）→ 紫罗兰 → 珊瑚粉（`Indexed 204`, `#ff5f87`）
pub fn ai_web_site_gradient(site: AiWebSite) -> (Color, Color) {
    match site {
        AiWebSite::Deepseek => (Color::Indexed(63), Color::Indexed(39)),
        AiWebSite::Gemini => (Color::Indexed(69), Color::Indexed(204)),
        // Grok / xAI 黑白品牌：近白到浅灰。
        AiWebSite::Grok => (Color::Indexed(255), Color::Indexed(250)),
    }
}

/// AI Web 站点标签第 `position` 个字符（共 `length` 个）的样式：品牌渐变取色，选中加粗。
pub fn ai_web_site_label_style(
    site: AiWebSite,
    position: usize,
    length: usize,
    selected: bool,
) -> Style {
    let (from, to) = ai_web_site_gradient(site);
    let t = if length <= 1 {
        0.0
    } else {
        position as f32 / (length - 1) as f32
    };
    let base = Style::default().fg(lerp_indexed(from, to, t));
    if selected {
        base.add_modifier(Modifier::BOLD)
    } else {
        base
    }
}

/// AI Web 输入框顶边框提示词注入状态色（显式去掉 DIM/BOLD、无背景色，与 `sandbox_mode_on_border` 一致）：
/// `Active` 亮绿、`Off` / `Unconfigured` 边框次要灰。
pub fn ai_web_prompt_on_border(indicator: crate::app::state::AiWebPromptIndicator) -> Style {
    match indicator {
        crate::app::state::AiWebPromptIndicator::Active => Style::default()
            .fg(Color::Green)
            .remove_modifier(Modifier::DIM)
            .remove_modifier(Modifier::BOLD),
        crate::app::state::AiWebPromptIndicator::Off
        | crate::app::state::AiWebPromptIndicator::Unconfigured => super::muted_on_border(),
    }
}

/// AI Web 首页站点下方提示词注入说明主文案色：`Active` 亮绿（显式去 DIM/BOLD）、其余 `muted`。
pub fn ai_web_prompt_home(indicator: crate::app::state::AiWebPromptIndicator) -> Style {
    match indicator {
        crate::app::state::AiWebPromptIndicator::Active => Style::default()
            .fg(Color::Green)
            .remove_modifier(Modifier::DIM)
            .remove_modifier(Modifier::BOLD),
        crate::app::state::AiWebPromptIndicator::Off
        | crate::app::state::AiWebPromptIndicator::Unconfigured => muted(),
    }
}

/// 256 色 Indexed cube 段（16..=231）转 RGB；其它槽位返回 None。
fn cube_rgb(index: u8) -> Option<(u8, u8, u8)> {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let value = index.checked_sub(16)?;
    (value <= 215).then(|| {
        (
            LEVELS[usize::from(value / 36)],
            LEVELS[usize::from((value % 36) / 6)],
            LEVELS[usize::from(value % 6)],
        )
    })
}

/// RGB 归入最近的 256 色 cube 段（逐通道取最近色阶，平手取较暗者）。
fn cube_index((r, g, b): (u8, u8, u8)) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let nearest = |value: u8| {
        LEVELS
            .iter()
            .enumerate()
            .min_by_key(|(_, level)| level.abs_diff(value))
            .map_or(0, |(index, _)| index as u8)
    };
    16 + nearest(r) * 36 + nearest(g) * 6 + nearest(b)
}

/// 两个 256 色按 `t`∈[0,1] 线性插值，结果归入最近的 256 色。
fn lerp_indexed(from: Color, to: Color, t: f32) -> Color {
    let (Color::Indexed(a), Color::Indexed(b)) = (from, to) else {
        return if t < 0.5 { from } else { to };
    };
    // 232..=255 是 256 色灰阶段，不是 cube；按灰阶序号插值，避免 Grok 的
    // 255→250 被退化成“前段 255、后段 250”的硬切换。
    if (232..=255).contains(&a) && (232..=255).contains(&b) {
        let mixed = (f32::from(a) + (f32::from(b) - f32::from(a)) * t)
            .round()
            .clamp(232.0, 255.0) as u8;
        return Color::Indexed(mixed);
    }
    let (Some(rgb_a), Some(rgb_b)) = (cube_rgb(a), cube_rgb(b)) else {
        return if t < 0.5 { from } else { to };
    };
    let mix = |x: u8, y: u8| {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color::Indexed(cube_index((
        mix(rgb_a.0, rgb_b.0),
        mix(rgb_a.1, rgb_b.1),
        mix(rgb_a.2, rgb_b.2),
    )))
}

/// 会话标题胶囊配色槽位总数。
pub const SESSION_TITLE_PALETTE_COUNT: u8 = 8;

/// 流中 steer 用户消息整块底色与会话标题胶囊槽位 1 共用的低饱和暗海蓝（`#1b2a38`）。
pub const LX_STEER_USER_BG: Color = Color::Rgb(0x1b, 0x2a, 0x38);

/// 子 agent 面板私聊追问整块底色：低饱和暗夜紫（`#272138`，会话胶囊槽位 3）。
pub const LX_PRIVATE_USER_BG: Color = Color::Rgb(0x27, 0x21, 0x38);

/// BTW 线程用户消息整块底色：低饱和暗琥珀（`#32261a`，会话胶囊槽位 5）。
pub const LX_BTW_USER_BG: Color = Color::Rgb(0x32, 0x26, 0x1a);

/// 会话标题胶囊柔和暗色配色池（结合 Claude Code 暗色胶囊风格与 LX 品牌 Logo 色调）。
pub const SESSION_TITLE_PALETTE: [(Color, Color); 8] = [
    // 0: LX 品牌柔樱粉：暗暮粉紫底 (#2e1e29) + 柔樱粉字 (#e8a6c4)
    (Color::Rgb(0x2e, 0x1e, 0x29), Color::Rgb(0xe8, 0xa6, 0xc4)),
    // 1: LX 品牌柔天蓝：暗海蓝底 (#1b2a38) + 柔天蓝字 (#8fc7e8)
    (LX_STEER_USER_BG, Color::Rgb(0x8f, 0xc7, 0xe8)),
    // 2: LX 品牌柔冰青：暗松石青底 (#1a2e30) + 柔冰青字 (#88d4d6)
    (Color::Rgb(0x1a, 0x2e, 0x30), Color::Rgb(0x88, 0xd4, 0xd6)),
    // 3: LX 品牌柔薰衣草紫：暗夜紫底 (#272138) + 柔薰衣草紫字 (#baaee8)
    (Color::Rgb(0x27, 0x21, 0x38), Color::Rgb(0xba, 0xae, 0xe8)),
    // 4: Claude 柔薄荷绿：暗苔绿底 (#1d2f24) + 柔薄荷绿字 (#8fcfa2)
    (Color::Rgb(0x1d, 0x2f, 0x24), Color::Rgb(0x8f, 0xcf, 0xa2)),
    // 5: Claude 柔暖琥珀：暗琥珀棕底 (#32261a) + 柔暖金字 (#e2b882)
    (Color::Rgb(0x32, 0x26, 0x1a), Color::Rgb(0xe2, 0xb8, 0x82)),
    // 6: Claude 柔珊瑚粉：暗绯红底 (#342022) + 柔珊瑚粉字 (#e4a29e)
    (Color::Rgb(0x34, 0x20, 0x22), Color::Rgb(0xe4, 0xa2, 0x9e)),
    // 7: Claude 柔雾蓝紫：暗靛蓝底 (#202538) + 柔雾蓝字 (#9eb4e8)
    (Color::Rgb(0x20, 0x25, 0x38), Color::Rgb(0x9e, 0xb4, 0xe8)),
];

/// BTW 主问题归属胶囊：固定暗海蓝底 + 柔天蓝字，不随会话配色/壁纸变化。
pub fn btw_qa_badge() -> Style {
    let (bg, fg) = SESSION_TITLE_PALETTE[1];
    Style::default()
        .fg(fg)
        .bg(bg)
        .remove_modifier(Modifier::BOLD | Modifier::DIM | Modifier::REVERSED | Modifier::HIDDEN)
}

/// lx 输入框上下 `─` 分割线的显式灰色（独立于 Crisp Slate 阅读色板；仅作用于真彩支持终端，
/// 非真彩终端由 ratatui 量化或回落终端处理），避免 `Modifier::DIM` 作用在密集横线字符上仍偏亮抢眼。
const LX_INPUT_RULE_GRAY: Color = Color::Rgb(0x7d, 0x85, 0x90);

/// lx 输入框上下 `─` 分割线：显式灰色 `#7d8590`，不叠加 `DIM`。
pub fn lx_input_rule() -> Style {
    Style::default().fg(LX_INPUT_RULE_GRAY)
}

/// lx 输入框顶边框左侧 cwd 标签（已切换离开启动工作区时）：使用强调色高亮。
pub fn lx_cwd_switched() -> Style {
    super::accent()
}

/// 按会话配色槽位生成标题胶囊样式：使用柔和暗底 + 柔和亮字。
#[cfg(test)]
pub fn session_title_badge(palette_index: u8) -> Style {
    let (bg, fg) = SESSION_TITLE_PALETTE[usize::from(palette_index) % SESSION_TITLE_PALETTE.len()];
    Style::default()
        .fg(fg)
        .bg(bg)
        .remove_modifier(Modifier::BOLD | Modifier::DIM | Modifier::REVERSED | Modifier::HIDDEN)
}

// ===== OpenClaw / Automation 模式语义样式 Token =====

/// 欢迎页 OpenClaw Agent 标签样式：当前选中高亮强调色加粗，其余次要色。
pub fn openclaw_agent_pill(active: bool) -> Style {
    if active {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        muted()
    }
}

/// OpenClaw 连接指示点：已连接（绿）。
pub fn openclaw_dot_connected() -> Style {
    Style::default().fg(Color::Green)
}

/// OpenClaw 连接指示点：连接中 / 重连中（黄）。
pub fn openclaw_dot_reconnecting() -> Style {
    Style::default().fg(Color::Yellow)
}

/// OpenClaw 连接指示点：错误离线（红）。
pub fn openclaw_dot_offline() -> Style {
    Style::default().fg(Color::Red)
}

/// OpenClaw 连接指示点：未配置 / 已禁用（次要灰）。
pub fn openclaw_dot_muted() -> Style {
    muted()
}

/// 按 OpenClaw 连接状态取语义指示点样式。
pub fn openclaw_conn_dot(status: &crate::openclaw::OpenClawConnStatus) -> Style {
    use crate::openclaw::{OpenClawConnStatus, OpenClawDisconnectReason};
    match status {
        OpenClawConnStatus::Connected => openclaw_dot_connected(),
        OpenClawConnStatus::Connecting | OpenClawConnStatus::Reconnecting { .. } => {
            openclaw_dot_reconnecting()
        }
        OpenClawConnStatus::Disconnected(
            OpenClawDisconnectReason::Disabled | OpenClawDisconnectReason::NotConfigured,
        ) => openclaw_dot_muted(),
        OpenClawConnStatus::Disconnected(_) => openclaw_dot_offline(),
    }
}

/// 运行中输入框底边框发送策略徽标样式（去 DIM 保证边框上清晰可辨）。
pub fn openclaw_send_mode(mode: crate::app::state::OpenClawSendMode) -> Style {
    use crate::app::state::OpenClawSendMode;
    let fg = match mode {
        OpenClawSendMode::Steer => Color::Cyan,
        OpenClawSendMode::Queue => Color::Yellow,
        OpenClawSendMode::Interrupt => Color::Red,
    };
    Style::default()
        .fg(fg)
        .remove_modifier(Modifier::DIM)
        .remove_modifier(Modifier::BOLD)
}

/// `/tasks` 三标签面板顶栏标签样式。
pub fn openclaw_tasks_tab(active: bool) -> Style {
    if active {
        super::right_tab_active()
    } else {
        muted()
    }
}

/// `/tasks` 三标签面板作用域切换胶囊样式。
pub fn openclaw_tasks_scope_pill() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .remove_modifier(Modifier::DIM)
}

/// `/tasks` 面板行内状态标记样式。
pub fn openclaw_tasks_row_status(active: bool, failed: bool) -> Style {
    if failed {
        openclaw_dot_offline()
    } else if active {
        openclaw_dot_connected()
    } else {
        muted()
    }
}

/// OpenClaw 管控弹窗未选中行的悬停轻高亮底色（不与选中行 `overlay_selection` 混淆）。
pub fn openclaw_tasks_row_hover() -> Style {
    Style::default().bg(Color::Indexed(236))
}

/// 欢迎页离线/引导卡边框样式。
pub fn openclaw_guide_border(is_error: bool) -> Style {
    if is_error {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::Cyan)
    }
}

/// 欢迎页离线/引导卡操作按钮样式。
pub fn openclaw_guide_button(primary: bool) -> Style {
    if primary {
        super::button_primary()
    } else {
        super::button_secondary()
    }
}

/// 底栏右侧 `n notice` 徽标样式：含失败通知时用高亮警告黄加粗，其余用强调青加粗（无背景色）。
pub fn openclaw_notice_badge(has_failure: bool) -> Style {
    let fg = if has_failure {
        Color::Yellow
    } else {
        Color::Cyan
    };
    Style::default()
        .fg(fg)
        .add_modifier(Modifier::BOLD)
        .remove_modifier(Modifier::DIM)
}

/// 通知与分组面板中 `[Host]` 来源标签样式：清晰可读的非加粗青色（不铺背景）。
pub fn openclaw_host_badge() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .remove_modifier(Modifier::DIM)
}

/// 远端设备等待配对徽标样式：黄色加粗（无背景）。
pub fn openclaw_pairing_badge() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
        .remove_modifier(Modifier::DIM)
}

// ===== `/resume` 列表状态与收藏语义样式 Token =====

/// `/resume` 收藏星标样式（暖黄色，兼容明暗终端且不覆盖选中行背景）。
pub fn session_favorite() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .remove_modifier(Modifier::DIM)
}

/// `/resume` 运行中会话 Braille 旋转动画样式（橙黄 `Indexed 208`，与工具运行态同色系）。
pub fn session_running_spinner() -> Style {
    Style::default()
        .fg(Color::Indexed(208))
        .remove_modifier(Modifier::DIM)
}

/// `/resume` 后台阻塞交互标记样式（`!` 待审批 / `?` 待回答：醒目黄加粗）。
pub fn session_attention() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
        .remove_modifier(Modifier::DIM)
}
