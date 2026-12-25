//! lx 输入框 `@` 提及状态单元测试：根同步、空查询、过滤、目录进入、采纳、撤销、
//! Esc 压制与过期结果丢弃。

use std::path::Path;

use super::*;
use crate::app::markdown::MentionEntry;
use crate::app::state::Lx;

/// 根路径常量；测试统一使用。
const ROOT: &str = "/work/demo";

/// 文件条目。
fn file(path: &str) -> MentionEntry {
    MentionEntry {
        path: path.into(),
        is_directory: false,
    }
}

/// 目录条目。
fn dir(path: &str) -> MentionEntry {
    MentionEntry {
        path: path.into(),
        is_directory: true,
    }
}

/// 一组演示候选：根级文件、目录与目录下的文件。
fn entries() -> Vec<MentionEntry> {
    vec![
        file("main.rs"),
        dir("src"),
        file("src/lib.rs"),
        file("src/app.rs"),
        file("README.md"),
    ]
}

/// 逐字符键入 `text`（触发面板重算），同步根并写入缓存候选。
fn ready(text: &str, entries: Vec<MentionEntry>) -> Lx {
    let mut lx = Lx::new();
    lx.set_mention_root(Some(std::path::PathBuf::from(ROOT)));
    for ch in text.chars() {
        lx.insert_char(ch);
    }
    if let Some((generation, _)) = lx.take_mention_scan_request() {
        lx.apply_mention_entries(generation, Path::new(ROOT), entries);
    }
    lx
}

#[test]
fn root_change_invalidates_cache_and_generation() {
    let mut lx = Lx::new();
    assert!(lx.set_mention_root(Some(std::path::PathBuf::from("/a"))));
    // 相同根不重复报告变化。
    assert!(!lx.set_mention_root(Some(std::path::PathBuf::from("/a"))));
    lx.insert_char('@');
    let (old_generation, old_root) = lx.take_mention_scan_request().expect("后有效 @ 查询");
    assert_eq!(old_root, std::path::PathBuf::from("/a"));
    // 根变化递增代号并作废在途结果。
    assert!(lx.set_mention_root(Some(std::path::PathBuf::from("/b"))));
    let (new_generation, new_root) = lx.take_mention_scan_request().expect("根变化后重扫");
    assert_eq!(new_root, std::path::PathBuf::from("/b"));
    assert_ne!(old_generation, new_generation, "根变化递增扫描代号");
    // 旧代号结果被丢弃，新代号结果采纳。
    assert!(!lx.apply_mention_entries(old_generation, Path::new("/b"), entries()));
    assert!(lx.apply_mention_entries(new_generation, Path::new("/b"), entries()));
}

#[test]
fn no_root_yields_no_scan_request() {
    let mut lx = Lx::new();
    // 清空 subagent 角色，模拟全部候选来源都为空：无根时不显示面板。
    lx.set_mention_subagent_roles(Vec::new());
    lx.insert_char('@');
    assert!(lx.take_mention_scan_request().is_none(), "无根不发起扫描");
    assert_eq!(
        lx.mention().view(&lx.input, lx.cursor),
        LxMentionView::Hidden,
        "无根且无任何候选来源时不显示面板"
    );
}

#[test]
fn subagents_tab_stays_reachable_without_filesystem_root() {
    let mut lx = Lx::new();
    lx.insert_char('@');
    assert!(
        lx.mention_set_tab(MentionTab::Subagents),
        "内置角色存在时，无文件扫描根也可切到 Subagents"
    );
    assert_eq!(lx.mention_tab(), MentionTab::Subagents);
    assert!(lx.mention_open(), "默认内置角色使 Subagents 可交互");
}

#[test]
fn empty_query_lists_all_candidates() {
    let lx = ready("@", entries());
    assert!(lx.mention_open());
    let paths: Vec<&str> = lx
        .mention()
        .panel()
        .expect("panel")
        .items()
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(paths.len(), 5, "空查询列出根下全部候选: {paths:?}");
}

#[test]
fn typing_filters_candidates_without_rescan() {
    let mut lx = ready("@", entries());
    for ch in "lib".chars() {
        lx.insert_char(ch);
    }
    assert!(lx.take_mention_scan_request().is_none(), "有缓存不再重扫");
    let paths: Vec<String> = lx
        .mention()
        .panel()
        .expect("panel")
        .items()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    assert_eq!(paths, vec!["src/lib.rs".to_string()]);
}

#[test]
fn enter_folder_scopes_candidates_and_is_single_undo_step() {
    let mut lx = ready("@s", entries());
    let panel = lx.mention().panel().expect("panel");
    assert!(
        panel.items()[panel.active()].is_directory,
        "高亮应为目录 src"
    );
    assert!(lx.mention_enter_folder(), "目录进入消费 Shift+Enter");
    assert_eq!(lx.input, "@src/");
    let mut paths: Vec<String> = lx
        .mention()
        .panel()
        .expect("panel scoped to src")
        .items()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    paths.sort();
    assert_eq!(paths, vec!["src/app.rs", "src/lib.rs"], "只列目录内候选");
    // 目录进入是一步可撤销编辑。
    lx.undo();
    assert_eq!(lx.input, "@s", "撤销回到进入前");
}

#[test]
fn enter_folder_on_file_is_noop() {
    let mut lx = ready("@main", entries());
    let panel = lx.mention().panel().expect("panel");
    assert!(!panel.items()[panel.active()].is_directory);
    assert!(!lx.mention_enter_folder(), "文件不可进入");
    assert_eq!(lx.input, "@main", "文本不变");
}

