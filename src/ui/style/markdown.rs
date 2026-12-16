//! Markdown 阅读渲染（H1 · Crisp Slate）、编辑器语法高亮与模板块语义样式。

use ratatui::style::{Color, Modifier, Style};

use crate::app::markdown::{SlashCommandId, TemplateStatus};
use crate::ui::markdown::TemplateFieldKind;

use super::{LX_PINK, muted, text};

// ===== 阅读渲染高亮（`ui::markdown_render` 专用）：H1 · Crisp Slate 色板 =====
//
// 只服务 lx 历史正文的 markdown **阅读渲染**。输入框的
// markdown **编辑高亮**是另一套独立色板（见下方 `markdown_*`），两者不得复用：
// 阅读侧要的是清晰低眩光的 Crisp Slate 冷岩板灰阅读观感，编辑侧要的是打字时的语义分色。
mod crisp_slate {
    use ratatui::style::Color;

    /// 阅读正文冷岩板灰（`#dce2ec`）。
    pub(super) const BODY: Color = Color::Rgb(0xdc, 0xe2, 0xec);
    /// 粗体高亮雪白（`#f5f8fc`）。
    pub(super) const STRONG: Color = Color::Rgb(0xf5, 0xf8, 0xfc);
    /// 引用次要岩灰（`#9aa6ba`）。
    pub(super) const QUOTE: Color = Color::Rgb(0x9a, 0xa6, 0xba);
    /// 注释灰（`#78849a`）。
    pub(super) const COMMENT: Color = Color::Rgb(0x78, 0x84, 0x9a);
    /// 边框/表格线/水平线/语法标记暗岩灰（`#5c667a`）。
    pub(super) const RULE: Color = Color::Rgb(0x5c, 0x66, 0x7a);
    /// 链接与列表结构蓝（`#60a5fa`）。
    pub(super) const LINK: Color = Color::Rgb(0x60, 0xa5, 0xfa);
    /// 行内代码与数字（`#7cc4fa`）。
    pub(super) const CONSTANT: Color = Color::Rgb(0x7c, 0xc4, 0xfa);
    /// 标题与类型名柔紫（`#c4b5fd`）。
    pub(super) const ENTITY: Color = Color::Rgb(0xc4, 0xb5, 0xfd);
    /// 代码关键字珊瑚红（`#f4727c`）。
    pub(super) const KEYWORD: Color = Color::Rgb(0xf4, 0x72, 0x7c);
    /// 代码字符串浅青（`#7dd3c0`）。
    pub(super) const STRING: Color = Color::Rgb(0x7d, 0xd3, 0xc0);
    /// 任务复选框完成绿（`#4ade80`）。
    pub(super) const TASK_DONE: Color = Color::Rgb(0x4a, 0xde, 0x80);
    /// 任务复选框未完成金（`#f5c542`）。
    pub(super) const TASK_OPEN: Color = Color::Rgb(0xf5, 0xc5, 0x42);
}

/// markdown 阅读渲染正文默认前景色：Crisp Slate 冷岩板灰 `#dce2ec`（消除暗底纯白眩光）。
pub fn md_read_body() -> Style {
    Style::default().fg(crisp_slate::BODY)
}

/// markdown 语法标记（`#`、`**`、`` ` `` 等）：暗岩灰 `#5c667a`。
pub fn md_read_marker() -> Style {
    Style::default().fg(crisp_slate::RULE)
}

/// markdown 六级标题的统一样式：所有级别（h1–h6）统一为同一种格式，
/// 使用 Crisp Slate 柔紫 `#c4b5fd` + 加粗 + 下划线（无斜体）。
pub fn md_read_heading_level(_level: u8) -> Style {
    Style::default()
        .fg(crisp_slate::ENTITY)
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
}

/// markdown 粗斜体（`***…***`）：高亮雪白 `#f5f8fc` + 加粗 + 斜体。
pub fn md_read_strong_emphasis() -> Style {
    Style::default()
        .fg(crisp_slate::STRONG)
        .add_modifier(Modifier::BOLD | Modifier::ITALIC)
}

/// markdown 粗体文字：高亮雪白 `#f5f8fc` + 加粗。
pub fn md_read_strong() -> Style {
    Style::default()
        .fg(crisp_slate::STRONG)
        .add_modifier(Modifier::BOLD)
}

