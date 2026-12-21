//! `TaskTab::External` 就地弹出的 `ask` / `approval` 渲染：底部接管、上方详情保留、
//! 外部原生权限与 URL 安全确认的上下文行，以及其它后台页不渲染弹窗。

use super::super::ask::{AskChrome, AskLayout};
use super::*;
use crate::app::state::{
    ApprovalState, AskState, ExternalApprovalOption, RequestKey, TaskPage, TaskTab,
};
use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};
use crate::chat::tools::ask::{AskOption, AskQuestion};
use crate::ui::text;

fn key() -> RequestKey {
    RequestKey {
        pane: crate::tiling::PaneId::alloc(),
        session: "sess-ext-popup".into(),
        generation: 1,
    }
}

fn request(command: &str) -> SandboxApprovalRequest {
    SandboxApprovalRequest {
        kind: SandboxApprovalKind::Escalation,
        command: command.into(),
        from_cwd: None,
        cwd: "/ws/demo".into(),
        justification: "needs access".into(),
        prefix_rule: None,
        additional: None,
        denial_excerpt: None,
        source: Some("opencode · Fix auth".into()),
    }
}

fn option(label: &str, description: &str) -> AskOption {
    AskOption {
        label: label.into(),
        description: description.into(),
        preview: None,
    }
}

fn question(id: &str, options: Vec<AskOption>) -> AskQuestion {
    AskQuestion {
        id: id.into(),
        header: id.into(),
        question: format!("{id}?"),
        multi_select: false,
        options,
    }
}

fn lx_with_area(task: TaskPage) -> Lx {
    let mut lx = Lx::default();
    lx.task = Some(task);
    lx
}

fn external_page() -> TaskPage {
    TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    }
}

fn lines(lx: &Lx, width: u16, height: u16) -> Vec<String> {
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    super::super::render(area, &mut buf, lx, true, None, &mut PaneCache::default());
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect()
        })
        .collect()
}

fn row_of(lines: &[String], needle: &str) -> Option<usize> {
    lines.iter().position(|line| line.contains(needle))
}

#[test]
fn ask_on_external_takes_over_bottom_and_keeps_detail_above() {
    let mut lx = lx_with_area(external_page());
    lx.ask = Some(
        AskState::new(
            key(),
            "call-1".into(),
            vec![question(
                "layout",
                vec![option("two columns", "side by side"), option("stacked", "")],
            )],
        )
        .with_source("opencode · Fix auth"),
    );

    let area = Rect::new(0, 0, 80, 24);
    assert!(
        super::super::ask_rect(area, &lx).is_some(),
        "External 页的挂起提问必须就地占位"
    );
    assert!(
        super::super::external_popup_active(&lx),
        "审批/提问弹窗在 External 页必须被识别"
    );

    let rendered = lines(&lx, 80, 24);
    let joined = rendered.join("\n");
    assert!(
        joined.contains(text::LX_TASK_EXTERNAL_EMPTY),
        "上方详情保留"
    );
    let detail_row = row_of(&rendered, text::LX_TASK_EXTERNAL_EMPTY).expect("detail row");
    let header_row = row_of(&rendered, "opencode · Fix auth").expect("source header");
    let question_row = row_of(&rendered, "layout?").expect("question row");
    assert!(
        detail_row < header_row && header_row < question_row,
        "详情 → 来源头 → 题干：{rendered:#?}"
    );
    assert!(joined.contains("two columns"));
    assert!(
        !joined.contains(text::LX_TASK_EXTERNAL_SEARCH_PLACEHOLDER),
        "列表让位"
    );

    // 命中仍与绘制同源：选项行点击必须落到同一个选项。
    let option_row = row_of(&rendered, "two columns").expect("option row");
    let hit = super::super::ask_hit(
        area,
        &lx,
        area.x + 10,
        u16::try_from(option_row).unwrap_or(0),
    );
    assert_eq!(hit, Some(crate::app::state::AskHit::Option(0)));
}

