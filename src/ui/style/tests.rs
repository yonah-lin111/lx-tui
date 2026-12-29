//! 单元测试；仅测试构建编译。

use super::*;
use crate::app::markdown::SlashCommandId;
use crate::ui::markdown::TemplateFieldKind;

#[test]
fn styles_stay_palette_native() {
    for style in [
        text(),
        muted(),
        accent(),
        border(true),
        border(false),
        error(),
        strong(),
    ] {
        assert!(matches!(
            style.fg,
            None | Some(Color::Cyan) | Some(Color::Red)
        ));
    }
}

#[test]
fn pasted_chip_colors_are_distinct_for_reports() {
    use crate::app::paste::FoldedKind;

    let subagent = pasted_chip(&FoldedKind::SubagentReport);
    assert_eq!(subagent.fg, Some(Color::LightMagenta));
    assert_eq!(subagent.bg, Some(Color::Indexed(53)));
    let btw = pasted_chip(&FoldedKind::BtwReport);
    assert_eq!(btw.fg, Some(Color::LightBlue));
    assert_eq!(btw.bg, Some(Color::Indexed(17)));

    let kinds = [
        FoldedKind::Text,
        FoldedKind::Code,
        FoldedKind::Log,
        FoldedKind::SubagentReport,
        FoldedKind::BtwReport,
    ];
    let bgs: Vec<_> = kinds.iter().map(|kind| pasted_bg(kind).bg).collect();
    for left in 0..bgs.len() {
        for right in left + 1..bgs.len() {
            assert_ne!(bgs[left], bgs[right], "五种芯片背景不得重叠");
        }
    }
}

#[test]
fn template_page_title_maps_all_statuses_consistently() {
    use crate::app::markdown::TemplateStatus;

    assert_eq!(
        template_page_title(Some(TemplateStatus::Todo)).fg,
        text().fg
    );
    assert_eq!(
        template_page_title(Some(TemplateStatus::InProgress)).fg,
        Some(Color::Yellow)
    );
    assert_eq!(
        template_page_title(Some(TemplateStatus::Done)).fg,
        Some(Color::Green)
    );
    let none = template_page_title(None);
    assert_eq!(none.fg, muted().fg);
    assert!(none.add_modifier.contains(Modifier::DIM));
}

#[test]
fn selected_item_fills_accent_with_contrast_foreground() {
    let style = selected_item();
    assert_eq!(style.fg, Some(Color::Black));
    assert_eq!(style.bg, Some(Color::Cyan));
    assert!(style.add_modifier.contains(Modifier::BOLD));
}

#[test]
fn workspace_remote_is_non_bold_magenta() {
    let style = workspace_remote();
    assert_eq!(style.fg, Some(Color::Magenta));
    assert!(!style.add_modifier.contains(Modifier::BOLD));
}

#[test]
fn overlay_panel_stays_transparent_with_default_foreground() {
    let style = overlay_panel();
    assert_eq!(style.fg, None);
    assert_eq!(style.bg, None);
}

#[test]
fn selection_uses_explicit_colors_without_reversed() {
    let style = selection();
    assert_eq!(style.fg, Some(Color::Indexed(255)));
    assert_eq!(style.bg, Some(Color::Indexed(240)));
    assert!(!style.add_modifier.contains(Modifier::REVERSED));
}

/// 边框标签前缀必须是"淡青 + dim、且显式去掉 BOLD"：
/// 叠加到强调色边框后仍不加粗，聚焦不再变亮变粗。
#[test]
fn border_label_prefix_is_soft_cyan_without_bold() {
    let style = border_label_prefix();
    assert_eq!(style.fg, Some(Color::Cyan), "前缀保持青色");
    assert!(style.add_modifier.contains(Modifier::DIM), "前缀带 dim");
    assert!(
        style.sub_modifier.contains(Modifier::BOLD),
        "显式移除边框继承的 BOLD"
    );
    let mut cell = ratatui::buffer::Cell::default();
    cell.set_style(accent());
    cell.set_style(style);
    assert_eq!(cell.fg, Color::Cyan);
    assert!(!cell.modifier.contains(Modifier::BOLD));
    assert!(cell.modifier.contains(Modifier::DIM));
}

/// 叠加在强调色边框上的灰字同样不能被染色、也不能继承粗体。
#[test]
fn muted_on_border_strips_inherited_bold() {
    let style = muted_on_border();
    assert_eq!(style.fg, Some(Color::Reset));
    assert!(style.sub_modifier.contains(Modifier::BOLD));
    let mut cell = ratatui::buffer::Cell::default();
    cell.set_style(accent());
    cell.set_style(style);
    assert_eq!(cell.fg, Color::Reset);
    assert!(!cell.modifier.contains(Modifier::BOLD));
    assert!(cell.modifier.contains(Modifier::DIM));
}

/// 边框标签值必须是"显式默认前景 + dim、且显式去掉 BOLD"：
/// 该样式叠加在边框单元格上，缺任一项都会把聚焦边框的 Cyan + BOLD 继承出来。
#[test]
fn border_label_value_resets_inherited_accent() {
    let style = border_label_value();
    assert_eq!(style.fg, Some(Color::Reset), "显式默认前景，切断边框青色");
    assert!(style.add_modifier.contains(Modifier::DIM), "保留 dim 一档");
    assert!(
        style.sub_modifier.contains(Modifier::BOLD),
        "显式移除边框继承的 BOLD"
    );
    // 应用到已带强调色的单元格后，取值必须等于"默认灰"，与焦点无关。
    let mut cell = ratatui::buffer::Cell::default();
    cell.set_style(accent());
    cell.set_style(style);
    assert_eq!(cell.fg, Color::Reset);
    assert!(!cell.modifier.contains(Modifier::BOLD));
    assert!(cell.modifier.contains(Modifier::DIM));
}

