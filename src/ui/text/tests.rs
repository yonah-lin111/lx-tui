//! 单元测试；仅测试构建编译。

use super::*;
use crate::app::markdown::BlockCommandId;
use crate::app::state::WorkspaceIdentity;
use crate::tiling::PaneId;

#[test]
fn ellipsize_keeps_text_within_limit() {
    assert_eq!(ellipsize("abc", 3), "abc");
    assert_eq!(ellipsize("abc", 5), "abc");
}

#[test]
fn user_visible_labels_are_clean_ascii() {
    // 用户可见文案禁止 Unicode 替换字符（U+FFFD），且不得为空。
    for label in [
        PROMPT_MODE_LIST_LABEL,
        PROMPT_MODE_EDIT_LABEL,
        PROMPT_TREE_EMPTY,
        PROMPT_TREE_NO_MATCHES,
        PROMPT_TREE_SEARCH_PLACEHOLDER,
        PROMPT_TEMP_PROMPT_LABEL,
        PROMPT_SECTION_TMP,
        PROMPT_SECTION_SAVED,
        MODAL_CLOSE,
        SAVE_DRAFT_TITLE,
        SAVE_DRAFT_ROOT,
        SAVE_DRAFT_NEW_FOLDER,
        PROMPT_DEFAULT_NAME,
        PROMPT_FOLDER_DEFAULT_NAME,
        MENU_PROMPT_NEW_PROMPT,
        MENU_PROMPT_NEW_FOLDER,
        MENU_PROMPT_NEW_SUBFOLDER,
        MENU_PROMPT_EDIT,
        MENU_PROMPT_RENAME,
        MENU_PROMPT_COPY,
        MENU_PROMPT_DELETE,
        TRUST_WORKSPACE_TITLE,
        TRUST_WORKSPACE_QUESTION,
        BUTTON_TRUST,
        BUTTON_DONT_TRUST,
        TRUST_CONSOLE_HEADING,
        TRUST_CONSOLE_SAFETY,
        TRUST_CONSOLE_HINT,
        TRUST_CONSOLE_PROMPT_HINT,
        TRUST_CONSOLE_PROMPT_HINT,
        TRUST_OPTION_YES,
        TRUST_OPTION_NO,
        TRUST_CONSOLE_FOOTER,
        TRUST_REFUSED_MESSAGE,
        TOAST_CREATE_CANCELLED,
        TOAST_SYNC_CANCELLED,
        MENU_TITLE_PROMPT,
        MENU_TITLE_FOLDER,
        MENU_TITLE_PROMPT_TREE,
        MENU_TITLE_TODO_ITEM,
        MENU_TITLE_TODO_BLANK,
        MENU_TODO_UNBIND_PROMPT,
        TOAST_TODO_PROMPT_UNAVAILABLE,
        TOAST_TODO_PROMPT_WORKSPACE_CLOSED,
        AGENT_NO_TITLE,
        MENU_AGENT_EDIT_TITLE,
        MENU_AGENT_UNBIND_RECENT,
        MENU_CONFIRM_UNBIND,
        MENU_AGENT_REMOVE_TITLE,
        MENU_CONFIRM_REMOVE_TITLE,
        MENU_AGENT_CLOSE,
        MENU_AGENT_NEW,
        MENU_TITLE_AGENTS,
        NEW_AGENT_TITLE,
        NEW_AGENT_SEARCH,
        NEW_AGENT_EMPTY,
        NEW_AGENT_NO_MATCH,
        TOAST_AGENT_LAUNCH_FAILED,
        AGENT_TITLE_PLACEHOLDER,
        CONFIRM_DELETE_PAGE_TITLE,
        RENAME_PROMPT_TITLE,
        RENAME_FOLDER_TITLE,
        BLOCK_PANEL_TITLE,
        MENTION_PANEL_TITLE,
        MENTION_TAB_FILES,
        MENTION_TAB_REF_DIR,
        MENTION_REF_DIR_EMPTY,
        LX_MENTION_LOADING,
        LX_MENTION_EMPTY,
        LX_HISTORY_LOADING,
        LX_SESSION_LOADING,
        LX_SLASH_PANEL_FOOTER,
        LX_HISTORY_PANEL_FOOTER,
        LX_REWIND_PANEL_FOOTER,
        LX_PASTE_PANEL_FOOTER,
        LX_REFER_PANEL_FOOTER,
        LX_MENTION_FOOTER_FILES,
        LX_MENTION_FOOTER_REF_DIR,
        TODO_TYPE_PANEL_TITLE,
        TODO_TYPE_PANEL_TAB_ALL,
        TODO_TYPE_PANEL_TAB_BUILTIN,
        TODO_TYPE_PANEL_TAB_CUSTOM,
        TODO_TYPE_PANEL_FOOTER,
        TODO_TYPE_PANEL_EMPTY,
        TODO_TYPE_PANEL_BUILTIN,
        TODO_TYPE_PANEL_CUSTOM,
        SLASH_PANEL_TITLE,
        LX_SLASH_PANEL_TITLE,
        MENU_TITLE_PASTE_WRAP,
        MENU_FOLD_AS_TEXT,
        MENU_FOLD_AS_CODE,
        MENU_FOLD_AS_LOG,
        MENU_TITLE_PASTE_TAG,
        MENU_UNWRAP_PASTE_TAG,
        WORKSPACE_REMOTE_ICON,
        NEW_WORKSPACE_TAB_LOCAL,
        NEW_WORKSPACE_TAB_REMOTE,
        PROMPT_REMOTE_PREFIX,
        REMOTE_OPENED_TAG,
        BUTTON_OPEN,
        MENU_RECONNECT_REMOTE,
        MENU_COPY_REMOTE_TARGET,
        PANE_REMOTE_CONNECTING_SUFFIX,
        PANE_REMOTE_DISCONNECTED_SUFFIX,
        move_ws::LX_MOVE_COMMAND_DESC,
        move_ws::LX_MOVE_PANEL_TITLE,
        move_ws::LX_MOVE_TAB_SWITCHED,
        move_ws::LX_MOVE_TAB_WORKSPACES,
        move_ws::LX_MOVE_SECTION_ACTIVE,
        move_ws::LX_MOVE_SECTION_HISTORY,
        move_ws::LX_MOVE_CURRENT_SUFFIX,
        move_ws::LX_MOVE_LOADING,
        move_ws::LX_MOVE_EMPTY_SWITCHED,
        move_ws::LX_MOVE_EMPTY_WORKSPACES,
        move_ws::LX_MOVE_NO_MATCHES,
        move_ws::LX_MOVE_PANEL_FOOTER,
        move_ws::LX_MOVE_NO_SESSION,
        move_ws::LX_MOVE_BUSY,
        move_ws::LX_MOVE_ALREADY_THERE,
        move_ws::LX_MOVE_CANCELLED,
        move_ws::LX_MOVE_NOTICE_TITLE,
    ] {
        assert!(!label.is_empty(), "文案不得为空");
        assert!(!label.contains('\u{fffd}'), "文案禁止替换字符: {label}");
        assert!(
            label.chars().all(|ch| ch.width().unwrap_or(0) <= 1),
            "TUI 文案统一为英文与单宽符号，不得含中文或宽字符: {label:?}"
        );
    }
    assert_eq!(WORKSPACE_REMOTE_ICON.width(), 1);
    assert_eq!(
        confirm_delete_page_question("Page 1"),
        "delete page \"Page 1\"?"
    );
}