#[test]
fn free_text_question_renders_inline_editor_placeholder_and_cursor() {
    let mut lx = lx_with_area(external_page());
    lx.ask = Some(AskState::new(
        key(),
        "call-1".into(),
        vec![question("answer", Vec::new())],
    ));

    let area = Rect::new(0, 0, 80, 24);
    let rendered = lines(&lx, 80, 24);
    let joined = rendered.join("\n");
    assert!(
        joined.contains(text::agent::ASK_ANSWER_PLACEHOLDER),
        "{joined}"
    );
    assert!(
        !joined.contains(text::agent::ASK_OTHER_LABEL),
        "纯自由文本不画 Other"
    );
    assert!(joined.contains(text::agent::ASK_FOOTER_KEYS_FREE_TEXT));
    let editor_row = row_of(&rendered, text::agent::ASK_ANSWER_PLACEHOLDER).expect("editor row");
    let ask = super::super::ask_rect(area, &lx).expect("ask rect");
    assert!(
        super::super::ask_editor_cell_at(
            area,
            &lx,
            ask.x + 6,
            u16::try_from(editor_row).unwrap_or(0)
        )
        .is_some(),
        "自由文本编辑框必须可点"
    );
    // 光标必须落在编辑框正文列上，且始终在 ask 面板内。
    let mut buf = Buffer::empty(area);
    let cursor = super::super::render(area, &mut buf, &lx, true, None, &mut PaneCache::default())
        .expect("focused free-text editor cursor");
    assert!(
        ask.contains((cursor.1, cursor.0).into()),
        "cursor {cursor:?} outside {ask:?}"
    );
    assert_eq!(usize::from(cursor.0), editor_row, "光标与占位符同一行");
}

#[test]
fn external_approval_shows_queue_counter_when_multiple_are_pending() {
    let mut lx = lx_with_area(external_page());
    for call in ["extperm:a", "extperm:b"] {
        lx.approvals
            .push_back(ApprovalState::new_external_permission(
                key(),
                call.into(),
                request("npm install"),
                vec![ExternalApprovalOption {
                    option_id: "allow_once".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                }],
                false,
                None,
                None,
            ));
    }
    let rendered = lines(&lx, 90, 30);
    let joined = rendered.join("\n");
    assert!(joined.contains("1/2"), "队列计数必须出现：{joined}");
}

#[test]
fn source_header_plus_queue_counter_shifts_rows_by_one() {
    let mut lx = lx_with_area(external_page());
    lx.ask = Some(
        AskState::new(
            key(),
            "call-1".into(),
            vec![question("pick", vec![option("a", ""), option("b", "")])],
        )
        .with_source("opencode · Fix auth"),
    );
    lx.ask_queue.push_back(AskState::new(
        key(),
        "call-2".into(),
        vec![question("second", vec![option("x", "")])],
    ));

    let rendered = lines(&lx, 80, 24);
    let header_row = row_of(&rendered, "opencode · Fix auth").expect("source header");
    assert!(
        rendered[header_row].contains("1/2"),
        "队列计数右对齐：{}",
        rendered[header_row]
    );
}

#[test]
fn external_permission_renders_description_diff_and_source_above_list() {
    let mut lx = lx_with_area(external_page());
    lx.approvals
        .push_back(ApprovalState::new_external_permission(
            key(),
            "extperm:call".into(),
            request("npm install"),
            vec![
                ExternalApprovalOption {
                    option_id: "allow_once".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                },
                ExternalApprovalOption {
                    option_id: "reject_once".into(),
                    name: "Reject".into(),
                    kind: "reject_once".into(),
                },
            ],
            true,
            Some("install dependencies".into()),
            Some("+ added 2 packages\n- removed 0".into()),
        ));

    let area = Rect::new(0, 0, 90, 30);
    assert!(super::super::approval_visible(&lx));
    let panel = super::super::approval_layout(area, &lx).expect("approval panel");
    let rects = super::super::task_rects(area, &lx).expect("task rects");
    assert_eq!(
        panel.rect.bottom(),
        rects.list.y,
        "面板压住列表上沿、不重叠"
    );
    assert!(panel.rect.top() >= area.y);

    let rendered = lines(&lx, 90, 30);
    let joined = rendered.join("\n");
    assert!(
        joined.contains(text::LX_TASK_EXTERNAL_EMPTY),
        "上方详情仍可见"
    );
    for needle in [
        text::LX_EXTERNAL_APPROVAL_TITLE,
        "opencode · Fix auth",
        text::LX_APPROVAL_COMMAND_LABEL,
        "npm install",
        text::LX_EXTERNAL_APPROVAL_DESCRIPTION_LABEL,
        "install dependencies",
        text::LX_EXTERNAL_APPROVAL_DIFF_LABEL,
        "Allow once",
        "Reject",
        text::LX_APPROVAL_OPT_ALLOW_ALL,
        text::agent::CWD_PREFIX,
    ] {
        assert!(joined.contains(needle), "缺少 {needle:?}：{rendered:#?}");
    }
    assert!(joined.contains(text::LX_EXTERNAL_APPROVAL_FOOTER));
}