#[test]
fn overlay_selection_uses_contrast_surface_without_reversed() {
    let style = overlay_selection();
    assert_eq!(style.fg, Some(Color::Indexed(255)));
    assert_eq!(style.bg, Some(Color::Indexed(240)));
    assert!(!style.add_modifier.contains(Modifier::REVERSED));
}

#[test]
fn toast_border_follows_overlay_accent_and_semantic_colors() {
    use crate::app::toast::ToastKind;
    let confirm = menu_confirm();
    assert_eq!(confirm.fg, Some(Color::Indexed(255)));
    assert_eq!(confirm.bg, Some(Color::Indexed(160)));
    assert!(confirm.add_modifier.contains(Modifier::BOLD));

    let default_b = toast_border(ToastKind::Default);
    let warn_b = toast_border(ToastKind::Warning);
    let danger_b = toast_border(ToastKind::Danger);
    assert_eq!(default_b.fg, accent().fg, "默认 toast 与浮层强调色一致");
    assert_eq!(warn_b.fg, Some(Color::Yellow));
    assert_eq!(danger_b.fg, Some(Color::Red));
    for s in [default_b, warn_b, danger_b] {
        assert_eq!(s.bg, None, "toast 边框不自带背景色");
    }
    for kind in [ToastKind::Default, ToastKind::Warning, ToastKind::Danger] {
        let title = toast_title(kind);
        assert!(title.add_modifier.contains(Modifier::DIM));
        assert!(!title.add_modifier.contains(Modifier::BOLD));
        assert_eq!(title.fg, toast_border(kind).fg, "标题与边框同色系");
    }
}

#[test]
fn model_label_style_runs_the_entry_gradient_and_is_bold() {
    let first = model_label_style(0, 5);
    let last = model_label_style(4, 5);
    assert_eq!(first.fg, Some(Color::Indexed(218)), "起点 = 品牌粉");
    assert_eq!(last.fg, Some(Color::Indexed(117)), "终点 = 品牌蓝");
    assert!(first.add_modifier.contains(Modifier::BOLD), "加粗");
    assert_eq!(
        model_label_style(2, 5),
        lx_entry_label_style(LxEntry::Native, 2, 5, true),
        "与 Native 入口标签（加粗态）完全同款"
    );
    // 单字符标签取起点色，不除零。
    assert_eq!(model_label_style(0, 1).fg, Some(Color::Indexed(218)));
}

/// 后台进程"存活"橙色必须与既有色域全部拉得开，且**不复用**其他语义色。
///
/// 柔化 H1 调色板：琥珀橙 `#de8f54` 是"任务还在后台跑"的专属信号，
/// 进程停止即回柔翠绿 `#56b88e`，不得压暗（dim 只留给只读元信息）。
#[test]
fn alive_process_yellow_is_distinct_from_every_other_step_color() {
    let orange = chat_step_mark_alive().fg.expect("存活色必须有前景");
    assert_eq!(
        orange,
        Color::Rgb(0xde, 0x8f, 0x54),
        "运行中琥珀橙固定为柔化 H1 #de8f54，实际 {orange:?}"
    );

    // 动词/状态文字与方块同色系，只靠字重区分。
    assert_eq!(
        chat_step_label_alive().fg,
        Some(orange),
        "状态文字与方块同色"
    );
    assert!(
        chat_step_mark_alive().add_modifier.contains(Modifier::BOLD),
        "存活方块加粗（与完成态靠字重区分）"
    );
    assert!(
        !chat_step_label_alive()
            .add_modifier
            .contains(Modifier::BOLD),
        "状态文字不加粗，让方块衬出来"
    );
    for (label, style) in [
        ("方块", chat_step_mark_alive()),
        ("文案", chat_step_label_alive()),
    ] {
        assert!(
            !style.add_modifier.contains(Modifier::DIM),
            "{label} 不得压暗"
        );
    }

    // 不能与既有语义色撞车。
    for (label, other) in [
        ("工具绿", chat_step_mark_done().fg),
        ("工具动词绿", chat_tool_verb().fg),
        ("思考展开粉", chat_step_mark_done_thinking(true).fg),
        ("思考折叠粉", chat_step_mark_done_thinking(false).fg),
        ("系统青蓝", chat_system_event().fg),
        ("失败红", agent_fail().fg),
        ("警告金", agent_warn().fg),
        ("正文冷岩板灰", md_read_body().fg),
    ] {
        assert_ne!(Some(orange), other, "存活琥珀橙不得与{label}同色");
    }

    // 工具参数用柔麦黄：与存活琥珀橙区分，两者不得撞色。
    assert_eq!(
        chat_tool_param().fg,
        Some(Color::Rgb(0xdf, 0xc1, 0x7a)),
        "参数是柔麦黄 #dfc17a"
    );
}