#[test]
fn enter_folder_without_children_is_noop() {
    // 目录 `empty` 无缓存后代，不可进入。
    let mut lx = ready("@empty", vec![dir("empty")]);
    assert!(lx.mention().panel().is_some());
    assert!(!lx.mention_enter_folder(), "无子项目录不可进入");
    assert_eq!(lx.input, "@empty");
}

fn skill(name: &str, path: &str) -> crate::skills::SkillEntry {
    crate::skills::SkillEntry {
        name: name.into(),
        description: format!("{name} description"),
        path: std::path::PathBuf::from(path),
        scope: crate::skills::SkillScope::User,
        source: crate::skills::SkillSource::Lx,
        enabled: true,
        shadowed_by: None,
    }
}

#[test]
fn skill_and_mcp_candidates_switch_via_tabs_and_insert_references() {
    let mut lx = ready("@pd", entries());
    lx.set_mention_skills(vec![skill("pdf", "/skills/pdf/SKILL.md")]);
    lx.set_mention_mcp_servers(vec![McpMentionEntry::new(
        "codegraph",
        "stdio · codegraph serve --mcp",
    )]);
    // Files Tab 纯净展示文件/目录，`@pd` 在 Files 下无匹配。
    assert!(lx.mention().panel().is_none());
    assert_eq!(lx.mention_tab(), MentionTab::Files);
    assert!(lx.mention_visible());

    // 按右键两次：Files -> RefDir -> Skills
    assert!(lx.mention_switch_tab(1));
    assert_eq!(lx.mention_tab(), MentionTab::RefDir);
    assert!(lx.mention_switch_tab(1));
    assert_eq!(lx.mention_tab(), MentionTab::Skills);
    assert!(lx.mention_open());
    assert_eq!(lx.mention().filtered_skills().len(), 1);
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@[refer-skill](/skills/pdf/SKILL.md) ");

    // 再次输入 `@code`，按左键先到最后一个 Tab（Remote），再依次到 Subagents、MCP，
    // 选中插入 `@[refer-mcp](codegraph) `
    for ch in "@code".chars() {
        lx.insert_char(ch);
    }
    assert!(lx.mention_switch_tab(-1));
    assert_eq!(lx.mention_tab(), MentionTab::Remote);
    assert!(lx.mention_switch_tab(-1));
    assert_eq!(lx.mention_tab(), MentionTab::Subagents);
    assert!(lx.mention_switch_tab(-1));
    assert_eq!(lx.mention_tab(), MentionTab::Mcp);
    assert!(lx.mention_open());
    assert_eq!(lx.mention().filtered_mcp_servers().len(), 1);
    assert!(lx.mention_confirm());
    assert_eq!(
        lx.input,
        "@[refer-skill](/skills/pdf/SKILL.md) @[refer-mcp](codegraph) "
    );
    // 退格一次原子删除整块 `@[refer-mcp](codegraph) `
    lx.backspace();
    assert_eq!(lx.input, "@[refer-skill](/skills/pdf/SKILL.md) ");
}

#[test]
fn builtin_system_skill_inserts_logical_name_without_local_path() {
    let mut lx = ready("@lx-g", entries());
    lx.set_mention_skills(vec![crate::skills::SkillEntry {
        name: "lx-grill".into(),
        description: "Built-in grill".into(),
        path: PathBuf::from("/Users/dev/.lx-t-dev/skills/.system/lx-grill/SKILL.md"),
        scope: crate::skills::SkillScope::User,
        source: crate::skills::SkillSource::System,
        enabled: true,
        shadowed_by: None,
    }]);
    assert!(lx.mention_switch_tab(1));
    assert!(lx.mention_switch_tab(1));
    assert_eq!(lx.mention_tab(), MentionTab::Skills);
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@[refer-skill](lx-grill) ");
}

#[test]
fn confirm_file_writes_mention_with_trailing_space() {
    let mut lx = ready("@main", entries());
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@main.rs ", "文件插入相对路径带尾随空格");
    assert!(lx.mention().panel().is_none(), "确认后关闭面板");
    lx.undo();
    assert_eq!(lx.input, "@main", "采纳是一步可撤销编辑");
}

#[test]
fn confirm_directory_writes_trailing_slash_and_space() {
    let mut lx = ready("@sr", entries());
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@src/ ", "目录插入带 / 与尾随空格");
}

#[test]
fn escape_keeps_query_and_suppresses_reopen() {
    let mut lx = ready("@ma", entries());
    assert!(lx.mention_open());
    assert!(lx.mention_escape());
    assert_eq!(lx.input, "@ma", "Esc 不删除已键入查询");
    assert!(!lx.mention_open(), "Esc 关闭面板");
    assert_eq!(
        lx.mention().view(&lx.input, lx.cursor),
        LxMentionView::Hidden,
        "Esc 后在未编辑前压制重开"
    );
    // 一次编辑解除压制并重新评估。
    lx.insert_char('i');
    assert!(lx.mention_open(), "编辑后重新评估");
}

#[test]
fn confirm_then_new_trigger_reopens() {
    let mut lx = ready("@main", entries());
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@main.rs ");
    // 新的一行重新键入 @ 触发，面板重新打开。
    lx.insert_char('\n');
    for ch in "@ma".chars() {
        lx.insert_char(ch);
    }
    assert!(lx.mention_open(), "新触发重新打开面板");
}

#[test]
fn stale_generation_and_root_are_discarded() {
    let mut lx = Lx::new();
    lx.set_mention_root(Some(std::path::PathBuf::from("/root")));
    lx.insert_char('@');
    let (generation, _) = lx.take_mention_scan_request().expect("request");
    // 代号不匹配丢弃。
    assert!(!lx.apply_mention_entries(generation.wrapping_add(1), Path::new("/root"), entries()));
    // 根不匹配丢弃。
    assert!(!lx.apply_mention_entries(generation, Path::new("/other"), entries()));
    // 完全匹配采纳。
    assert!(lx.apply_mention_entries(generation, Path::new("/root"), entries()));
}