#[test]
fn external_url_confirmation_shows_message_host_and_full_url() {
    let mut lx = lx_with_area(external_page());
    lx.approvals.push_back(ApprovalState::new_external_url(
        key(),
        "exturl:call".into(),
        request("https://example.com/oauth?code=abc"),
        "elicit-1".into(),
        "example.com".into(),
        "https://example.com/oauth?code=abc".into(),
        "the agent needs you to sign in".into(),
    ));

    let rendered = lines(&lx, 96, 30);
    let joined = rendered.join("\n");
    for needle in [
        text::LX_EXTERNAL_URL_TITLE,
        "opencode · Fix auth",
        text::LX_EXTERNAL_APPROVAL_MESSAGE_LABEL,
        "the agent needs you to sign in",
        text::LX_EXTERNAL_APPROVAL_HOST_LABEL,
        "example.com",
        text::LX_EXTERNAL_APPROVAL_URL_LABEL,
        "https://example.com/oauth?code=abc",
        text::LX_EXTERNAL_URL_OPT_OPEN,
        text::LX_EXTERNAL_URL_OPT_DECLINE,
        text::LX_EXTERNAL_URL_OPT_CANCEL,
    ] {
        assert!(joined.contains(needle), "缺少 {needle:?}：{rendered:#?}");
    }
}

#[test]
fn approval_anchors_above_ask_when_both_are_pending() {
    let mut lx = lx_with_area(external_page());
    lx.ask = Some(AskState::new(
        key(),
        "call-1".into(),
        vec![question("pick", vec![option("a", "")])],
    ));
    lx.approvals
        .push_back(ApprovalState::new_external_permission(
            key(),
            "extperm:call".into(),
            request("npm install"),
            vec![ExternalApprovalOption {
                option_id: "allow_once".into(),
                name: "Allow once".into(),
                kind: "allow_once".into(),
            }],
            false,
            None,
            None,
        ));

    let area = Rect::new(0, 0, 90, 36);
    let ask = super::super::ask_rect(area, &lx).expect("ask rect");
    let panel = super::super::approval_layout(area, &lx).expect("approval panel");
    assert_eq!(panel.rect.bottom(), ask.y, "审批压在 ask 面板上沿");
}

#[test]
fn other_background_tabs_hide_and_do_not_take_over_popups() {
    for tab in [TaskTab::Processes, TaskTab::Agents, TaskTab::Btw] {
        let mut lx = lx_with_area(TaskPage {
            tab,
            ..TaskPage::default()
        });
        lx.ask = Some(AskState::new(
            key(),
            "call-1".into(),
            vec![question("pick", vec![option("secret-option", "")])],
        ));
        lx.approvals
            .push_back(ApprovalState::new_external_permission(
                key(),
                "extperm:call".into(),
                request("npm install"),
                vec![ExternalApprovalOption {
                    option_id: "allow_once".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                }],
                false,
                None,
                None,
            ));

        let area = Rect::new(0, 0, 90, 30);
        assert!(!super::super::approval_visible(&lx), "{tab:?} 不展示审批");
        assert!(
            super::super::ask_rect(area, &lx).is_none(),
            "{tab:?} 不展示 ask"
        );
        assert!(!super::super::external_popup_active(&lx));
        let rendered = lines(&lx, 90, 30);
        let joined = rendered.join("\n");
        assert!(
            !joined.contains("secret-option"),
            "{tab:?} 不渲染 ask：{joined}"
        );
        assert!(
            !joined.contains("Allow once"),
            "{tab:?} 不渲染审批：{joined}"
        );
    }
}

fn permission_approval(
    command: &str,
    description: Option<&str>,
    diff: Option<&str>,
) -> ApprovalState {
    ApprovalState::new_external_permission(
        key(),
        "extperm:call".into(),
        request(command),
        vec![ExternalApprovalOption {
            option_id: "allow_once".into(),
            name: "Allow once".into(),
            kind: "allow_once".into(),
        }],
        false,
        description.map(str::to_string),
        diff.map(str::to_string),
    )
}

#[test]
fn ask_layout_keeps_one_option_row_and_tabs_above_footer_in_tiny_panes() {
    let mut lx = lx_with_area(external_page());
    lx.ask = Some(
        AskState::new(
            key(),
            "call-1".into(),
            vec![
                question("first", vec![option("a", "")]),
                question("second", vec![option("b", "")]),
            ],
        )
        .with_source("opencode · Fix auth"),
    );
    lx.ask_queue.push_back(AskState::new(
        key(),
        "call-2".into(),
        vec![question("third", vec![option("c", "")])],
    ));

    for height in [3u16, 4, 5] {
        let panel = Rect::new(0, 0, 60, height);
        let lay = AskLayout::compute(panel, lx.ask.as_ref().expect("ask"), AskChrome::of(&lx));
        assert!(
            lay.options.height >= 1,
            "height {height}: 选项区不能归零（得到 {:?}）",
            lay.options
        );
        assert!(
            lay.options.y >= lay.top_rule.y,
            "height {height}: 选项不得跑到顶线之上"
        );
        for (index, tab) in &lay.tabs {
            assert!(
                tab.y < lay.footer.y,
                "height {height}: tab {index} 覆盖底栏（tab {tab:?} / footer {:?}）",
                lay.footer
            );
        }
    }
}