/// 工具步骤与系统事件/状态色采用柔化 H1 · Crisp Slate TrueColor 调色板：
/// 运行中琥珀橙 `#de8f54`、完成态柔翠绿 `#56b88e`、系统事件柔青蓝 `#5ca8cc`（加粗 `sysBold = true`）、
/// 失败 `#d96b6b`、警告 `#deb052`，而 UI 控件强调色 `accent()` 保持 `Color::Cyan + BOLD` 不变。
#[test]
fn chat_step_palette_uses_amber_for_running_and_green_when_done() {
    let running_amber = Color::Rgb(0xde, 0x8f, 0x54);
    let step_green = Color::Rgb(0x56, 0xb8, 0x8e);
    let palette = [running_amber, step_green];
    let chrome = [None, Some(Color::Cyan)];

    for (label, style) in [
        ("方块-运行中", chat_step_mark_alive()),
        ("方块-已完成", chat_step_mark_done()),
        ("文案-运行中", chat_step_label_running()),
        ("文案-已完成", chat_step_label_done()),
        ("动词-运行中", chat_tool_verb_running()),
        ("动词-已完成", chat_tool_verb()),
    ] {
        let Some(fg @ Color::Rgb(..)) = style.fg else {
            panic!("{label} 必须取 TrueColor RGB，实际 {:?}", style.fg);
        };
        assert!(palette.contains(&fg), "{label} 用了体系之外的颜色 {fg:?}");
        assert!(
            !style.add_modifier.contains(Modifier::DIM),
            "{label} 不得压暗（会与正文/边框标题混同）"
        );
        assert!(!chrome.contains(&style.fg), "{label} 与正文/边框青撞色");
    }

    // 运行态统一琥珀橙；完成态统一柔翠绿。
    for style in [
        chat_step_mark_alive(),
        chat_step_label_running(),
        chat_tool_verb_running(),
    ] {
        assert_eq!(style.fg, Some(running_amber), "运行态统一琥珀橙");
    }
    for style in [
        chat_step_mark_done(),
        chat_step_label_done(),
        chat_tool_verb(),
    ] {
        assert_eq!(style.fg, Some(step_green), "完成态统一柔翠绿");
    }
    assert_ne!(
        chat_step_mark_alive().fg,
        chat_step_mark_done().fg,
        "运行与完成必须不同色（这是「完成才显示绿色」的前提）"
    );
    assert!(
        chat_step_mark_alive().add_modifier.contains(Modifier::BOLD),
        "运行中方块加粗（呼吸 + 加粗是进行中信号）"
    );
    assert!(
        !chat_step_mark_done().add_modifier.contains(Modifier::BOLD),
        "完成方块不加粗，与运行中区分"
    );

    // 可变参数用柔麦黄：常驻、不压暗、无下划线。
    assert_eq!(
        chat_tool_param().fg,
        Some(Color::Rgb(0xdf, 0xc1, 0x7a)),
        "工具参数是柔麦黄 #dfc17a"
    );
    assert!(
        !chat_tool_param()
            .add_modifier
            .contains(Modifier::UNDERLINED),
        "工具参数不加下划线"
    );
    // 只读元信息退回 dim。
    assert_eq!(chat_tool_range(), muted(), "行范围退回 dim");
    assert!(
        !chat_tool_range()
            .add_modifier
            .contains(Modifier::UNDERLINED)
    );

    // 系统事件与用户前缀：#5ca8cc + BOLD（sysBold = true；用户前缀保留消息底色）。
    let sys = chat_system_event();
    assert_eq!(sys.fg, Some(Color::Rgb(0x5c, 0xa8, 0xcc)));
    assert_eq!(sys.bg, None);
    assert!(sys.add_modifier.contains(Modifier::BOLD));
    assert!(!sys.add_modifier.contains(Modifier::DIM));

    let prefix = chat_user_prefix_with(chat_user_bg());
    assert_eq!(prefix.fg, Some(Color::Rgb(0x5c, 0xa8, 0xcc)));
    assert_eq!(prefix.bg, chat_user_bg().bg);
    assert!(prefix.add_modifier.contains(Modifier::BOLD));

    // agent_ok / agent_fail / agent_warn：柔化 RGB + BOLD。
    assert_eq!(agent_ok().fg, Some(Color::Rgb(0x56, 0xb8, 0x8e)));
    assert!(agent_ok().add_modifier.contains(Modifier::BOLD));
    assert_eq!(agent_fail().fg, Some(Color::Rgb(0xd9, 0x6b, 0x6b)));
    assert!(agent_fail().add_modifier.contains(Modifier::BOLD));
    assert_eq!(agent_warn().fg, Some(Color::Rgb(0xde, 0xb0, 0x52)));
    assert!(agent_warn().add_modifier.contains(Modifier::BOLD));

    // UI 强调色保持 Cyan + BOLD 完全不动。
    assert_eq!(accent().fg, Some(Color::Cyan));
    assert!(accent().add_modifier.contains(Modifier::BOLD));
}

/// 工具行可变参数：**常驻柔麦黄 `#dfc17a`**，不随 hover / 展开变色，不铺底色。
#[test]
fn tool_param_is_a_steady_light_yellow() {
    let style = chat_tool_param();
    assert_eq!(style.fg, Some(Color::Rgb(0xdf, 0xc1, 0x7a)), "柔麦黄");
    assert_eq!(style.bg, None, "参数行不铺底色");
    assert!(
        !style.add_modifier.contains(Modifier::DIM),
        "参数不压暗（柔麦黄本身就是常驻标识）"
    );
    assert!(
        !style.add_modifier.contains(Modifier::UNDERLINED),
        "只有颜色，不加下划线"
    );
}