#[test]
fn ellipsize_marks_truncation() {
    assert_eq!(ellipsize("Copied to clipboard", 5), "Copi…");
    assert_eq!(ellipsize("abc", 1), "…");
    assert_eq!(ellipsize("abc", 0), "");
}

#[test]
fn ellipsize_middle_keeps_head_and_tail() {
    assert_eq!(ellipsize_middle("abcdefgh", 8), "abcdefgh");
    assert_eq!(ellipsize_middle("abcdefgh", 9), "abcdefgh");
    assert_eq!(ellipsize_middle("abcdefgh", 5), "ab…gh");
    assert_eq!(ellipsize_middle("abcdefgh", 4), "ab…h");
    assert_eq!(ellipsize_middle("abcdefgh", 1), "…");
    assert_eq!(ellipsize_middle("abcdefgh", 0), "");
}

#[test]
fn ellipsize_middle_measures_display_width() {
    // 4 个 CJK 字符 = 8 列；预算 5 列：保留首 2 列 + `…` + 尾 2 列。
    assert_eq!(ellipsize_middle("中文路径", 5), "中…径");
    // 预算 4 列：尾预算 1 列放不下宽字符，省略尾部。
    assert_eq!(ellipsize_middle("中文路径", 4), "中…");
    // 零宽字符不占列宽。
    assert_eq!(ellipsize_middle("a\u{200b}bcdef", 5), "a\u{200b}b…ef");
}

#[test]
fn compact_path_middle_keeps_trailing_segments_before_ellipsizing_leaf() {
    assert_eq!(compact_path_middle("~/Desktop", 36), "~/Desktop");
    assert_eq!(
        compact_path_middle("~/projects/agent/lx-tui", 36),
        "~/projects/agent/lx-tui"
    );
    // 足够放末三段时保留末三段，收窄后再逐级减少末尾段数。
    assert_eq!(
        compact_path_middle("~/projects/agent/lx-tui/src/ui", 20),
        "~/…/lx-tui/src/ui"
    );
    assert_eq!(
        compact_path_middle("~/projects/agent/lx-tui/src/ui", 14),
        "~/…/src/ui"
    );
    // 单段超长 worktree 名超过 36 列：保留 `~/…/` 并对末段目录名中间省略，不浪费宽度给 `~/projects/agent/`。
    let wt = "~/projects/agent/lx-tui/.worktrees/lx-hook-tools-write-cwd-and-panel-path";
    let compacted = compact_path_middle(wt, 36);
    assert!(compacted.width() <= 36, "{compacted:?}");
    assert!(compacted.starts_with("~/…/lx-hook-tools"), "{compacted:?}");
    assert!(compacted.ends_with("panel-path"), "{compacted:?}");
    // 极窄宽度回退到整串中间省略，且严守列宽上限。
    let tiny = compact_path_middle(wt, 6);
    assert!(tiny.width() <= 6, "{tiny:?}");
    assert!(tiny.contains('…'), "{tiny:?}");
}