/// markdown 斜体文字：正文冷岩板灰 `#dce2ec` + 斜体。
pub fn md_read_emphasis() -> Style {
    md_read_body().add_modifier(Modifier::ITALIC)
}

/// markdown 删除线文字：正文冷岩板灰 `#dce2ec` + 删除线。
pub fn md_read_strikethrough() -> Style {
    md_read_body().add_modifier(Modifier::CROSSED_OUT)
}

/// markdown 行内代码内容：常量蓝 `#7cc4fa`（不铺背景）。
pub fn md_read_inline_code() -> Style {
    Style::default().fg(crisp_slate::CONSTANT)
}

/// markdown 围栏代码块内容：不引入语法着色，保持阅读正文冷岩板灰 `#dce2ec`。
pub fn md_read_code_block() -> Style {
    md_read_body()
}

/// 代码高亮：关键字（`fn`/`const`/`class`/`return`…）——珊瑚红 `#f4727c`。
pub fn code_keyword() -> Style {
    Style::default().fg(crisp_slate::KEYWORD)
}

/// 代码高亮：字符串与字符字面量——浅青 `#7dd3c0`。
pub fn code_string() -> Style {
    Style::default().fg(crisp_slate::STRING)
}

/// 代码高亮：数字字面量——常量蓝 `#7cc4fa`。
pub fn code_number() -> Style {
    Style::default().fg(crisp_slate::CONSTANT)
}

/// 代码高亮：类型名（首字母大写的标识符）——柔紫 `#c4b5fd`。
pub fn code_type() -> Style {
    Style::default().fg(crisp_slate::ENTITY)
}

/// 代码高亮：注释——注释灰 `#78849a`。
pub fn code_comment() -> Style {
    Style::default().fg(crisp_slate::COMMENT)
}

/// markdown 引用内容：次要岩灰 `#9aa6ba`（无斜体）。
pub fn md_read_quote() -> Style {
    Style::default().fg(crisp_slate::QUOTE)
}

/// markdown 链接文字：链接蓝 `#60a5fa` + 下划线。
pub fn md_read_link_text() -> Style {
    Style::default()
        .fg(crisp_slate::LINK)
        .add_modifier(Modifier::UNDERLINED)
}

/// markdown URL：链接蓝 `#60a5fa`。
pub fn md_read_url() -> Style {
    Style::default().fg(crisp_slate::LINK)
}

/// markdown 无序列表项目符号：链接蓝 `#60a5fa` 作为结构强调（只染符号，不动正文）。
pub fn md_read_bullet() -> Style {
    Style::default().fg(crisp_slate::LINK)
}

/// markdown 有序列表序号：与无序项目符号同色 `#60a5fa`，保持列表结构的一致观感。
pub fn md_read_ordered() -> Style {
    Style::default().fg(crisp_slate::LINK)
}

/// markdown 任务列表已完成项复选框 `[x]`：完成绿 `#4ade80`（只染复选框，不加删除线）。
pub fn md_read_task_done() -> Style {
    Style::default().fg(crisp_slate::TASK_DONE)
}

/// markdown 任务列表未完成项复选框 `[ ]`：待办金 `#f5c542`（只染复选框）。
pub fn md_read_task_open() -> Style {
    Style::default().fg(crisp_slate::TASK_OPEN)
}

/// markdown 水平线 / 表格边框 / 代码块装饰：暗岩灰 `#5c667a`。
pub fn md_read_rule() -> Style {
    Style::default().fg(crisp_slate::RULE)
}

/// markdown 图片说明（alt / url）：暗岩灰 `#5c667a`。
pub fn md_read_image() -> Style {
    Style::default().fg(crisp_slate::RULE)
}

// ===== 编辑器 markdown 高亮（prompt 编辑器与 lx 输入框共用）：ANSI 语义色 =====

/// markdown 语法标记（`#`、`**`、`` ` `` 等）：次要信息（dim）。
pub fn markdown_marker() -> Style {
    muted()
}

/// markdown 标题文字。
pub fn markdown_heading() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

/// markdown 标题的 `#` 标记：与标题同色相但压暗。
pub fn markdown_heading_marker() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::DIM)
}

/// markdown 粗体文字：Yellow 加粗。
pub fn markdown_strong() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