/// markdown 高亮必须是 **H1 · Crisp Slate** 阅读色板。
///
/// 断言钉死每个语义 token 的 RGB：谁把它改回 ANSI 槽位、或换成别的主题色，都立刻失败。
#[test]
fn markdown_palette_is_crisp_slate_truecolor() {
    // H1 Crisp Slate：12 枚阅读 token。
    let body = Some(Color::Rgb(0xdc, 0xe2, 0xec)); // #dce2ec
    let strong = Some(Color::Rgb(0xf5, 0xf8, 0xfc)); // #f5f8fc
    let quote = Some(Color::Rgb(0x9a, 0xa6, 0xba)); // #9aa6ba
    let comment = Some(Color::Rgb(0x78, 0x84, 0x9a)); // #78849a
    let rule = Some(Color::Rgb(0x5c, 0x66, 0x7a)); // #5c667a
    let link = Some(Color::Rgb(0x60, 0xa5, 0xfa)); // #60a5fa
    let constant = Some(Color::Rgb(0x7c, 0xc4, 0xfa)); // #7cc4fa
    let entity = Some(Color::Rgb(0xc4, 0xb5, 0xfd)); // #c4b5fd
    let keyword = Some(Color::Rgb(0xf4, 0x72, 0x7c)); // #f4727c
    let string = Some(Color::Rgb(0x7d, 0xd3, 0xc0)); // #7dd3c0
    let task_done = Some(Color::Rgb(0x4a, 0xde, 0x80)); // #4ade80
    let task_open = Some(Color::Rgb(0xf5, 0xc5, 0x42)); // #f5c542

    // 阅读正文与语法高亮：一一对应 Crisp Slate token。
    assert_eq!(md_read_body().fg, body, "正文 = #dce2ec");
    assert_eq!(md_read_body().bg, None, "正文不铺背景");
    assert!(md_read_body().add_modifier.is_empty(), "正文无额外修饰符");
    assert_eq!(code_keyword().fg, keyword, "关键字 = #f4727c");
    assert_eq!(code_string().fg, string, "字符串 = #7dd3c0");
    assert_eq!(code_number().fg, constant, "数字 = #7cc4fa");
    assert_eq!(code_type().fg, entity, "类型名 = #c4b5fd");
    assert_eq!(code_comment().fg, comment, "注释 = #78849a");
    assert_eq!(md_read_inline_code().fg, constant, "行内代码 = #7cc4fa");
    assert_eq!(
        md_read_code_block(),
        md_read_body(),
        "代码块默认字 = #dce2ec"
    );

    // 文档结构：链接与列表用链接蓝；引用用 #9aa6ba（无斜体）；标记/表格/图片用 #5c667a。
    assert_eq!(md_read_link_text().fg, link, "链接 = #60a5fa");
    assert!(
        md_read_link_text()
            .add_modifier
            .contains(Modifier::UNDERLINED)
    );
    assert_eq!(md_read_url().fg, link, "裸 URL 同链接色");
    assert_eq!(md_read_quote().fg, quote, "引用 = #9aa6ba");
    assert!(
        !md_read_quote().add_modifier.contains(Modifier::ITALIC),
        "引用不加斜体"
    );
    assert_ne!(md_read_quote().fg, rule, "引用不得使用 #5c667a 边框暗岩灰");
    assert_eq!(md_read_marker().fg, rule, "语法标记 = #5c667a");
    assert_eq!(md_read_rule().fg, rule, "水平线/表格边框 = #5c667a");
    assert_eq!(md_read_image().fg, rule, "图片说明 = #5c667a");

    // 任务复选框按状态分色（只染复选框，正文保持阅读冷岩板灰）。
    assert_eq!(md_read_task_done().fg, task_done, "已完成 = #4ade80");
    assert_eq!(md_read_task_open().fg, task_open, "未完成 = #f5c542");
    assert!(
        !md_read_task_done()
            .add_modifier
            .contains(Modifier::CROSSED_OUT),
        "已完成项不再整行加删除线"
    );

    // 行内代码 `xxx` 保持纯前景色（不铺背景）。
    assert_eq!(md_read_inline_code().bg, None, "行内代码不铺背景");

    // 列表符号是**结构强调**：用链接蓝只染符号，正文保持阅读冷岩板灰。
    assert_eq!(md_read_bullet().fg, link, "无序列表符号 = 链接蓝");
    assert_eq!(md_read_ordered().fg, link, "有序列表序号 = 链接蓝");

    // 粗体高亮雪白 `#f5f8fc`，斜体/删除线保持正文冷岩板灰 `#dce2ec`。
    assert_eq!(md_read_strong().fg, strong, "粗体 = #f5f8fc");
    assert!(md_read_strong().add_modifier.contains(Modifier::BOLD));
    assert_eq!(md_read_strong_emphasis().fg, strong, "粗斜体 = #f5f8fc");
    assert!(
        md_read_strong_emphasis()
            .add_modifier
            .contains(Modifier::BOLD | Modifier::ITALIC)
    );
    assert_eq!(md_read_emphasis().fg, body, "斜体 = #dce2ec");
    assert!(md_read_emphasis().add_modifier.contains(Modifier::ITALIC));
    assert_eq!(md_read_strikethrough().fg, body, "删除线 = #dce2ec");
    assert!(
        md_read_strikethrough()
            .add_modifier
            .contains(Modifier::CROSSED_OUT)
    );

    // 六级标题统一为同一种格式：Crisp Slate 柔紫 `#c4b5fd` + 加粗 + 下划线（无斜体）。
    for level in 1..=6 {
        let heading = md_read_heading_level(level);
        assert_eq!(heading.fg, entity, "h{level} 标题高亮色 = #c4b5fd");
        assert!(
            heading
                .add_modifier
                .contains(Modifier::BOLD | Modifier::UNDERLINED),
            "h{level} 标题加粗且带下划线"
        );
        assert!(
            !heading.add_modifier.contains(Modifier::ITALIC),
            "h{level} 标题不加斜体"
        );
        assert_eq!(
            heading,
            md_read_heading_level(1),
            "所有级别标题统一为同一种格式"
        );
    }
}