#[test]
fn scroll_viewport_only_moves_window_not_highlight() {
    let mut lx = ready("@", entries());
    let active = lx.mention().panel().expect("panel").active();
    assert!(lx.mention_scroll(2, 0));
    let panel = lx.mention().panel().expect("panel");
    assert_eq!(panel.viewport(), Some(2));
    assert_eq!(panel.active(), active, "滚轮不动高亮");

    // 切到 refDir Tab 后滚轮以传入的 base 为准偏移并钳制，不动高亮。
    let folders: Vec<crate::app::referenced::ReferencedFolder> = (0..6)
        .map(|id| crate::app::referenced::ReferencedFolder {
            id,
            path: std::path::PathBuf::from(format!("/ref/{id}")),
        })
        .collect();
    lx.sync_referenced_folders(&folders);
    assert!(lx.mention_switch_tab(1));
    assert!(lx.mention_scroll(3, 0));
    assert_eq!(lx.mention().ref_viewport(), Some(3));
    assert_eq!(lx.mention().ref_active(), 0);
    // 渲染层按可见高度钳制后的 base（如 2）作为回滚起点：向上滚 3 格直接回到 0。
    assert!(lx.mention_scroll(-3, 2));
    assert_eq!(lx.mention().ref_viewport(), Some(0));
}

#[test]
fn mouse_select_confirms_active_candidate() {
    let mut lx = ready("@", entries());
    // 空查询按路径排序：README.md、main.rs、src、src/app.rs、src/lib.rs。
    // 第 3 项（索引 2）为目录 `src`。
    assert!(lx.mention_set_active(2));
    assert_eq!(lx.mention().panel().expect("panel").active(), 2);
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@src/ ");
}

#[test]
fn empty_cache_results_show_empty_not_hidden() {
    let mut lx = Lx::new();
    lx.set_mention_root(Some(std::path::PathBuf::from("/root")));
    lx.insert_char('@');
    let (generation, _) = lx.take_mention_scan_request().expect("request");
    assert!(lx.apply_mention_entries(generation, Path::new("/root"), Vec::new()));
    assert!(!lx.mention_open(), "空结果无候选面板");
    assert_eq!(
        lx.mention().view(&lx.input, lx.cursor),
        LxMentionView::Empty,
        "空结果显示固定尺寸状态行"
    );
}

#[test]
fn no_trigger_hides_panel() {
    let lx = ready("plain text", entries());
    assert_eq!(
        lx.mention().view(&lx.input, lx.cursor),
        LxMentionView::Hidden
    );
}

#[test]
fn loading_view_before_scan_returns() {
    let mut lx = Lx::new();
    lx.set_mention_root(Some(std::path::PathBuf::from("/root")));
    lx.insert_char('@');
    assert_eq!(
        lx.mention().view(&lx.input, lx.cursor),
        LxMentionView::Loading,
        "尚未取得缓存时显示扫描中"
    );
}

#[test]
fn deletion_closes_panel_when_trigger_disappears() {
    let mut lx = ready("@src/", entries());
    assert!(lx.mention_open(), "目录范围候选可见");
    for _ in 0..5 {
        lx.backspace();
    }
    assert!(lx.input.is_empty());
    assert!(!lx.mention_open());
}

#[test]
fn root_change_to_unavailable_dir_does_not_fall_back_to_old_candidates() {
    // 根 A 候选已就绪。
    let mut lx = ready("@", entries());
    assert!(lx.mention_open());
    // `cd` 到新目录：根切换即作废旧候选；即使新一轮扫描为空/不可访问也不回退。
    assert!(lx.set_mention_root(Some(std::path::PathBuf::from("/gone"))));
    assert!(!lx.mention_open(), "根变化立即作废旧候选，不等新结果");
    assert_eq!(
        lx.mention().view(&lx.input, lx.cursor),
        LxMentionView::Loading,
        "旧根结果不沿用：进入等待新扫描"
    );
    // 新根扫描返回空：变为空状态，不显示旧候选。
    let (generation, root) = lx.take_mention_scan_request().expect("rescan");
    assert!(lx.apply_mention_entries(generation, &root, Vec::new()));
    assert!(!lx.mention_open());
    assert_eq!(
        lx.mention().view(&lx.input, lx.cursor),
        LxMentionView::Empty
    );
}

#[test]
fn refresh_after_edit_resets_highlight_to_first() {
    // 过滤词变化时对齐 codex 重置高亮至首项 (0)。
    let mut lx = ready("@src/", entries());
    let panel = lx.mention().panel().expect("panel");
    assert!(panel.items().len() >= 2);
    lx.mention_set_active(1);
    assert_eq!(lx.mention().panel().expect("panel").active(), 1);
    lx.insert_char('l');
    let panel = lx.mention().panel().expect("panel after filter");
    assert_eq!(panel.active(), 0, "模糊匹配后高亮必须重置为首项");
}

#[test]
fn backspace_after_mention_space_deletes_whole_mention() {
    let mut lx = ready("@main", entries());
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@main.rs ");
    // 光标紧跟尾随空格：一次退格删净整块提及。
    lx.backspace();
    assert_eq!(lx.input, "", "整块删除 @提及 ");
    lx.undo();
    assert_eq!(lx.input, "@main.rs ", "整块删除是一步撤销");
}

#[test]
fn backspace_without_trailing_space_deletes_one_char() {
    let mut lx = ready("@main", entries());
    assert!(lx.mention_confirm());
    // 光标移到尾随空格之前：退格只删一个字符。
    lx.move_left();
    lx.backspace();
    assert_eq!(lx.input, "@main.r ", "非空白处普通退格");
}