#[test]
fn block_command_text_covers_all_commands() {
    assert_eq!(
        block_command_text(BlockCommandId::Heading(3)),
        ("Heading 3".to_string(), "###".to_string())
    );
    assert_eq!(
        block_command_text(BlockCommandId::UnorderedList),
        ("Bullet List".to_string(), "-".to_string())
    );
    assert_eq!(
        block_command_text(BlockCommandId::TaskList),
        ("Task List".to_string(), "- [ ]".to_string())
    );
    assert_eq!(
        block_command_text(BlockCommandId::OrderedList),
        ("Numbered List".to_string(), "1.".to_string())
    );
    assert_eq!(
        block_command_text(BlockCommandId::Quote),
        ("Quote".to_string(), ">".to_string())
    );
    assert_eq!(
        block_command_text(BlockCommandId::CodeBlock),
        ("Code Block".to_string(), "```".to_string())
    );
    assert_eq!(
        block_command_text(BlockCommandId::Table),
        ("Table".to_string(), "|  |  |".to_string())
    );
}

#[test]
fn wrap_breaks_at_spaces_within_display_width() {
    assert_eq!(
        wrap("delete folder \"New folder\" and its contents?", 38),
        vec!["delete folder \"New folder\" and its", "contents?"]
    );
    assert_eq!(wrap("close \"a\"?", 40), vec!["close \"a\"?"]);
    assert_eq!(wrap("", 10), vec![String::new()]);
}