/// 编辑器高亮（prompt 编辑器 / lx 输入框）是**独立于阅读渲染**的 ANSI 语义色板。
///
/// 用户要求两者不得混用：阅读侧（`md_read_*` / `code_*`）是 Crisp Slate 固定 RGB，
/// 编辑侧（`markdown_*`）是打字时的语义分色。这里的断言把编辑侧钉死在 ANSI 槽位，
/// 并显式检查它与阅读侧不同——谁把两边再合并一次都会立刻失败。
#[test]
fn editor_palette_stays_ansi_and_independent_from_reading() {
    // 编辑侧：标题/粗体/斜体 Yellow、行内代码与删除线 LightRed、引用 LightMagenta 斜体、
    // 链接 LightBlue 下划线、URL Cyan、标记 dim、提及黄/引用三色。
    assert_eq!(markdown_heading().fg, Some(Color::Yellow));
    assert!(markdown_heading().add_modifier.contains(Modifier::BOLD));
    assert_eq!(markdown_strong().fg, Some(Color::Yellow));
    assert_eq!(markdown_emphasis().fg, Some(Color::Yellow));
    assert!(markdown_emphasis().add_modifier.contains(Modifier::ITALIC));
    assert_eq!(markdown_inline_code().fg, Some(Color::LightRed));
    assert_eq!(markdown_strikethrough().fg, Some(Color::LightRed));
    assert_eq!(markdown_quote().fg, Some(Color::LightMagenta));
    assert!(markdown_quote().add_modifier.contains(Modifier::ITALIC));
    assert_eq!(markdown_link_text().fg, Some(Color::LightBlue));
    assert_eq!(markdown_url().fg, Some(Color::Cyan));
    assert_eq!(markdown_marker().fg, muted().fg);
    assert!(markdown_marker().add_modifier.contains(Modifier::DIM));

    // 提及与各类 refer 各自一色（Remote / MCP / Skill / Subagent / External 互不撞色）。
    assert_eq!(markdown_file_mention().fg, Some(Color::Yellow));
    assert_eq!(markdown_refer_file().fg, Some(Color::LightGreen));
    assert_eq!(markdown_refer_folder().fg, Some(Color::Indexed(208)));
    assert_eq!(markdown_refer_image().fg, Some(Color::LightMagenta));
    assert_eq!(markdown_refer_skill().fg, Some(Color::Yellow));
    assert_eq!(markdown_refer_mcp().fg, Some(Color::Cyan));
    assert_eq!(markdown_refer_subagent().fg, Some(Color::LightBlue));
    assert_eq!(markdown_refer_external().fg, Some(Color::Indexed(141)));
    assert_eq!(markdown_refer_remote().fg, Some(Color::Indexed(204)));
    assert_ne!(markdown_refer_remote().fg, markdown_refer_mcp().fg);
    assert_ne!(markdown_refer_remote().fg, markdown_refer_file().fg);
    assert_eq!(user_ref_remote().fg, markdown_refer_remote().fg);
    assert_eq!(markdown_short_ref().fg, Some(Color::Indexed(141)));

    // 模板块预设字段标签：8 个字段各一种 ANSI/256 前景、不铺背景、两两不同、无 truecolor、不加粗。
    let field_styles: Vec<Style> = TemplateFieldKind::ALL
        .into_iter()
        .map(template_field)
        .collect();
    // 与既有语义色必须互不撞色（见 `style/markdown.rs` 中 `template_field` 注释）。
    let reserved = [
        Color::Yellow,
        Color::Cyan,
        Color::LightRed,
        Color::LightGreen,
        Color::LightBlue,
        Color::LightMagenta,
        Color::Indexed(208),
        Color::Indexed(218),
        Color::Indexed(141),
    ];
    for (index, kind) in TemplateFieldKind::ALL.into_iter().enumerate() {
        let style = field_styles[index];
        assert!(
            !matches!(style.fg, Some(Color::Rgb(..))),
            "预设字段标签不得使用 truecolor：{:?}",
            style.fg
        );
        assert_eq!(style.bg, None, "预设字段标签不得铺背景色");
        assert!(
            !style.add_modifier.contains(Modifier::BOLD),
            "预设字段标签不得加粗"
        );
        let fg = style.fg.expect("预设字段标签必须有前景色");
        assert!(
            matches!(fg, Color::Indexed(_)),
            "预设字段标签必须使用 256 色槽位：{fg:?}"
        );
        // 结构符（`- ` 与 `:`/`：`）与字段名共用前景色，不铺背景、不加粗。
        let marker = template_field_marker(kind);
        assert_eq!(marker.fg, Some(fg), "结构符与字段名同前景色");
        assert_eq!(marker.bg, None, "结构符不得铺背景色");
        assert!(
            !marker.add_modifier.contains(Modifier::BOLD),
            "结构符不得加粗"
        );
        for clash in reserved {
            assert_ne!(fg, clash, "预设字段标签不得与既有语义色撞色：{clash:?}");
        }
        for other in &field_styles[index + 1..] {
            assert_ne!(
                style.fg, other.fg,
                "预设字段配色必须两两不同（第 {index} 项撞色）"
            );
        }
    }

    // 模板块与补充块命令名：全部使用固定 256 色前景 + 加粗、不铺背景色，无 truecolor。
    let command_cases = [
        (
            "Add",
            template_command(Some(SlashCommandId::Add)),
            Color::Indexed(71),
        ),
        (
            "Bug",
            template_command(Some(SlashCommandId::Bug)),
            Color::Indexed(210),
        ),
        (
            "Refactor",
            template_command(Some(SlashCommandId::Refactor)),
            Color::Indexed(213),
        ),
        (
            "Common",
            template_command(Some(SlashCommandId::Common)),
            Color::Indexed(75),
        ),
        (
            "Style",
            template_command(Some(SlashCommandId::Style)),
            Color::Indexed(183),
        ),
        ("Custom", template_command(None), Color::Indexed(159)),
        ("Supple", supple_command(), Color::Indexed(219)),
    ];
    for (label, style, expected_fg) in command_cases {
        assert_eq!(style.fg, Some(expected_fg), "{label} 命令前景");
        assert_eq!(style.bg, None, "{label} 命令不铺背景");
        assert!(
            style.add_modifier.contains(Modifier::BOLD),
            "{label} 命令加粗"
        );
    }

    // Refactor / 自定义 None / supple_command 三者前景色必须互不撞色。
    let refactor = template_command(Some(SlashCommandId::Refactor));
    let custom = template_command(None);
    let supple = supple_command();
    assert_ne!(refactor.fg, custom.fg);
    assert_ne!(refactor.fg, supple.fg);
    assert_ne!(custom.fg, supple.fg);

    // 两边独立：编辑侧不得出现 Crisp Slate 的任意 truecolor（含 fg 与 bg）；阅读侧不得回到 ANSI 槽位。
    let field_marker_styles = TemplateFieldKind::ALL
        .into_iter()
        .map(template_field_marker);
    let command_styles = command_cases.into_iter().map(|(_, style, _)| style);
    let editor = [
        markdown_heading(),
        markdown_heading_marker(),
        markdown_strong(),
        markdown_emphasis(),
        markdown_inline_code(),
        markdown_strikethrough(),
        markdown_bullet(),
        markdown_ordered(),
        markdown_task_open(),
        markdown_task_done(),
        markdown_code_block(),
        markdown_quote(),
        markdown_link_text(),
        markdown_url(),
        markdown_file_mention(),
        markdown_refer_file(),
        markdown_refer_folder(),
        markdown_refer_image(),
        markdown_short_ref(),
        markdown_marker(),
    ]
    .into_iter()
    .chain(field_styles)
    .chain(field_marker_styles)
    .chain(command_styles)
    .collect::<Vec<_>>();
    for style in editor {
        assert!(
            !matches!(style.fg, Some(Color::Rgb(..))),
            "编辑器高亮前景不得使用 truecolor：{:?}",
            style.fg
        );
        assert!(
            !matches!(style.bg, Some(Color::Rgb(..))),
            "编辑器高亮背景不得使用 truecolor：{:?}",
            style.bg
        );
    }
    let reading = [
        md_read_body(),
        md_read_marker(),
        md_read_strong(),
        md_read_strong_emphasis(),
        md_read_emphasis(),
        md_read_strikethrough(),
        md_read_inline_code(),
        md_read_code_block(),
        md_read_quote(),
        md_read_link_text(),
        md_read_url(),
        md_read_bullet(),
        md_read_ordered(),
        md_read_task_done(),
        md_read_task_open(),
        md_read_rule(),
        md_read_image(),
        md_read_heading_level(1),
        code_keyword(),
        code_string(),
        code_number(),
        code_type(),
        code_comment(),
    ];
    for style in reading {
        assert!(
            matches!(style.fg, Some(Color::Rgb(..))),
            "阅读渲染不得回到 ANSI 槽位：{:?}",
            style.fg
        );
    }
}