#[test]
fn backspace_while_panel_open_edits_query() {
    // 面板打开（@查询未闭合）时退格按普通编辑删除查询字符，不整块删除。
    let mut lx = ready("@main", entries());
    assert!(lx.mention_open());
    lx.backspace();
    assert_eq!(lx.input, "@mai", "面板打开时退格编辑查询");
}

fn dummy_ref_folders() -> Vec<crate::app::referenced::ReferencedFolder> {
    vec![
        crate::app::referenced::ReferencedFolder {
            id: 1,
            path: std::path::PathBuf::from("/Users/yonah/projects/herdr-master"),
        },
        crate::app::referenced::ReferencedFolder {
            id: 2,
            path: std::path::PathBuf::from("/Users/yonah/projects/lx-agent"),
        },
    ]
}

#[test]
fn mention_tab_switches_and_confirms_ref_dir() {
    let mut lx = ready("@agent", entries());
    lx.sync_referenced_folders(&dummy_ref_folders());
    // `@agent` 在 Files 下无匹配，但面板仍处于可见态（Empty），允许切到 refDir。
    assert_eq!(
        lx.mention().view(&lx.input, lx.cursor),
        LxMentionView::Empty
    );
    assert!(lx.mention_visible());
    assert_eq!(lx.mention_tab(), MentionTab::Files);

    // 切到 refDir
    assert!(lx.mention_switch_tab(1));
    assert_eq!(lx.mention_tab(), MentionTab::RefDir);
    assert!(lx.mention_open(), "refDir 下有匹配项，面板可交互");
    assert_eq!(lx.mention().filtered_ref_folders().len(), 1);
    assert!(
        !lx.mention_enter_folder(),
        "refDir 下 Shift+Enter 不进入目录"
    );

    // 确认插入 @[refer-folder](...)
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@[refer-folder](/Users/yonah/projects/lx-agent) ");
    assert!(!lx.mention_visible(), "确认后关闭面板");
    assert_eq!(
        lx.mention_tab(),
        MentionTab::Files,
        "会话结束后复位回 Files"
    );
}

#[test]
fn mention_ref_dir_navigation_and_scroll_viewport() {
    let mut lx = ready("@", entries());
    lx.sync_referenced_folders(&dummy_ref_folders());
    assert!(lx.mention_switch_tab(1));
    assert_eq!(lx.mention_tab(), MentionTab::RefDir);
    assert_eq!(lx.mention().ref_active(), 0);

    assert!(lx.mention_move(1));
    assert_eq!(lx.mention().ref_active(), 1);
    assert!(lx.mention_move(1));
    assert_eq!(lx.mention().ref_active(), 0, "循环回到首项");

    assert!(lx.mention_scroll(1, 0));
    assert_eq!(lx.mention().ref_viewport(), Some(1));
    assert_eq!(lx.mention().ref_active(), 0, "滚轮不改高亮");

    // 修改查询词时重置 ref_viewport，且当结果缩减到 1 项时将高亮钳制到末项。
    lx.mention_set_active(1);
    for ch in "agent".chars() {
        lx.insert_char(ch);
    }
    assert_eq!(lx.mention().ref_viewport(), None, "查询词变化重置滚轮视口");
    assert_eq!(lx.mention().ref_active(), 0, "越界高亮钳制到末项");
}

#[test]
fn mention_ref_tab_typing_resets_selected_item_to_first() {
    let mut lx = ready("@", entries());
    lx.sync_referenced_folders(&dummy_ref_folders());
    assert!(lx.mention_switch_tab(1));
    assert_eq!(lx.mention_tab(), MentionTab::RefDir);
    assert!(lx.mention().filtered_ref_folders().len() >= 2);

    // 手动移动到第 1 项
    assert!(lx.mention_move(1));
    assert_eq!(lx.mention().ref_active(), 1);

    // 输入字符过滤，过滤词发生变动，即使结果仍有多项，高亮也必须重置为第 0 项
    lx.insert_char('p');
    assert_eq!(
        lx.mention().ref_active(),
        0,
        "过滤词变动后 secondary tab 高亮重置为首项"
    );

    // 再次手动下移
    if lx.mention().filtered_ref_folders().len() >= 2 {
        assert!(lx.mention_move(1));
        assert_eq!(lx.mention().ref_active(), 1);

        // 退格变动过滤词，高亮再次重置为首项
        lx.backspace();
        assert_eq!(lx.mention().ref_active(), 0, "退格后高亮重置为首项");
    }
}

#[test]
fn mention_files_tab_origin_change_resets_selected_item_to_first() {
    let mut lx = ready("@", entries());
    let panel = lx.mention().panel().expect("panel");
    assert!(panel.items().len() >= 2);
    lx.mention_set_active(1);
    assert_eq!(lx.mention().panel().expect("panel").active(), 1);

    // 追加文本输入新的 @ 触发点，虽然 query 同样是空串，高亮重置为首项 (0)
    lx.insert_char(' ');
    lx.insert_char('@');
    let panel = lx.mention().panel().expect("panel");
    assert_eq!(panel.active(), 0, "跨触发起点切换时高亮必须重置为首项");
}