/// markdown 斜体文字：Yellow 斜体。
pub fn markdown_emphasis() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::ITALIC)
}

/// markdown 删除线文字：亮红 + 删除线。
pub fn markdown_strikethrough() -> Style {
    Style::default()
        .fg(Color::LightRed)
        .add_modifier(Modifier::CROSSED_OUT)
}

/// markdown 行内代码内容：亮红（不铺背景，与阅读侧口径一致）。
pub fn markdown_inline_code() -> Style {
    Style::default().fg(Color::LightRed)
}

/// markdown 无序列表项目符号：Yellow 加粗（只染符号，正文保持原色）。
pub fn markdown_bullet() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

/// markdown 有序列表序号：与无序项目符号同款，保持列表结构的一致观感。
pub fn markdown_ordered() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

/// markdown 任务列表未完成复选框 `[ ]`：Yellow（待办）。
pub fn markdown_task_open() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

/// markdown 任务列表已完成复选框 `[x]`：Green（完成）。
pub fn markdown_task_done() -> Style {
    Style::default()
        .fg(Color::Green)
        .add_modifier(Modifier::BOLD)
}

/// markdown 围栏代码块内容：不引入语法着色，保持正文色。
pub fn markdown_code_block() -> Style {
    text()
}

/// 折叠粘贴芯片：按语义类型区分前景色与深色背景。
pub fn pasted_chip(kind: &crate::app::paste::FoldedKind) -> Style {
    pasted_chip_with(kind, &[])
}

/// 折叠粘贴芯片着色（支持查表自定义项色板；已删除自定义项回退中性灰底）。
pub fn pasted_chip_with(
    kind: &crate::app::paste::FoldedKind,
    custom_items: &[crate::config::paste::CustomPasteItem],
) -> Style {
    let (fg, bg) = pasted_color_pair(kind, custom_items);
    Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
}

/// 折叠粘贴展开区：与对应类型芯片共用同一深色背景，正常前景。
pub fn pasted_bg(kind: &crate::app::paste::FoldedKind) -> Style {
    pasted_bg_with(kind, &[])
}

/// 折叠粘贴展开区着色（支持查表自定义项色板；已删除自定义项回退中性灰底）。
pub fn pasted_bg_with(
    kind: &crate::app::paste::FoldedKind,
    custom_items: &[crate::config::paste::CustomPasteItem],
) -> Style {
    let (_, bg) = pasted_color_pair(kind, custom_items);
    Style::default().bg(bg)
}

fn pasted_color_pair(
    kind: &crate::app::paste::FoldedKind,
    custom_items: &[crate::config::paste::CustomPasteItem],
) -> (Color, Color) {
    use crate::app::paste::FoldedKind;
    match kind {
        FoldedKind::Text => (Color::Yellow, Color::Indexed(236)),
        FoldedKind::Code => (Color::Cyan, Color::Indexed(23)),
        FoldedKind::Log => (Color::LightGreen, Color::Indexed(22)),
        FoldedKind::SubagentReport => (Color::LightMagenta, Color::Indexed(53)),
        FoldedKind::BtwReport => (Color::LightBlue, Color::Indexed(17)),
        FoldedKind::WebReport => (Color::LightCyan, Color::Indexed(23)),
        FoldedKind::Custom(name) => custom_items
            .iter()
            .find(|item| item.name == *name)
            .map_or((Color::Indexed(250), Color::Indexed(238)), |item| {
                paste_item_color_pair(item.color)
            }),
    }
}

fn paste_item_color_pair(color: crate::config::paste::PasteItemColor) -> (Color, Color) {
    use crate::config::paste::PasteItemColor;
    match color {
        PasteItemColor::Yellow => (Color::Yellow, Color::Indexed(236)),
        PasteItemColor::Cyan => (Color::Cyan, Color::Indexed(23)),
        PasteItemColor::Green => (Color::LightGreen, Color::Indexed(22)),
        PasteItemColor::Purple => (Color::LightMagenta, Color::Indexed(53)),
        PasteItemColor::Blue => (Color::LightBlue, Color::Indexed(17)),
        PasteItemColor::Orange => (Color::Indexed(214), Color::Indexed(52)),
        PasteItemColor::Red => (Color::LightRed, Color::Indexed(52)),
        PasteItemColor::Pink => (Color::Indexed(212), Color::Indexed(89)),
        PasteItemColor::Teal => (Color::Indexed(43), Color::Indexed(23)),
        PasteItemColor::Indigo => (Color::Indexed(147), Color::Indexed(17)),
    }
}