/// 步骤侧柔化 H1 结构色与 markdown 的 Crisp Slate 阅读色板 **100% 不相交**：
/// 8 枚柔化 H1 步骤/状态色不得出现在任何 markdown 阅读或编辑器 token 上，反之亦然。
#[test]
fn markdown_palette_is_disjoint_from_chat_steps() {
    let step_colors = [
        chat_step_mark_running().fg,
        chat_step_mark_done().fg,
        chat_step_mark_alive().fg,
        chat_step_label_running().fg,
        chat_step_label_done().fg,
        chat_tool_verb().fg,
        chat_tool_verb_running().fg,
        chat_tool_param().fg,
        chat_step_mark_done_thinking(true).fg,
        chat_step_mark_done_thinking(false).fg,
        chat_system_event().fg,
        agent_ok().fg,
        agent_fail().fg,
        agent_warn().fg,
    ];
    assert!(
        step_colors
            .iter()
            .all(|color| matches!(color, Some(Color::Rgb(..)))),
        "步骤结构色必须全部是 TrueColor RGB：{step_colors:?}"
    );

    let markdown_tokens = [
        ("正文", md_read_body()),
        ("粗体", md_read_strong()),
        ("引用", md_read_quote()),
        ("注释", code_comment()),
        ("标记/边框", md_read_rule()),
        ("链接文字", md_read_link_text()),
        ("URL", md_read_url()),
        ("列表符号", md_read_bullet()),
        ("行内代码", md_read_inline_code()),
        ("数字", code_number()),
        ("标题", md_read_heading_level(1)),
        ("类型名", code_type()),
        ("关键字", code_keyword()),
        ("字符串", code_string()),
        ("任务完成", md_read_task_done()),
        ("任务待办", md_read_task_open()),
        ("提及", markdown_file_mention()),
    ];
    for (label, style) in markdown_tokens {
        assert!(
            !step_colors.contains(&style.fg),
            "markdown 的 {label} 不得复用步骤结构色：{:?}",
            style.fg
        );
    }
}