/// 构造一条 subagent 运行记录（测试展示态同步用）。
fn subagent_run(
    agent_id: &str,
    nickname: Option<&str>,
    role: crate::chat::agent::AgentRole,
    status: &str,
    title: &str,
) -> crate::app::state::SubagentRun {
    crate::app::state::SubagentRun::from_record(&crate::db::chat::SubagentRecord {
        agent_id: agent_id.into(),
        nickname: nickname.map(str::to_string),
        agent_path: format!("/root/{agent_id}"),
        child_session_id: format!("sess-{agent_id}"),
        parent_session_id: "sess-parent".into(),
        spawn_message_id: None,
        role,
        model_provider: String::new(),
        model_id: String::new(),
        model_variant: None,
        status: status.into(),
        title: title.into(),
        created_at_ms: 0,
        completed_at_ms: None,
        report_json: None,
        report_delivered: false,
    })
}

/// 构造一个自定义 subagent 角色配置。
fn custom_role(
    name: &str,
    base_role: crate::config::subagents::BaseRole,
    project: bool,
) -> crate::config::subagents::CustomRoleConfig {
    crate::config::subagents::CustomRoleConfig {
        name: name.into(),
        base_role,
        description: format!("{name} custom role"),
        system_prompt: "do the work".into(),
        is_project_scoped: project,
        ..Default::default()
    }
}

/// 循环右键切换到 `Subagents` Tab。
fn open_subagents_tab(lx: &mut Lx) {
    while lx.mention_tab() != MentionTab::Subagents {
        assert!(lx.mention_switch_tab(1), "面板可见时允许切换 Tab");
    }
}

#[test]
fn subagents_tab_defaults_to_builtin_roles_without_events() {
    let mut lx = ready("@", entries());
    assert_eq!(MentionTab::Files.prev(), MentionTab::Remote);
    assert_eq!(MentionTab::Subagents.next(), MentionTab::Remote);
    assert_eq!(MentionTab::Remote.next(), MentionTab::Files);
    open_subagents_tab(&mut lx);
    assert_eq!(lx.mention_tab(), MentionTab::Subagents);
    assert!(lx.mention_open(), "默认内置角色使面板可交互");
    let names: Vec<String> = lx
        .mention()
        .filtered_subagents()
        .into_iter()
        .map(|item| item.reference_target())
        .collect();
    assert_eq!(names, vec!["explorer", "executor", "monitor", "reviewer"]);
}

#[test]
fn subagents_tab_orders_active_runs_then_builtin_then_custom_roles() {
    let mut lx = ready("@", entries());
    for run in [
        subagent_run(
            "running-agent",
            Some("Turing"),
            crate::chat::agent::AgentRole::Explorer,
            "running",
            "map the repository",
        ),
        subagent_run(
            "completed-agent",
            None,
            crate::chat::agent::AgentRole::Executor,
            "completed",
            "finished work",
        ),
        subagent_run(
            "idle-agent",
            None,
            crate::chat::agent::AgentRole::Executor,
            "idle",
            "waiting for input",
        ),
        subagent_run(
            "blocked-agent",
            Some("Curie"),
            crate::chat::agent::AgentRole::Monitor,
            "blocked",
            "needs approval",
        ),
        subagent_run(
            "cancelled-agent",
            None,
            crate::chat::agent::AgentRole::Executor,
            "cancelled",
            "cancelled work",
        ),
        subagent_run(
            "failed-agent",
            None,
            crate::chat::agent::AgentRole::Executor,
            "failed",
            "failed work",
        ),
        subagent_run(
            "interrupted-agent",
            None,
            crate::chat::agent::AgentRole::Executor,
            "interrupted",
            "interrupted work",
        ),
    ] {
        lx.agents.runs.push(run);
    }
    assert!(lx.sync_mention_subagent_runs(), "首次同步存活实例");

    let mut section = crate::config::subagents::SubagentsSection::default();
    section.roles.push(custom_role(
        "project_helper",
        crate::config::subagents::BaseRole::Explorer,
        true,
    ));
    section.roles.push(custom_role(
        "user_helper",
        crate::config::subagents::BaseRole::Executor,
        false,
    ));
    lx.set_mention_subagent_roles(section.all_roles());

    open_subagents_tab(&mut lx);
    let targets: Vec<String> = lx
        .mention()
        .filtered_subagents()
        .into_iter()
        .map(|item| item.reference_target())
        .collect();
    assert_eq!(
        targets,
        vec![
            "Turing:explorer",
            "idle-agent:executor",
            "Curie:monitor",
            "explorer",
            "executor",
            "monitor",
            "reviewer",
            "project_helper",
            "user_helper",
        ],
        "存活实例 → 内置角色 → 项目自定义 → 用户自定义，已结束实例不展示"
    );

    // 大小写不敏感查询过滤。
    for ch in "TURING".chars() {
        lx.insert_char(ch);
    }
    assert_eq!(
        lx.mention_tab(),
        MentionTab::Subagents,
        "输入过滤不切回 Files"
    );
    let filtered = lx.mention().filtered_subagents();
    assert_eq!(filtered.len(), 1, "仅昵称命中: {filtered:?}");
    assert_eq!(filtered[0].reference_target(), "Turing:explorer");
}

#[test]
fn switching_to_subagents_tab_refreshes_runs_without_typing() {
    let mut lx = ready("@", entries());
    lx.agents.runs.push(subagent_run(
        "running-agent",
        Some("Turing"),
        crate::chat::agent::AgentRole::Explorer,
        "running",
        "map the repository",
    ));
    // 不显式同步：切换 Tab 时由面板自行拉取最新存活实例。
    assert!(lx.mention_set_tab(MentionTab::Subagents));
    let runs = lx.mention().subagent_runs();
    assert_eq!(runs.len(), 1, "切到 Subagents 即刷新存活实例");
    assert_eq!(runs[0].status, "running");
    assert_eq!(
        lx.mention().filtered_subagents()[0].reference_target(),
        "Turing:explorer"
    );
}