#[test]
fn approval_suppresses_ask_editor_cursor() {
    let external = lx_with_area(external_page());
    let main = Lx::default();
    for (label, mut lx) in [("external", external), ("main", main)] {
        lx.ask = Some(AskState::new(
            key(),
            "call-1".into(),
            vec![question("answer", Vec::new())],
        ));
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        assert!(
            super::super::render(area, &mut buf, &lx, true, None, &mut PaneCache::default())
                .is_some(),
            "{label}: 无审批时自由文本编辑框应有光标"
        );

        lx.approvals
            .push_back(permission_approval("npm install", None, None));
        assert!(super::super::approval_visible(&lx), "{label}: 审批可见");
        let mut buf = Buffer::empty(area);
        assert!(
            super::super::render(area, &mut buf, &lx, true, None, &mut PaneCache::default())
                .is_none(),
            "{label}: 审批持有焦点时 ask 光标必须熄灭"
        );
    }
}

#[test]
fn header_keeps_queue_counter_when_source_is_too_long() {
    let mut lx = lx_with_area(external_page());
    lx.ask = Some(
        AskState::new(
            key(),
            "call-1".into(),
            vec![question("pick", vec![option("a", ""), option("b", "")])],
        )
        .with_source("opencode · a very long external agent title that cannot fit"),
    );
    lx.ask_queue.push_back(AskState::new(
        key(),
        "call-2".into(),
        vec![question("second", vec![option("x", "")])],
    ));

    let rendered = lines(&lx, 24, 20);
    let joined = rendered.join("\n");
    assert!(
        joined.contains("1/2"),
        "窄窗格也必须保留右侧排队计数：{rendered:#?}"
    );
}

#[test]
fn approval_context_flattens_control_characters_to_single_line() {
    let mut lx = lx_with_area(external_page());
    lx.approvals.push_back(permission_approval(
        "npm\ninstall\t--save\r\n",
        Some("add\tdev\ndependencies"),
        Some("+ added\n- removed"),
    ));

    let rendered = lines(&lx, 90, 30);
    let joined = rendered.join("\n");
    for needle in [
        "npm install --save",
        "add dev dependencies",
        "+ added",
        "- removed",
    ] {
        assert!(joined.contains(needle), "缺少 {needle:?}：{rendered:#?}");
    }
    for row in &rendered {
        for control in ['\r', '\n', '\t'] {
            assert!(
                !row.contains(control),
                "控制字符 {control:?} 泄漏到单行上下文：{rendered:#?}"
            );
        }
    }
}

#[test]
fn url_approval_trims_cwd_first_when_height_is_tight() {
    let mut lx = lx_with_area(external_page());
    lx.approvals.push_back(ApprovalState::new_external_url(
        key(),
        "exturl:call".into(),
        request("https://example.com/oauth?code=abc"),
        "elicit-1".into(),
        "example.com".into(),
        "https://example.com/oauth?code=abc".into(),
        "sign in to continue".into(),
    ));

    // List height is constant; pick the pane height so `above == base_rows + 3`
    // (3 options + 5 base rows, so only one context line has to go).
    let probe = Rect::new(0, 0, 96, 60);
    let list_h = super::super::task_rects(probe, &lx)
        .expect("task rects")
        .list
        .height;
    let area = Rect::new(0, 0, 96, list_h + 12);
    let rects = super::super::task_rects(area, &lx).expect("task rects");
    assert_eq!(rects.list.y - area.y, 11, "above 必须是 base_rows + 3");

    let rendered = lines(&lx, 96, area.height);
    let joined = rendered.join("\n");
    for needle in [
        text::LX_EXTERNAL_APPROVAL_HOST_LABEL,
        "example.com",
        text::LX_EXTERNAL_APPROVAL_URL_LABEL,
        "https://example.com/oauth?code=abc",
        text::LX_EXTERNAL_APPROVAL_MESSAGE_LABEL,
        "sign in to continue",
    ] {
        assert!(joined.contains(needle), "缺少 {needle:?}：{rendered:#?}");
    }
    assert!(
        !joined.contains(text::agent::CWD_PREFIX),
        "高度紧张时 cwd 必须最先被裁掉：{rendered:#?}"
    );
}