/// markdown 引用内容：亮品红斜体。
pub fn markdown_quote() -> Style {
    Style::default()
        .fg(Color::LightMagenta)
        .add_modifier(Modifier::ITALIC)
}

/// markdown 链接文字：亮蓝下划线。
pub fn markdown_link_text() -> Style {
    Style::default()
        .fg(Color::LightBlue)
        .add_modifier(Modifier::UNDERLINED)
}

/// markdown URL：青色。
pub fn markdown_url() -> Style {
    Style::default().fg(Color::Cyan)
}

/// 模板块结构标记（`&&&`、`--start`/`--end`、状态与元数据）：次要信息。
pub fn template_marker() -> Style {
    muted()
}

/// 模板块命令名（起止两行的 `addTemplate` / `bugTemplate` / 自定义模板名）。
pub fn template_command(id: Option<SlashCommandId>) -> Style {
    let fg = match id {
        Some(SlashCommandId::Add) => Color::Indexed(71),
        Some(SlashCommandId::Bug) => Color::Indexed(210),
        Some(SlashCommandId::Refactor) => Color::Indexed(213),
        Some(SlashCommandId::Common) => Color::Indexed(75),
        Some(SlashCommandId::Style) => Color::Indexed(183),
        None => Color::Indexed(159),
    };
    Style::default().fg(fg).add_modifier(Modifier::BOLD)
}

/// 补充块命令名（起止两行的 `supplement` / 自定义补充块名）。
pub fn supple_command() -> Style {
    Style::default()
        .fg(Color::Indexed(219))
        .add_modifier(Modifier::BOLD)
}

/// 模板块标题占位符 `{title: …}`：Cyan 下划线。
pub fn template_title() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::UNDERLINED)
}

/// `@文件` 提及：Yellow 下划线。
pub fn markdown_file_mention() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::UNDERLINED)
}

/// `@[refer-file](path)` 文件引用：LightGreen 下划线。
pub fn markdown_refer_file() -> Style {
    Style::default()
        .fg(Color::LightGreen)
        .add_modifier(Modifier::UNDERLINED)
}

/// `@[refer-folder](path)` 目录引用：橙（Indexed 208）下划线。
pub fn markdown_refer_folder() -> Style {
    Style::default()
        .fg(Color::Indexed(208))
        .add_modifier(Modifier::UNDERLINED)
}

/// `@[refer-image](path)` 图片引用：LightMagenta 下划线。
pub fn markdown_refer_image() -> Style {
    Style::default()
        .fg(Color::LightMagenta)
        .add_modifier(Modifier::UNDERLINED)
}

/// `@[refer-skill](path)` Skill 引用：Yellow 下划线。
pub fn markdown_refer_skill() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::UNDERLINED)
}

/// `@[refer-mcp](server)` MCP 引用：Cyan 下划线。
pub fn markdown_refer_mcp() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::UNDERLINED)
}

/// `@[refer-subagent](target)` Subagent 引用：LightBlue 下划线。
pub fn markdown_refer_subagent() -> Style {
    Style::default()
        .fg(Color::LightBlue)
        .add_modifier(Modifier::UNDERLINED)
}

/// `@[refer-external](target)` External Agent 引用：柔紫（Indexed 141）下划线。
pub fn markdown_refer_external() -> Style {
    Style::default()
        .fg(Color::Indexed(141))
        .add_modifier(Modifier::UNDERLINED)
}

/// `@[refer-remote](host_id)` Remote 主机引用：珊瑚粉（Indexed 204）下划线，与 MCP/File 等明确区分。
pub fn markdown_refer_remote() -> Style {
    Style::default()
        .fg(Color::Indexed(204))
        .add_modifier(Modifier::UNDERLINED)
}