#[test]
fn subagents_tab_inserts_references_and_backspace_deletes_atomically() {
    let mut lx = ready("@", entries());
    lx.agents.runs.push(subagent_run(
        "running-agent",
        Some("Turing"),
        crate::chat::agent::AgentRole::Explorer,
        "running",
        "map the repository",
    ));
    assert!(lx.sync_mention_subagent_runs());

    // 选中存活实例：插入 `<nickname>:<role>`。
    open_subagents_tab(&mut lx);
    assert_eq!(
        lx.mention().filtered_subagents()[0].reference_target(),
        "Turing:explorer"
    );
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@[refer-subagent](Turing:explorer) ");
    lx.backspace();
    assert_eq!(lx.input, "", "尾随空格处一次退格整块删除");
    lx.undo();
    assert_eq!(
        lx.input, "@[refer-subagent](Turing:explorer) ",
        "整块删除是一步撤销"
    );

    // 选中角色：插入 `<role>`。
    lx.backspace();
    assert_eq!(lx.input, "");
    for ch in "@executor".chars() {
        lx.insert_char(ch);
    }
    open_subagents_tab(&mut lx);
    assert_eq!(
        lx.mention().filtered_subagents()[0].reference_target(),
        "executor"
    );
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@[refer-subagent](executor) ");
    lx.backspace();
    assert_eq!(lx.input, "", "角色引用同样原子删除");
}

#[test]
fn ai_web_entry_blocks_subagents_tab() {
    let mut lx = ready("@", entries());
    lx.entry = crate::app::state::LxEntry::AiWeb;
    assert!(!lx.mention_switch_tab(-1), "AiWeb 仅允许 Files");
    assert_eq!(lx.mention_tab(), MentionTab::Files);
    assert!(
        !lx.mention_set_tab(MentionTab::Subagents),
        "AiWeb 直接设置 Subagents 被拒绝"
    );
    assert_eq!(lx.mention_tab(), MentionTab::Files);
}

/// Agents 追问 composer：带根、键入 `@` 并回投候选。
fn agent_ready(entries: Vec<MentionEntry>) -> Lx {
    let mut lx = Lx::agent_composer();
    lx.set_mention_root(Some(std::path::PathBuf::from(ROOT)));
    lx.insert_char('@');
    if let Some((generation, _)) = lx.take_mention_scan_request() {
        lx.apply_mention_entries(generation, Path::new(ROOT), entries);
    }
    lx
}

#[test]
fn agent_composer_mention_tabs_stop_at_mcp_and_keep_other_panels_closed() {
    let mut lx = agent_ready(entries());
    assert_eq!(
        lx.mention_tabs(),
        &MentionTab::PROMPT_ALL,
        "与右侧 Prompt 同集合"
    );
    // 5 Tab 内循环（含 Remote）：Files 左移落到 Remote，永远不会停在会话态 Subagents。
    assert!(lx.mention_switch_tab(-1));
    assert_eq!(lx.mention_tab(), MentionTab::Remote);
    assert!(lx.mention_switch_tab(1));
    assert_eq!(lx.mention_tab(), MentionTab::Files);
    assert!(
        !lx.mention_set_tab(MentionTab::Subagents),
        "Subagents 不在集合内"
    );
    assert_eq!(lx.mention_tab(), MentionTab::Files);
    // `/` 与快捷引用保持关闭：Agents 追问只有 `@`。
    lx.insert_char('/');
    assert!(lx.slash.is_none(), "不打开斜杠面板");
    assert!(lx.refer.is_none(), "不打开快捷引用面板");
}

#[test]
fn agent_composer_inserts_plain_reference_text_for_every_tab() {
    let mut lx = Lx::agent_composer();
    lx.set_mention_root(Some(std::path::PathBuf::from(ROOT)));
    lx.sync_referenced_folders(&[crate::app::referenced::ReferencedFolder {
        id: 1,
        path: std::path::PathBuf::from("/work/docs"),
    }]);
    lx.set_mention_skills(vec![skill("pdf", "/skills/pdf/SKILL.md")]);
    lx.set_mention_mcp_servers(vec![McpMentionEntry::new("codegraph", "stdio")]);
    lx.insert_char('@');
    if let Some((generation, _)) = lx.take_mention_scan_request() {
        lx.apply_mention_entries(generation, Path::new(ROOT), vec![file("main.rs")]);
    }

    // Files：相对路径。
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@main.rs ");

    // RefDir：绝对路径。
    lx.insert_char('@');
    assert!(lx.mention_switch_tab(1));
    assert_eq!(lx.mention_tab(), MentionTab::RefDir);
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@main.rs @/work/docs ");

    // Skills：skill 名。
    lx.insert_char('@');
    assert!(lx.mention_switch_tab(1));
    assert!(lx.mention_switch_tab(1));
    assert_eq!(lx.mention_tab(), MentionTab::Skills);
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@main.rs @/work/docs @pdf ");

    // MCP：server 名。
    lx.insert_char('@');
    assert!(lx.mention_switch_tab(1));
    assert!(lx.mention_switch_tab(1));
    assert!(lx.mention_switch_tab(1));
    assert_eq!(lx.mention_tab(), MentionTab::Mcp);
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@main.rs @/work/docs @pdf @codegraph ");
    assert!(!lx.input.contains("@[refer-"), "子 agent 侧不写引用标记");
}

// ===== 打开时机：只有文本编辑能新开会话，移动/后台同步只收敛已存在的会话 =====

/// 确认一条 `@main.rs ` 后敲空格解除压制，光标回到正文（不在触发词内）。
fn confirmed_mention_with_cache() -> Lx {
    let mut lx = ready("@main", entries());
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@main.rs ");
    lx.insert_char(' ');
    assert!(!lx.mention_visible());
    lx
}