/// 四类步骤（正文 / 思考 / 工具 / 系统事件）的配色必须**两两可辨**。
///
/// - 正文 = Crisp Slate 阅读正文冷岩板灰 `#dce2ec`（`md_read_body()`），与正文文字同色；
/// - 思考 = 折叠柔紫粉 `#a6748a` / 展开柔玫瑰粉 `#d48aa8`；
/// - 工具 = 柔翠绿 `#56b88e`；
/// - 系统事件 = 柔青蓝 `#5ca8cc`。
#[test]
fn step_roles_use_distinct_colors() {
    let body_fg = md_read_body().fg;
    assert_eq!(body_fg, Some(Color::Rgb(0xdc, 0xe2, 0xec)));
    // 正文：使用 Crisp Slate 正文冷岩板灰，运行/完成只差字重。
    assert_eq!(
        chat_step_mark_running_body().fg,
        body_fg,
        "正文方块的运行态使用 Crisp Slate 正文冷岩板灰"
    );
    assert_eq!(
        chat_step_mark_done_body().fg,
        body_fg,
        "正文方块的完成态同上"
    );
    assert_eq!(chat_step_label_running_body().fg, body_fg);
    assert_eq!(chat_step_label_done_body().fg, body_fg);
    assert_eq!(
        chat_user_text_with(chat_user_bg()),
        md_read_body().patch(chat_user_bg()),
        "用户消息纯文本复用 Crisp Slate 正文冷岩板灰并保留底色"
    );
    assert!(
        chat_step_mark_running_body()
            .add_modifier
            .contains(Modifier::BOLD),
        "正文方块运行中加粗"
    );
    assert!(
        !chat_step_mark_done_body()
            .add_modifier
            .contains(Modifier::BOLD),
        "正文方块完成去加粗"
    );

    // 思考：折叠态柔紫粉 #a6748a、展开柔玫瑰粉 #d48aa8；鼠标悬停不再改变颜色。
    for (label, folded, expanded) in [
        (
            "思考方块",
            chat_step_mark_running_thinking(false),
            chat_step_mark_running_thinking(true),
        ),
        (
            "思考方块完成",
            chat_step_mark_done_thinking(false),
            chat_step_mark_done_thinking(true),
        ),
        (
            "思考标题运行中",
            chat_step_label_running_thinking(false),
            chat_step_label_running_thinking(true),
        ),
        (
            "思考标题完成",
            chat_step_label_done_thinking(false),
            chat_step_label_done_thinking(true),
        ),
    ] {
        assert_eq!(
            folded.fg,
            Some(Color::Rgb(0xa6, 0x74, 0x8a)),
            "{label}折叠态用柔紫粉 #a6748a"
        );
        assert_ne!(folded.fg, muted().fg, "{label}折叠态不得退回无色相的灰");
        assert_eq!(
            expanded.fg,
            Some(Color::Rgb(0xd4, 0x8a, 0xa8)),
            "{label}展开态升为柔玫瑰粉 #d48aa8"
        );
    }
    assert_eq!(
        chat_step_mark_running().fg,
        Some(Color::Rgb(0x56, 0xb8, 0x8e)),
        "工具方块用柔翠绿 #56b88e"
    );

    // 全部步骤角色互不同色。
    let thinking_expanded = chat_step_mark_done_thinking(true).fg;
    let thinking_folded = chat_step_mark_done_thinking(false).fg;
    let tool = chat_step_mark_done().fg;
    let body = chat_step_mark_done_body().fg;
    let system = chat_system_event().fg;
    let roles = [body, thinking_folded, thinking_expanded, tool, system];
    for left in 0..roles.len() {
        for right in left + 1..roles.len() {
            assert_ne!(roles[left], roles[right], "步骤角色色不得重叠: {roles:?}");
        }
    }
}

/// loading 的扫描高亮色必须按 `Native Agent` 标签的 4 档渐变循环、且加粗。
///
/// 对话框上方已无方块，但「颜色取自 Native 入口标签」这条要求仍在——把循环表与
/// 标签的**实际取色**直接对齐，谁改了标签渐变两边会一起失败。
#[test]
fn loading_scan_cycles_native_agent_label_colors() {
    let cycle = crate::ui::text::agent::native_label_cycle();
    assert_eq!(cycle, &[218u8, 182, 153, 117], "4 档循环");

    // 与标签逐字符取色对账（去重、保持出现顺序）。
    let label = crate::ui::text::LX_ENTRY_NATIVE;
    let length = label.chars().count();
    let mut seen: Vec<u8> = Vec::new();
    for position in 0..length {
        let Some(Color::Indexed(index)) =
            lx_entry_label_style(LxEntry::Native, position, length, false).fg
        else {
            panic!("标签取色必须是 256 色槽位");
        };
        if !seen.contains(&index) {
            seen.push(index);
        }
    }
    assert_eq!(cycle, seen.as_slice(), "循环表 == 标签实际取色序列");

    for (phase, expected) in cycle.iter().enumerate() {
        let style = chat_loading_scan(phase);
        assert_eq!(style.fg, Some(Color::Indexed(*expected)), "第 {phase} 档");
        assert!(style.add_modifier.contains(Modifier::BOLD), "扫描高亮加粗");
    }
    assert_eq!(
        chat_loading_scan(cycle.len()),
        chat_loading_scan(0),
        "循环取模"
    );
}