#[test]
fn wrap_hard_breaks_overlong_words_by_character() {
    assert_eq!(wrap("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
    // 宽字符按两列计：每行 2 个字符（4 列）。
    assert_eq!(wrap("字字字字字", 4), vec!["字字", "字字", "字"]);
}

#[test]
fn workspace_menu_copy_is_ws_abbreviated_english() {
    assert_eq!(MENU_NEW_TERMINAL, "New terminal");
    assert_eq!(MENU_OPEN_PROMPT, "Open prompt");
    assert_eq!(MENU_SWITCH_TO_WORKSPACE_CWD, "Switch to ws path");
    assert_eq!(MENU_SYNC_WS_TO_TERMINAL_CWD, "Sync ws to terminal path");
    assert_eq!(MENU_CONFIRM_CLOSE, "Confirm close");
    assert_eq!(MENU_CONFIRM_DELETE, "Confirm delete");
    assert_eq!(
        MENU_CONFIRM_SWITCH_TO_WORKSPACE_CWD,
        "Confirm switch to ws path"
    );
    assert_eq!(
        MENU_CONFIRM_SYNC_WS_TO_TERMINAL_CWD,
        "Confirm sync ws to terminal path"
    );
}

/// 选区折叠与折叠芯片解包右键菜单不得复用粘贴措辞。
#[test]
fn selection_and_chip_menu_labels_avoid_paste_wording() {
    for label in [
        MENU_TITLE_PASTE_WRAP,
        MENU_FOLD_AS_TEXT,
        MENU_FOLD_AS_CODE,
        MENU_FOLD_AS_LOG,
        MENU_TITLE_PASTE_TAG,
        MENU_UNWRAP_PASTE_TAG,
    ] {
        assert!(
            !label.to_ascii_lowercase().contains("paste"),
            "右键菜单文案不得包含 paste: {label:?}"
        );
    }
}

/// Agents 归属标签固定 `[T{n} P{m}]`，入参为 0 基，展示为 1 基。
#[test]
fn agent_location_and_menu_labels_are_stable() {
    assert_eq!(agent_location(0, 0), "[T1 P1]");
    assert_eq!(agent_location(2, 3), "[T3 P4]");
    assert_eq!(AGENT_NO_TITLE, "(no title)");
    assert_eq!(MENU_AGENT_EDIT_TITLE, "Edit title");
    assert_eq!(MENU_AGENT_UNBIND_RECENT, "Unbind recent");
    assert_eq!(MENU_CONFIRM_UNBIND, "Confirm unbind");
    assert_eq!(MENU_AGENT_REMOVE_TITLE, "Remove title");
    assert_eq!(MENU_CONFIRM_REMOVE_TITLE, "Confirm remove title");
    assert_eq!(MENU_AGENT_CLOSE, "Close");
    assert_eq!(MENU_AGENT_NEW, "New agent");
    assert_eq!(MENU_TITLE_AGENTS, "Agents");
    assert_eq!(NEW_AGENT_TITLE, "New agent");
    assert_eq!(NEW_AGENT_SEARCH, "search agents");
    assert_eq!(NEW_AGENT_EMPTY, "No coding agents installed");
    assert_eq!(NEW_AGENT_NO_MATCH, "No matching agents");
    assert_eq!(TOAST_AGENT_LAUNCH_FAILED, "Failed to start agent");
    assert_eq!(RENAME_AGENT_TITLE, "Edit title");
    assert_eq!(AGENT_TITLE_PLACEHOLDER, "title or pick recent");
}

#[test]
fn pane_title_prefers_osc_then_cwd_label_then_id() {
    let id = PaneId::alloc();
    assert_eq!(
        pane_title(id, Some("Claude Code"), Some("lx-tui")),
        "Claude Code"
    );
    assert_eq!(pane_title(id, Some("  "), Some("lx-tui")), "lx-tui");
    assert_eq!(pane_title(id, None, Some("")), format!("pane {}", id.raw()));
    assert_eq!(pane_title(id, None, None), format!("pane {}", id.raw()));
}

#[test]
fn ui_icons_are_single_width_and_non_pua() {
    use unicode_width::UnicodeWidthStr;

    assert_eq!(MENTION_DIR_ICON.width(), 1, "目录图标必须严格占用 1 列宽");
    assert_eq!(MENTION_FILE_ICON.width(), 1, "文件图标必须严格占用 1 列宽");
    assert_ne!(
        MENTION_DIR_ICON, MENTION_FILE_ICON,
        "目录与文件图标必须不同"
    );

    assert_eq!(TAB_ITEM_ICON.width(), 1, "Tab 图标必须严格占用 1 列宽");
    assert_eq!(
        INPUT_PREFIX_ICON.width(),
        1,
        "输入框前缀图标必须严格占用 1 列宽"
    );
    assert_eq!(
        WORKSPACE_ITEM_ICON.width(),
        1,
        "工作区条目标识必须严格占用 1 列宽"
    );

    for (name, icon) in [
        ("MENTION_DIR_ICON", MENTION_DIR_ICON),
        ("MENTION_FILE_ICON", MENTION_FILE_ICON),
        ("TAB_ITEM_ICON", TAB_ITEM_ICON),
        ("WORKSPACE_ITEM_ICON", WORKSPACE_ITEM_ICON),
    ] {
        for ch in icon.chars() {
            let cp = ch as u32;
            let is_pua = (0xE000..=0xF8FF).contains(&cp)
                || (0xF0000..=0xFFFFD).contains(&cp)
                || (0x100000..=0x10FFFD).contains(&cp);
            assert!(
                !is_pua,
                "{name} 包含私有区(PUA)字符 U+{cp:04X}，在未安装专用字体的终端中会乱码"
            );
        }
    }
}

#[test]
fn prompt_button_icons_are_single_width_and_non_pua() {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

    // 按钮标签形如 `[x]`，只允许两种形态，不得混写：
    // 1. 单个非 PUA 图标字符，严格 1 列宽；
    // 2. 纯 `a-z` 英文单词（`[pin]` / `[unpin]` / `[refDir]` / `[tmp]`）。
    for (name, label) in [
        ("PROMPT_UNDO_LABEL", PROMPT_UNDO_LABEL),
        ("PROMPT_REDO_LABEL", PROMPT_REDO_LABEL),
        ("PROMPT_MODE_LIST_LABEL", PROMPT_MODE_LIST_LABEL),
        ("PROMPT_MODE_EDIT_LABEL", PROMPT_MODE_EDIT_LABEL),
        ("TEMPLATE_BUTTON_COPY", TEMPLATE_BUTTON_COPY),
        ("TEMPLATE_BUTTON_CLEAN", TEMPLATE_BUTTON_CLEAN),
        ("TEMPLATE_BUTTON_DEL", TEMPLATE_BUTTON_DEL),
    ] {
        let mut chars = label.chars();
        assert_eq!(chars.next(), Some('['), "{name} 左括号");
        let icon = chars.next().expect("图标字符");
        assert_eq!(chars.next(), Some(']'), "{name} 右括号");
        assert_eq!(chars.next(), None, "{name} 只含一个图标字符");
        assert_eq!(
            icon.width(),
            Some(1),
            "{name} 图标 {icon:?} 必须严格 1 列宽"
        );
        let cp = icon as u32;
        let is_pua = (0xE000..=0xF8FF).contains(&cp)
            || (0xF0000..=0xFFFFD).contains(&cp)
            || (0x100000..=0x10FFFD).contains(&cp);
        assert!(!is_pua, "{name} 图标 {icon:?} 位于私有区，终端会乱码");
    }

    // 单词形态：方括号内全部为 ASCII 字母，不含图标、不含空白。
    for (name, label) in [
        ("PROMPT_UNPINNED_LABEL", PROMPT_UNPINNED_LABEL),
        ("PROMPT_PINNED_LABEL", PROMPT_PINNED_LABEL),
        ("PROMPT_TEMP_PROMPT_LABEL", PROMPT_TEMP_PROMPT_LABEL),
        ("PROMPT_FOLDERS_LABEL", PROMPT_FOLDERS_LABEL),
    ] {
        let inner = label
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .unwrap_or_else(|| panic!("{name} 必须形如 [word]: {label:?}"));
        assert!(!inner.is_empty(), "{name} 单词不得为空");
        assert!(
            inner.chars().all(|ch| ch.is_ascii_alphabetic()),
            "{name} 单词只能含英文字母，不得混入图标或特殊符号: {label:?}"
        );
        assert!(
            label.chars().filter(|ch| *ch == '[').count() == 1
                && label.chars().filter(|ch| *ch == ']').count() == 1,
            "{name} 只允许一对方括号: {label:?}"
        );
    }

    assert_eq!(PROMPT_SAVE_DOT.width(), 1, "保存点必须严格 1 列宽");
    assert_eq!(PROMPT_DRAFT_DOT.width(), 1, "草稿空心点必须严格 1 列宽");
    assert_eq!(
        PROMPT_TEMP_PROMPT_LABEL.width(),
        5,
        "[tmp] 按钮标签宽度（布局常量同步）"
    );
    assert_eq!(PROMPT_SECTION_TMP, "tmp:");
    assert_eq!(PROMPT_SECTION_SAVED, "saved:");
}

/// Todo 三态状态框必须同宽：渲染按固定 3 列推进，宽窄不一会让正文列错位。
#[test]
fn todo_labels_align_to_three_columns() {
    use unicode_width::UnicodeWidthStr;

    for (name, label) in [
        ("TODO_STATUS_TODO", TODO_STATUS_TODO),
        ("TODO_STATUS_IN_PROGRESS", TODO_STATUS_IN_PROGRESS),
        ("TODO_STATUS_DONE", TODO_STATUS_DONE),
    ] {
        assert_eq!(label.chars().count(), 3, "{name} 必须 3 个字符: {label:?}");
        assert_eq!(label.width(), 3, "{name} 必须占 3 列: {label:?}");
        assert!(label.starts_with('[') && label.ends_with(']'), "{name}");
    }
}

/// 全局关闭按钮（模态 + toast）与 prompt 模板块删除按钮共用同一 `✕` 图标：
/// 图标严格相等、单宽、非私有区，且标签宽度与 `modal::close_button_rect` 的 3 列命中框一致。
#[test]
fn modal_close_matches_template_delete_icon() {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

    let glyph = |label: &str| label.chars().nth(1).expect("图标字符");
    assert_eq!(
        glyph(MODAL_CLOSE),
        glyph(TEMPLATE_BUTTON_DEL),
        "全局关闭按钮与模板块删除按钮必须使用同一图标"
    );
    assert_eq!(MODAL_CLOSE.width(), 3, "关闭按钮宽度必须与 3 列命中框一致");
    let icon = glyph(MODAL_CLOSE);
    assert_eq!(icon.width(), Some(1), "关闭图标 {icon:?} 必须严格 1 列宽");
    let cp = icon as u32;
    let is_pua = (0xE000..=0xF8FF).contains(&cp)
        || (0xF0000..=0xFFFFD).contains(&cp)
        || (0x100000..=0x10FFFD).contains(&cp);
    assert!(!is_pua, "关闭图标 {icon:?} 位于私有区，终端会乱码");
}

#[test]
fn mention_panel_footer_symbols_are_single_width_and_non_pua() {
    use unicode_width::UnicodeWidthChar;

    for (name, symbol) in [("Shift", '⇧'), ("Return", '↵')] {
        assert!(
            MENTION_FOOTER_FILES.contains(symbol),
            "底边提示缺少 {name} 符号"
        );
        assert_eq!(symbol.width(), Some(1), "{name} 符号必须严格占用 1 列宽");
        let cp = symbol as u32;
        let is_pua = (0xE000..=0xF8FF).contains(&cp)
            || (0xF0000..=0xFFFFD).contains(&cp)
            || (0x100000..=0x10FFFD).contains(&cp);
        assert!(
            !is_pua,
            "{name} 使用了私有区(PUA)字符 U+{cp:04X}，主流终端会乱码"
        );
    }
    assert!(
        REFERENCED_SEARCH_FOOTER.contains("^z"),
        "回退提示沿用 [clear ^c] 的 ^z 记法"
    );
}

#[test]
fn workspace_path_label_shows_last_two_segments_then_ellipsizes() {
    use std::path::Path;
    let path = Path::new("/work/demo/src/main.rs");
    // 末两段（`src/main.rs`）放得下。
    assert_eq!(
        workspace_path_label(path, 40).as_deref(),
        Some("src/main.rs")
    );
    // 放不下则中间省略。
    let short = workspace_path_label(path, 6).expect("ellipsized");
    assert!(short.contains('…'), "超宽截断带省略号: {short:?}");
    assert!(short.width() <= 6);
    // 连省略号也放不下（可用宽度 < 2）：不绘制。
    assert_eq!(workspace_path_label(path, 1), None);
    assert_eq!(workspace_path_label(path, 0), None);
}

#[test]
fn workspace_path_label_uses_terminal_columns_for_cjk() {
    use std::path::Path;
    // 末两段含 CJK：宽度按终端列计（每字 2 列）。
    let path = Path::new("/work/demo/文档");
    // 末两段 = `demo/文档`（宽度 4 + 1 + 4 = 9）。
    assert_eq!(workspace_path_label(path, 20).as_deref(), Some("demo/文档"));
    let clipped = workspace_path_label(path, 5).expect("clipped");
    assert!(clipped.width() <= 5, "宽度按列计算: {clipped:?}");
    assert!(clipped.contains('…'));
}

#[test]
fn workspace_path_label_single_segment_and_root() {
    use std::path::Path;
    // 单段：用现有全部段。
    assert_eq!(
        workspace_path_label(Path::new("/lx-tui"), 8).as_deref(),
        Some("lx-tui")
    );
    // 根路径无可用段：回退完整路径显示。
    assert_eq!(
        workspace_path_label(Path::new("/"), 8).as_deref(),
        Some("/")
    );
}

#[test]
fn tool_verb_and_icon_constants_are_single_width_and_non_empty() {
    use super::agent as a;

    // 工具图标各有一个单宽符号（真实工具行自 G11 起改用统一步骤方块，
    // 不再按工具区分类型图标；图标仍供步骤分类与测试基线使用）。
    for icon in [a::ICON_READ, a::ICON_SEARCH, a::ICON_EDIT, a::ICON_WRITE] {
        assert!(!icon.is_empty());
        assert_eq!(icon.width(), 1, "工具图标必须严格 1 列宽: {icon:?}");
    }

    // 动词常量非空，且 `read` 只写一份（工具行复用同一常量）。
    assert_eq!(a::VERB_TOOL_READ, a::VERB_READ);
    for verb in [
        a::VERB_TOOL_READ,
        a::VERB_TOOL_SEARCH,
        a::VERB_TOOL_EDIT,
        a::VERB_TOOL_WRITE,
    ] {
        assert!(!verb.is_empty(), "动词不得为空");
        assert!(!verb.contains('\u{fffd}'), "动词禁止替换字符: {verb}");
    }
}

#[test]
fn step_mark_glyphs_are_single_width_and_non_pua() {
    use super::agent as a;
    use unicode_width::UnicodeWidthChar;

    for (name, glyph) in [
        ("STEP_MARK_FILLED", a::STEP_MARK_FILLED),
        ("STEP_MARK_HOLLOW", a::STEP_MARK_HOLLOW),
        ("STEP_MARK_DOT_FILLED", a::STEP_MARK_DOT_FILLED),
        ("STEP_MARK_DOT_HOLLOW", a::STEP_MARK_DOT_HOLLOW),
        ("STEP_MARK_TRIANGLE_FILLED", a::STEP_MARK_TRIANGLE_FILLED),
        ("STEP_MARK_TRIANGLE_HOLLOW", a::STEP_MARK_TRIANGLE_HOLLOW),
        ("STEP_MARK_DIAMOND_FILLED", a::STEP_MARK_DIAMOND_FILLED),
        ("STEP_MARK_DIAMOND_HOLLOW", a::STEP_MARK_DIAMOND_HOLLOW),
    ] {
        assert_eq!(glyph.width(), Some(1), "{name} 必须严格占 1 列宽");
        let cp = glyph as u32;
        let is_pua = (0xE000..=0xF8FF).contains(&cp)
            || (0xF0000..=0xFFFFD).contains(&cp)
            || (0x100000..=0x10FFFD).contains(&cp);
        assert!(!is_pua, "{name} 使用了私有区(PUA)字符 U+{cp:04X}");
    }
}

#[test]
fn tool_count_labels_use_shared_prefixes() {
    use super::agent as a;

    // `+N` / `-N` 前缀与常量同源（不各写一份）。
    assert_eq!(a::added_label(12), a::EDIT_DIFF_ADD);
    assert_eq!(a::added_label(18), a::WRITE_ADD);
    assert_eq!(a::removed_label(4), a::EDIT_DIFF_DEL);
    // 行范围与命中数（含单复数）。
    assert_eq!(a::matches_label(0), "0 matches");
    assert_eq!(a::matches_label(1), "1 match");
    assert_eq!(a::matches_label(3), "3 matches");
    // 截断提示非空且明确。
}

/// 快捷键符号是全项目唯一来源：单宽、非私有区、且各 hint 不出现全拼修饰键。
#[test]
fn shortcut_symbols_are_single_width_non_pua_and_used_consistently() {
    use unicode_width::UnicodeWidthChar;

    for (name, symbol) in [
        ("Shift", key::SHIFT),
        ("Enter", key::ENTER),
        ("Cmd", key::CMD),
        ("Backspace", key::BACKSPACE),
    ] {
        let mut chars = symbol.chars();
        let ch = chars.next().expect("非空");
        assert!(chars.next().is_none(), "{name} 必须是单个字符");
        assert_eq!(ch.width(), Some(1), "{name} 符号必须严格占 1 列宽");
        let cp = ch as u32;
        let is_pua = (0xE000..=0xF8FF).contains(&cp)
            || (0xF0000..=0xFFFFD).contains(&cp)
            || (0x100000..=0x10FFFD).contains(&cp);
        assert!(!is_pua, "{name} 使用了私有区(PUA)字符 U+{cp:04X}");
    }

    // 所有面向用户的快捷键提示：修饰键与"要按的键"一律用符号，不出现全拼。
    for (name, hint) in [
        ("slash panel", LX_SLASH_PANEL_FOOTER),
        ("history panel", LX_HISTORY_PANEL_FOOTER),
        ("fork panel", LX_FORK_PANEL_FOOTER),
        ("rewind panel", LX_REWIND_PANEL_FOOTER),
        ("paste panel", LX_PASTE_PANEL_FOOTER),
        ("refer panel", LX_REFER_PANEL_FOOTER),
        ("mention files", LX_MENTION_FOOTER_FILES),
        ("mention refDir", LX_MENTION_FOOTER_REF_DIR),
        ("todo type panel", TODO_TYPE_PANEL_FOOTER),
        ("resume edit confirm", RESUME_EDIT_CONFIRM_HINT),
        ("referenced menu", REFERENCED_MENU_FOOTER),
        ("referenced search", REFERENCED_SEARCH_FOOTER),
        ("trust console", TRUST_CONSOLE_FOOTER),
    ] {
        let lower = hint.to_lowercase();
        for forbidden in ["shift", "ctrl", "cmd", "backspace"] {
            assert!(
                !lower.contains(forbidden),
                "{name} 提示出现全拼 `{forbidden}`（应用符号）: {hint}"
            );
        }
        // `符号 功能` 提示中的按键用 `↵`；`enter` 只允许作为动作名出现在 `⇧↵ enter` 里。
        if lower.contains("enter") {
            assert!(
                hint.contains(&format!("{}{} enter", key::SHIFT, key::ENTER)),
                "{name} 提示出现未用符号的 enter: {hint}"
            );
        }
    }
}

/// 模态按钮与页脚里 `esc` 保留全拼（规则：动作词用文字，符号只给修饰键与键名）。
#[test]
fn action_words_stay_spelled_out_while_keys_use_symbols() {
    // `esc` 全拼保留；按键（enter/delete）用符号 + `^` 记法。
    assert!(BUTTON_CANCEL.contains("esc"));
    for hint in [
        BUTTON_SAVE,
        BUTTON_CREATE,
        BUTTON_CONFIRM,
        BUTTON_CONFIRM_DELETE,
        BUTTON_TRUST,
    ] {
        assert!(hint.contains(key::ENTER), "按键用 ↵: {hint}");
        assert!(!hint.to_lowercase().contains("enter"), "不用全拼: {hint}");
    }
    // Ctrl 组合沿用 `^` 记法（已是全项目统一且终端圈通用）。
    assert!(BUTTON_CLEAR.contains("^c"));
    assert!(BUTTON_DELETE.contains("^d"));
    assert!(REFERENCED_SEARCH_FOOTER.contains("^z"));
    // Cmd 只用一个字形，且与 web 图标不重名混淆：`⌘` 就是 `key::CMD`。
    assert_eq!(key::CMD, "⌘");
}

/// 身份标签：三段齐全时为 `项目 · b:分支 · wt:工作区名`。
#[test]
fn workspace_identity_spans_full_format() {
    let identity = WorkspaceIdentity {
        project: "lx-tui".into(),
        branch: Some("dev".into()),
        worktree: Some("lx-file-tool-diff".into()),
        remote: None,
    };
    let spans = workspace_identity_spans(&identity, 40).expect("fits");
    let line: String = spans.iter().map(|span| span.text.as_str()).collect();
    assert_eq!(line, "lx-tui · b:dev · wt:lx-file-tool-diff");
    // 项目名与 `b:`/`wt:` 前缀强调；分隔符与值不强调。
    assert!(spans[0].emphasis, "项目名强调");
    assert!(!spans[1].emphasis, "分隔符不强调");
    assert!(spans[2].emphasis, "b: 前缀强调");
    assert!(!spans[3].emphasis, "分支值不强调");
    assert!(!spans[4].emphasis, "分隔符不强调");
    assert!(spans[5].emphasis, "wt: 前缀强调");
    assert!(!spans[6].emphasis, "工作区名不强调");
}

/// 缺段自动省略：非 git 只有项目名，主 checkout 无 `wt:`。
#[test]
fn workspace_identity_spans_drop_missing_segments() {
    let plain = WorkspaceIdentity {
        project: "lx-tui".into(),
        branch: None,
        worktree: None,
        remote: None,
    };
    let line: String = workspace_identity_spans(&plain, 20)
        .expect("fits")
        .iter()
        .map(|span| span.text.as_str())
        .collect();
    assert_eq!(line, "lx-tui");

    let main = WorkspaceIdentity {
        project: "lx-tui".into(),
        branch: Some("dev".into()),
        worktree: None,
        remote: None,
    };
    let line: String = workspace_identity_spans(&main, 20)
        .expect("fits")
        .iter()
        .map(|span| span.text.as_str())
        .collect();
    assert_eq!(line, "lx-tui · b:dev");
}

/// 降级阶梯：先砍 `wt:`，再省略项目名但保留 `b:`，最后只留项目名。
#[test]
fn workspace_identity_spans_degrade_in_order() {
    let identity = WorkspaceIdentity {
        project: "lx-tui".into(),
        branch: Some("dev".into()),
        worktree: Some("worktree-name".into()),
        remote: None,
    };
    let render = |available: usize| -> String {
        workspace_identity_spans(&identity, available)
            .expect("spans")
            .iter()
            .map(|span| span.text.as_str())
            .collect()
    };
    // 16 列：`lx-tui · b:dev` 刚好放得下 → 砍 `wt:`。
    assert_eq!(render(16), "lx-tui · b:dev");
    // 12 列：`b:` 段保留，项目名中间省略。
    let clipped = render(12);
    assert!(clipped.contains("b:dev"), "{clipped}");
    assert!(clipped.contains('…'), "{clipped}");
    assert!(clipped.chars().count() <= 12, "{clipped}");
    // 5 列：只留项目名（同样可能省略）。
    let project_only = render(5);
    assert!(!project_only.contains("b:"), "{project_only}");
    assert!(project_only.chars().count() <= 5, "{project_only}");
    // 连省略号都放不下：不绘制。
    assert!(workspace_identity_spans(&identity, 1).is_none());
}

#[test]
fn workspace_identity_spans_formats_remote_and_aliased_remote() {
    let default_remote = WorkspaceIdentity {
        project: "root@10.0.0.1".into(),
        branch: None,
        worktree: None,
        remote: Some("root@10.0.0.1".into()),
    };
    let line: String = workspace_identity_spans(&default_remote, 40)
        .expect("fits")
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(line, "remote: root@10.0.0.1");

    let aliased_remote = WorkspaceIdentity {
        project: "lab-box".into(),
        branch: None,
        worktree: None,
        remote: Some("root@10.0.0.1".into()),
    };
    let line: String = workspace_identity_spans(&aliased_remote, 40)
        .expect("fits")
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(line, "lab-box · remote: root@10.0.0.1");

    // 窄宽先省略别名再退回 remote: target。
    let narrowed: String = workspace_identity_spans(&aliased_remote, 22)
        .expect("fits")
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(narrowed, "remote: root@10.0.0.1");
}

#[test]
fn toast_copied_counts_unicode_characters_and_pluralizes() {
    assert_eq!(toast_copied("a"), "Copied 1 char");
    assert_eq!(toast_copied("hello"), "Copied 5 chars");
    assert_eq!(toast_copied("你好"), "Copied 2 chars");
}

#[test]
fn template_count_segments_aligns_three_digits_and_clamps() {
    use crate::app::markdown::{TemplateCounts, TemplateStatus};

    // 全零（无统计）返回空，整组省略
    assert!(template_count_segments(&TemplateCounts::default()).is_empty());

    // 个位数：左侧补 2 空格
    let single = TemplateCounts {
        todo: 1,
        in_progress: 2,
        done: 3,
    };
    let segments = template_count_segments(&single);
    assert_eq!(
        segments,
        vec![
            ("  1".to_string(), Some(TemplateStatus::Todo)),
            ("|".to_string(), None),
            ("  2".to_string(), Some(TemplateStatus::InProgress)),
            ("|".to_string(), None),
            ("  3".to_string(), Some(TemplateStatus::Done)),
        ]
    );

    // 两位数与三位数：左侧补相应空格
    let mixed = TemplateCounts {
        todo: 10,
        in_progress: 0,
        done: 100,
    };
    let segments = template_count_segments(&mixed);
    assert_eq!(
        segments,
        vec![
            (" 10".to_string(), Some(TemplateStatus::Todo)),
            ("|".to_string(), None),
            ("  0".to_string(), Some(TemplateStatus::InProgress)),
            ("|".to_string(), None),
            ("100".to_string(), Some(TemplateStatus::Done)),
        ]
    );

    // 超过 999 封顶为 999
    let overflow = TemplateCounts {
        todo: 1234,
        in_progress: 999,
        done: 0,
    };
    let segments = template_count_segments(&overflow);
    assert_eq!(
        segments,
        vec![
            ("999".to_string(), Some(TemplateStatus::Todo)),
            ("|".to_string(), None),
            ("999".to_string(), Some(TemplateStatus::InProgress)),
            ("|".to_string(), None),
            ("  0".to_string(), Some(TemplateStatus::Done)),
        ]
    );
}

#[test]
fn ellipsize_width_counts_display_columns() {
    assert_eq!(ellipsize_width("abc", 3), "abc");
    assert_eq!(ellipsize_width("abc", 2), "a…");
    assert_eq!(ellipsize_width("中文", 3), "中…");
    assert_eq!(ellipsize_width("中文", 4), "中文");
    assert_eq!(ellipsize_width("中文", 0), "");
}

#[test]
fn compact_labels_are_stable_and_bracketed() {
    assert_eq!(COMPACT_LEFT_LABEL, "[ws]");
    assert_eq!(COMPACT_RIGHT_LABEL, "[panel]");
}

#[test]
fn compact_path_middle_covers_narrow_widths_root_windows_and_cjk() {
    // 1. 窄宽边界 max_width = 0..=6：6 列时 `~/…/`（4 列）为末段留出 2 列，走 `~/…/p…` 而非整串省略。
    let tilde_path = "~/a/project";
    assert_eq!(compact_path_middle(tilde_path, 0), "");
    assert_eq!(compact_path_middle(tilde_path, 1), "…");
    assert_eq!(compact_path_middle(tilde_path, 2), "~…");
    assert_eq!(compact_path_middle(tilde_path, 3), "~…t");
    assert_eq!(compact_path_middle(tilde_path, 4), "~/…t");
    assert_eq!(compact_path_middle(tilde_path, 5), "~/…/…");
    assert_eq!(compact_path_middle(tilde_path, 6), "~/…/p…");
    assert_eq!(compact_path_middle("~/aa/b", 5), "~/…/b");

    let abs_path = "/a/project";
    assert_eq!(compact_path_middle(abs_path, 4), "/…/…");
    assert_eq!(compact_path_middle(abs_path, 5), "/…/p…");
    assert_eq!(compact_path_middle(abs_path, 6), "/…/p…t");

    // 2. 根路径 `/` 与 `~/` 以及单段路径不出现多余 `…/`。
    assert_eq!(compact_path_middle("/", 0), "");
    assert_eq!(compact_path_middle("/", 1), "/");
    assert_eq!(compact_path_middle("/", 6), "/");
    assert_eq!(compact_path_middle("~/", 1), "…");
    assert_eq!(compact_path_middle("~/", 2), "~/");
    assert_eq!(compact_path_middle("~/", 6), "~/");
    assert_eq!(compact_path_middle("/alpha", 4), "/a…a");

    // 3. Windows 盘符路径按 `\` 分段折叠并保留盘符前缀。
    assert_eq!(compact_path_middle(r"C:\a\b\c", 8), r"C:\a\b\c");
    assert_eq!(compact_path_middle(r"C:\a\b\c", 7), r"C:\…\c");
    assert_eq!(
        compact_path_middle(r"C:\work\alpha\project", 18),
        r"C:\…\alpha\project"
    );
    assert_eq!(
        compact_path_middle(r"C:\work\alpha\project", 12),
        r"C:\…\project"
    );
    assert_eq!(compact_path_middle(r"C:\work\alpha\project", 7), r"C:\…\p…");

    // 4. CJK 宽字符按显示列宽折叠，任何预算下不越界。
    let cjk_abs = "/Users/测试用户/项目目录/文档";
    assert_eq!(compact_path_middle(cjk_abs, 16), "/…/项目目录/文档");
    assert_eq!(compact_path_middle(cjk_abs, 10), "/…/文档");
    assert_eq!(compact_path_middle(cjk_abs, 6), "/…/…");

    let cjk_tilde = "~/a/中文项目";
    assert_eq!(compact_path_middle(cjk_tilde, 9), "~/…/中…目");
    assert_eq!(compact_path_middle(cjk_tilde, 8), "~/…/中…");
    for w in 0..=14 {
        let out = compact_path_middle(cjk_tilde, w);
        assert!(
            out.width() <= w,
            "width={w} 越界: out={out:?} ({})",
            out.width()
        );
    }
}