#[test]
fn cursor_move_into_existing_mention_does_not_open_panel() {
    let mut lx = confirmed_mention_with_cache();
    let revision = lx.revision();
    for _ in 0..4 {
        lx.move_left();
    }
    assert!(
        lx.mention().panel().is_none(),
        "纯光标移动不得重新打开提及面板"
    );
    assert!(!lx.mention_visible(), "不画面板状态行");
    assert_eq!(lx.revision(), revision, "移动不改变修订号");
}

#[test]
fn escape_then_move_stays_closed_until_edit() {
    let mut lx = ready("@ma", entries());
    assert!(lx.mention_escape());
    assert!(!lx.mention_open());
    lx.move_left();
    assert!(!lx.mention_open(), "Esc 后移动不解除压制");
    assert!(!lx.mention_visible());
    // 光标落在 `@ma` 内，文本再次变化才重新武装并按新 query 重算。
    lx.backspace();
    assert_eq!(lx.input, "@a");
    assert!(lx.mention_open(), "编辑后按新 query 重算候选");
}

#[test]
fn background_skill_sync_does_not_open_closed_panel() {
    let mut lx = confirmed_mention_with_cache();
    // 光标放进已有 `@main.rs` 内部：旧的无条件 refresh 会在这里新开面板。
    lx.cursor = 3;
    assert!(!lx.mention_visible());
    lx.set_mention_skills(vec![skill("pdf", "/skills/pdf/SKILL.md")]);
    assert!(!lx.mention_visible(), "后台 skill 快照同步不得新开面板");
    lx.set_mention_mcp_servers(vec![McpMentionEntry::new("codegraph", "stdio")]);
    assert!(!lx.mention_visible(), "后台 MCP 快照同步不得新开面板");
}

#[test]
fn escape_then_root_change_stays_closed() {
    let mut lx = ready("@ma", entries());
    assert!(lx.mention_escape());
    assert!(lx.set_mention_root(Some(std::path::PathBuf::from("/other"))));
    assert!(!lx.mention_visible(), "根变化不得解除 Esc 压制重新打开面板");
}

#[test]
fn root_change_with_folded_fence_token_keeps_open_panel() {
    let mut lx = Lx::new();
    lx.set_mention_root(Some(std::path::PathBuf::from(ROOT)));
    let tok = crate::app::paste::encode_pasted_text("alpha\n```\nbeta\n```\n");
    lx.insert_str(&tok);
    for ch in "@src".chars() {
        lx.insert_char(ch);
    }
    assert!(lx.mention_visible(), "编辑后在 token 后打开面板");

    // 模拟事件层根同步：原始 token 正文含围栏，旧实现会误判触发词在围栏内。
    assert!(lx.set_mention_root(Some(std::path::PathBuf::from("/other"))));
    assert!(
        lx.mention_visible(),
        "根同步必须遮蔽折叠 token 后再判定触发词"
    );
    lx.move_left();
    assert!(
        lx.mention_visible(),
        "纯移动只收敛已打开会话，不得被 token 正文的围栏关掉"
    );
}

#[test]
fn scan_result_after_move_stays_closed() {
    let mut lx = Lx::new();
    lx.set_mention_root(Some(std::path::PathBuf::from(ROOT)));
    lx.insert_char('@');
    let (generation, _) = lx.take_mention_scan_request().expect("request");
    lx.move_left();
    lx.move_right();
    assert!(lx.apply_mention_entries(generation, Path::new(ROOT), entries()));
    assert!(!lx.mention_visible(), "迟到的扫描结果不得重开已关闭的会话");
    lx.insert_char('m');
    assert!(lx.mention_open(), "下一次文本编辑才按缓存重开");
}

/// SWR：置脏后后台重扫但旧缓存继续可用；新结果按路径保持高亮。
#[test]
fn dirty_cache_rescans_and_preserves_highlight_by_path() {
    let mut lx = ready("@", entries());
    lx.mention_set_active(1);
    let active_path = lx
        .mention()
        .panel()
        .expect("panel")
        .items()
        .get(1)
        .expect("second")
        .path
        .clone();
    lx.mark_mention_cache_dirty();
    let (generation, root) = lx.take_mention_scan_request().expect("SWR 重扫");
    // 重扫期间旧列表仍可直接过滤，不出现 Loading 闪烁。
    assert!(!lx.mention().entries().is_empty());
    let mut fresh = vec![file("aaa_new.rs")];
    fresh.extend(entries());
    lx.apply_mention_entries(generation, &root, fresh);
    let panel = lx.mention().panel().expect("panel");
    assert!(panel.items().iter().any(|entry| entry.path == "aaa_new.rs"));
    assert_eq!(panel.items()[panel.active()].path, active_path);
}

#[test]
fn swr_apply_entries_preserves_anchor_and_viewport() {
    let mut lx = ready("@", entries());
    // 键盘移动到索引 2 (`src`)，再滚轮锁定显式视口到 1，最后鼠标悬停到索引 3 (`src/app.rs`)。
    assert!(lx.mention_move(1));
    assert!(lx.mention_move(1));
    assert!(lx.mention_scroll(1, 0));
    assert!(lx.mention_set_active(3));
    let before = lx.mention().panel().expect("panel");
    assert_eq!(before.active(), 3);
    assert_eq!(before.anchor(), 2);
    assert_eq!(before.viewport(), Some(1));
    let hovered_path = before.items()[3].path.clone();

    lx.mark_mention_cache_dirty();
    let (generation, root) = lx.take_mention_scan_request().expect("SWR rescan");
    let mut fresh = vec![file("aaa_new.rs")];
    fresh.extend(entries());
    assert!(lx.apply_mention_entries(generation, &root, fresh));

    let after = lx.mention().panel().expect("panel after SWR");
    assert_eq!(after.items()[after.active()].path, hovered_path);
    assert_eq!(after.active(), 4);
    assert_eq!(after.anchor(), 3, "锚点跟随相对偏移同步保持");
    assert_eq!(after.viewport(), Some(1), "显式滚轮视口不被重置");

    // 当高亮条目在新结果中消失时，anchor 与 viewport 均被安全钳制而不清空。
    lx.mark_mention_cache_dirty();
    let (generation, root) = lx.take_mention_scan_request().expect("SWR rescan 2");
    assert!(lx.apply_mention_entries(
        generation,
        &root,
        vec![file("only_a.rs"), file("only_b.rs")]
    ));
    let shrunk = lx.mention().panel().expect("panel after shrink");
    assert!(shrunk.active() <= 1);
    assert!(shrunk.anchor() <= 1);
    assert_eq!(shrunk.viewport(), Some(1));
}