#[test]
fn tab_ask_marker_preserves_tab_background_and_uses_distinct_foreground() {
    let expected_fg = Color::Rgb(0xde, 0x8f, 0x54);
    let active = selected_item().patch(tab_ask_marker());
    assert_eq!(active.bg, Some(Color::Cyan), "激活标签保留青底");
    assert_eq!(
        active.fg,
        Some(expected_fg),
        "符号对齐 lx 工具 loading 柔琥珀黄前景"
    );

    let hovered = selection().patch(tab_ask_marker());
    assert_eq!(hovered.bg, Some(Color::Indexed(240)), "悬停标签保留深灰底");
    assert_eq!(hovered.fg, Some(expected_fg));

    let inactive = muted().patch(tab_ask_marker());
    assert_eq!(inactive.bg, None, "未激活标签不额外铺底");
    assert_eq!(inactive.fg, Some(expected_fg));
    assert!(inactive.sub_modifier.contains(Modifier::DIM));
}

#[test]
fn pasted_chip_and_bg_provide_distinct_foreground_and_background_per_kind() {
    use crate::app::paste::FoldedKind;

    let text_chip = pasted_chip(&FoldedKind::Text);
    assert_eq!(text_chip.fg, Some(Color::Yellow));
    assert_eq!(text_chip.bg, Some(Color::Indexed(236)));
    assert!(text_chip.add_modifier.contains(Modifier::BOLD));
    assert_eq!(pasted_bg(&FoldedKind::Text).bg, Some(Color::Indexed(236)));

    let code_chip = pasted_chip(&FoldedKind::Code);
    assert_eq!(code_chip.fg, Some(Color::Cyan));
    assert_eq!(code_chip.bg, Some(Color::Indexed(23)));
    assert!(code_chip.add_modifier.contains(Modifier::BOLD));
    assert_eq!(pasted_bg(&FoldedKind::Code).bg, Some(Color::Indexed(23)));

    let log_chip = pasted_chip(&FoldedKind::Log);
    assert_eq!(log_chip.fg, Some(Color::LightGreen));
    assert_eq!(log_chip.bg, Some(Color::Indexed(22)));
    assert!(log_chip.add_modifier.contains(Modifier::BOLD));
    assert_eq!(pasted_bg(&FoldedKind::Log).bg, Some(Color::Indexed(22)));

    // 自定义项按配置色板着色；已删除自定义项回退中性灰底。
    let custom = vec![crate::config::paste::CustomPasteItem {
        name: "sql".into(),
        color: crate::config::paste::PasteItemColor::Purple,
    }];
    let sql_kind = FoldedKind::Custom("sql".into());
    let sql_chip = pasted_chip_with(&sql_kind, &custom);
    assert_eq!(sql_chip.fg, Some(Color::LightMagenta));
    assert_eq!(sql_chip.bg, Some(Color::Indexed(53)));
    assert_eq!(
        pasted_bg_with(&sql_kind, &custom).bg,
        Some(Color::Indexed(53))
    );

    let deleted_kind = FoldedKind::Custom("deleted".into());
    let deleted_chip = pasted_chip_with(&deleted_kind, &custom);
    assert_eq!(deleted_chip.fg, Some(Color::Indexed(250)));
    assert_eq!(deleted_chip.bg, Some(Color::Indexed(238)));
    assert_eq!(
        pasted_bg_with(&deleted_kind, &custom).bg,
        Some(Color::Indexed(238))
    );
}

#[test]
fn lx_input_rule_uses_explicit_fg_muted_gray_without_dim() {
    let rule = lx_input_rule();
    assert_eq!(rule.fg, Some(Color::Rgb(0x7d, 0x85, 0x90)));
    assert_eq!(rule.bg, None);
    assert!(!rule.add_modifier.contains(Modifier::DIM));
}

#[test]
fn template_commands_and_fields_have_transparent_background_and_ansi_256_fg() {
    for kind in TemplateFieldKind::ALL {
        let style = template_field(kind);
        assert!(
            matches!(style.fg, Some(Color::Indexed(16..=255))),
            "template_field({kind:?}) 必须保留 ANSI-256 前景，实际 {:?}",
            style.fg
        );
        assert_eq!(
            style.bg, None,
            "template_field({kind:?}) 不得铺背景色，实际 {:?}",
            style.bg
        );
        assert_eq!(
            template_field_marker(kind),
            style,
            "template_field_marker({kind:?}) 与字段名共享纯前景样式"
        );
    }

    let commands: [(&str, Style); 7] = [
        ("Add", template_command(Some(SlashCommandId::Add))),
        ("Bug", template_command(Some(SlashCommandId::Bug))),
        ("Refactor", template_command(Some(SlashCommandId::Refactor))),
        ("Common", template_command(Some(SlashCommandId::Common))),
        ("Style", template_command(Some(SlashCommandId::Style))),
        ("None", template_command(None)),
        ("Supple", supple_command()),
    ];
    for (label, style) in commands {
        assert!(
            matches!(style.fg, Some(Color::Indexed(16..=255))),
            "command({label}) 必须保留 ANSI-256 前景，实际 {:?}",
            style.fg
        );
        assert_eq!(
            style.bg, None,
            "command({label}) 不得铺背景色，实际 {:?}",
            style.bg
        );
        assert!(
            style.add_modifier.contains(Modifier::BOLD),
            "command({label}) 必须保持加粗"
        );
    }
}

#[test]
fn chat_summary_expanded_bg_uses_indexed_235_distinct_from_user_bg() {
    let summary_bg = chat_summary_expanded_bg();
    assert_eq!(summary_bg.fg, None);
    assert_eq!(summary_bg.bg, Some(Color::Indexed(235)));
    assert!(summary_bg.add_modifier.is_empty());
    assert!(summary_bg.sub_modifier.is_empty());
    assert_ne!(
        summary_bg.bg,
        chat_user_bg().bg,
        "大折叠展开底色不得与普通用户消息底色重合"
    );
}