/// 模板块预设字段的 256 色前景表（单一来源）。
fn template_field_color(kind: TemplateFieldKind) -> Color {
    match kind {
        TemplateFieldKind::Reference => Color::Indexed(116),
        TemplateFieldKind::Location => Color::Indexed(215),
        TemplateFieldKind::Description => Color::Indexed(111),
        TemplateFieldKind::Reproduction => Color::Indexed(203),
        TemplateFieldKind::Requirements => Color::Indexed(114),
        TemplateFieldKind::Expectations => Color::Indexed(222),
        TemplateFieldKind::Goal => Color::Indexed(175),
        TemplateFieldKind::Notes => Color::Indexed(183),
    }
}

/// 模板块预设字段名：编辑器侧按字段独立分色、不铺背景。
pub fn template_field(kind: TemplateFieldKind) -> Style {
    Style::default().fg(template_field_color(kind))
}

/// 模板块预设字段结构符（`- ` 与 `:`/`：`）：与字段名同前景色。
pub fn template_field_marker(kind: TemplateFieldKind) -> Style {
    Style::default().fg(template_field_color(kind))
}

/// 用户消息下方的文件引用树分支标签色（无下划线）。
pub fn user_ref_file() -> Style {
    Style::default().fg(Color::LightGreen)
}

/// 用户消息下方的文件夹引用树分支标签色（无下划线）。
pub fn user_ref_folder() -> Style {
    Style::default().fg(Color::Indexed(208))
}

/// 用户消息下方的图片引用树分支标签色（无下划线）。
pub fn user_ref_image() -> Style {
    Style::default().fg(Color::LightMagenta)
}

/// 用户消息下方的 Skill 引用树分支标签色（无下划线）。
pub fn user_ref_skill() -> Style {
    Style::default().fg(Color::Yellow)
}

/// 用户消息下方的 MCP 引用树分支标签色（无下划线）。
pub fn user_ref_mcp() -> Style {
    Style::default().fg(Color::Cyan)
}

/// 用户消息下方的 Subagent 引用树分支标签色（无下划线）。
pub fn user_ref_subagent() -> Style {
    Style::default().fg(Color::LightBlue)
}

/// 用户消息下方的 External Agent 引用树分支标签色（无下划线）。
pub fn user_ref_external() -> Style {
    Style::default().fg(Color::Indexed(141))
}

/// 用户消息下方的 Remote 主机引用树分支标签色（珊瑚粉，无下划线）。
pub fn user_ref_remote() -> Style {
    Style::default().fg(Color::Indexed(204))
}

/// 助手生成图片右侧原图下载按钮的下载中状态色（黄色）。
pub fn assistant_image_downloading() -> Style {
    Style::default().fg(Color::Yellow)
}

/// `@ref/末两段` 短引用：柔紫（Indexed 141）加粗、无下划线。
pub fn markdown_short_ref() -> Style {
    Style::default()
        .fg(Color::Indexed(141))
        .add_modifier(Modifier::BOLD)
}

/// 模板块操作按钮：常态次要信息。
pub fn template_button() -> Style {
    muted()
}

/// 模板块状态按钮：todo 次要、in_progress 黄、done 绿。
pub fn template_status(status: TemplateStatus) -> Style {
    match status {
        TemplateStatus::Todo => muted(),
        TemplateStatus::InProgress => Style::default().fg(Color::Yellow),
        TemplateStatus::Done => Style::default().fg(Color::Green),
    }
}

/// 页标题状态色（Prompt 抽屉 / Agents 弹窗 / 侧栏标题共用）。
pub fn template_page_title(status: Option<TemplateStatus>) -> Style {
    match status {
        Some(TemplateStatus::Todo) => text(),
        Some(status) => template_status(status),
        None => muted(),
    }
}

/// `&&&` 模板块色条与分割线：固定为 lx 品牌粉（`Indexed 218`）。
pub fn template_block_bar() -> Style {
    Style::default().fg(LX_PINK)
}

/// 标题行页名状态色（叠加在 `DIM` 分割线上绘制，显式移除 `DIM` 与 `BOLD`）。
pub fn template_border(status: TemplateStatus) -> Style {
    let fg = match status {
        TemplateStatus::Todo => Color::Reset,
        TemplateStatus::InProgress => Color::Yellow,
        TemplateStatus::Done => Color::Green,
    };
    Style::default()
        .fg(fg)
        .remove_modifier(Modifier::DIM)
        .remove_modifier(Modifier::BOLD)
}

/// 补充块 `+++` 结构标记：次要信息。
pub fn supple_marker() -> Style {
    muted()
}