#[test]
fn next_rescan_deadline_only_active_when_files_popup_waiting_for_ttl() {
    let mut lx = Lx::new();
    lx.set_mention_root(Some(std::path::PathBuf::from(ROOT)));
    assert!(lx.mention().next_rescan_deadline().is_none());

    lx.insert_char('@');
    assert!(
        lx.mention().next_rescan_deadline().is_none(),
        "首次扫描未完成时无 TTL 唤醒"
    );

    let (generation, _) = lx.take_mention_scan_request().expect("first scan");
    assert!(
        lx.mention().next_rescan_deadline().is_none(),
        "扫描在途期间不重复安排唤醒"
    );

    assert!(lx.apply_mention_entries(generation, Path::new(ROOT), entries()));
    let deadline = lx
        .mention()
        .next_rescan_deadline()
        .expect("Files 面板打开且缓存就绪时应返回 5s TTL 唤醒时刻");
    let cached_at = lx.mention().cached_at.expect("cached_at");
    assert_eq!(deadline, cached_at + markdown::MENTION_CACHE_TTL);

    // 切到非 Files Tab 时不需要 Files TTL 唤醒。
    assert!(lx.mention_switch_tab(1));
    assert!(lx.mention().next_rescan_deadline().is_none());
    assert!(lx.mention_set_tab(MentionTab::Files));
    assert!(lx.mention().next_rescan_deadline().is_some());

    // 显式标脏时下一轮事件循环即刻扫描，不再返回未来 TTL。
    lx.mark_mention_cache_dirty();
    assert!(lx.mention().next_rescan_deadline().is_none());

    // 关闭面板后无唤醒时刻。
    let (generation, _) = lx.take_mention_scan_request().expect("dirty rescan");
    assert!(lx.apply_mention_entries(generation, Path::new(ROOT), entries()));
    assert!(lx.mention().next_rescan_deadline().is_some());
    assert!(lx.mention_escape());
    assert!(lx.mention().next_rescan_deadline().is_none());
}

#[test]
fn new_session_and_ttl_trigger_swr_rescan_without_clearing_stale_cache() {
    let mut lx = ready("@main", entries());
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@main.rs ");

    // 新开 `@` 会话：立即使用旧缓存呈现面板（无 Loading 闪烁），同时发起后台 SWR 重扫。
    lx.insert_char('@');
    assert!(lx.mention_open(), "旧缓存立即呈现，零闪烁");
    assert_eq!(
        lx.mention().view(&lx.input, lx.cursor),
        LxMentionView::Items
    );
    let (generation, root) = lx
        .take_mention_scan_request()
        .expect("新会话必须触发后台 SWR 重扫");
    assert!(lx.apply_mention_entries(generation, &root, entries()));
    assert!(lx.take_mention_scan_request().is_none(), "刚刷新完不再重扫");

    // 模拟经过 5s TTL 后触发后台重扫。
    let mut mention = LxMention::default();
    mention.set_root(Some(std::path::PathBuf::from(ROOT)), "@", 1);
    mention.refresh("@", 1);
    let (generation, root) = mention.take_scan_request().expect("initial scan");
    assert!(mention.apply_entries(generation, &root, entries(), "@", 1));
    assert!(mention.take_scan_request().is_none());
    if let Some(past) = std::time::Instant::now()
        .checked_sub(markdown::MENTION_CACHE_TTL + std::time::Duration::from_secs(1))
    {
        mention.cached_at = Some(past);
        assert!(
            mention.take_scan_request().is_some(),
            "超过 TTL 后自动发起 SWR 重扫"
        );
    }
}

#[test]
fn remote_tab_mouse_switch_and_select_syncs_state_remote_config() {
    let mut state = crate::app::state::AppState::standalone_lx();
    state.remote_config = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-1".into(),
            name: "prod".into(),
            os: Some(crate::config::remote::RemoteOs::Linux),
            ip: "10.0.0.1".into(),
            username: "root".into(),
            auth_type: crate::config::remote::RemoteAuthType::Password,
            password: "secret".into(),
            private_key_path: String::new(),
            passphrase: String::new(),
            host_key_fingerprint: None,
        }],
    };
    let pane = state.active_tab().layout.focus();
    state.pane_mut_anywhere(pane).unwrap().lx.insert_char('@');
    let remote_tab_idx = MentionTab::ALL
        .iter()
        .position(|t| *t == MentionTab::Remote)
        .expect("remote tab index");
    assert!(crate::app::update::switch_lx_mention_tab(
        &mut state,
        pane,
        remote_tab_idx
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention_filtered_remote_hosts()
            .len(),
        1
    );
    assert!(crate::app::update::select_lx_mention(&mut state, pane, 0));
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.input,
        "@[refer-remote](remote-1) "
    );
}
