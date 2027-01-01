//! End-to-end event-loop & rendering verification tests for `lx` session working directory switching.
//!
//! Covers:
//! 1. `/cd` slash command adoption -> `[path]` argument hint -> typing subdirectory & `Enter` ->
//!    `Effect::ChangeSessionCwd` -> `pump_chat_streams` + async `FinishManualCd` ->
//!    `active_cwd`, `@` mention root sync, in-pane toast, and `lx_cwd_switched()` top-rule style.
//! 2. Mouse press/release clicking `■ Change directory` tool card and `◆ Working directory` system card
//!    in rendered `lx` history toggles expansion.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use unicode_width::UnicodeWidthStr;

use super::test_support::mouse;
use super::*;
use crate::app::effects::Effect;
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, CwdSwitchNoticeView,
    CwdToolDetailView, LxChat, SlashPanel, ToolCallView, ToolDetailView, ToolStatus, ToolSummary,
};
use crate::app::toast::ToastKind;
use crate::app::update;
use crate::chat::events::PartKind;
use crate::chat::tools::cwd::{abbreviate_home, canonical_or_self};
use crate::config::Config;
use crate::db::chat::CwdSwitchSource;
use crate::db::service::Persistence;
use crate::event::session::Geometry;
use crate::tiling::PaneId;
use crate::ui;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    root: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "lx-tui-cwd-event-{}-{label}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create temp root");
        Self { root }
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Harness {
    state: AppState,
    pane: PaneId,
    config: Config,
    geo: Geometry,
    cache: ui::RenderCache,
}

impl Harness {
    fn new(screen: Rect) -> Self {
        let config = Config::default();
        let mut state = AppState::standalone_lx();
        let pane = state.standalone_pane_id().expect("standalone pane");
        update::resize_standalone_lx(&mut state, screen);
        let geo = Geometry {
            screen,
            rects: vec![(pane, screen)],
            view: ui::standalone::view(screen),
        };
        Self {
            state,
            pane,
            config,
            geo,
            cache: ui::RenderCache::default(),
        }
    }

    fn set_workspace(&mut self, dir: &Path) {
        let canonical = canonical_or_self(dir);
        self.state.workspaces[0].cwd = Some(canonical.clone());
        if let Some(target) = self.state.pane_mut_anywhere(self.pane) {
            target.cwd = Some(canonical);
        }
        update::sync_lx_mention_root(&mut self.state, self.pane);
    }

    fn chat(&self) -> &LxChat {
        &self.state.pane_anywhere(self.pane).expect("pane").lx.chat
    }

    fn lx(&self) -> &crate::app::state::Lx {
        &self.state.pane_anywhere(self.pane).expect("pane").lx
    }

    fn render(&mut self) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(
            self.geo.screen.width,
            self.geo.screen.height,
        ))
        .expect("test backend");
        let rects = self.geo.rects.clone();
        update::resolve_lx_history(&mut self.state, &rects, &mut self.cache);
        update::resolve_task_output_visible(&mut self.state, &rects);
        update::resolve_task_agents_visible(&mut self.state, &rects, &mut self.cache);
        update::resolve_task_btw_visible(&mut self.state, &rects, &mut self.cache);
        terminal
            .draw(|f| ui::render_cached(f, &self.state, &self.config, &mut self.cache))
            .expect("draw succeeds");
        terminal.backend().buffer().clone()
    }

    fn key(&mut self, key: KeyEvent) {
        let mut sessions = HashMap::new();
        let mut dirty = false;
        handle_terminal_event(
            TerminalEvent::Key(key),
            &mut self.state,
            &mut sessions,
            &self.geo,
            &self.config,
            &mut self.cache,
            &mut dirty,
        );
    }

    fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            self.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
    }

    fn mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) {
        let mut sessions = HashMap::new();
        let mut dirty = false;
        handle_terminal_event(
            mouse(kind, col, row),
            &mut self.state,
            &mut sessions,
            &self.geo,
            &self.config,
            &mut self.cache,
            &mut dirty,
        );
    }

    fn click(&mut self, col: u16, row: u16) {
        self.mouse(MouseEventKind::Down(MouseButton::Left), col, row);
        self.mouse(MouseEventKind::Up(MouseButton::Left), col, row);
    }
}

fn row_text_with_cols(buf: &Buffer, area: Rect, y: u16) -> (String, Vec<(usize, u16)>) {
    let mut text = String::new();
    let mut byte_to_col = Vec::new();
    let mut x = area.x;
    while x < area.right() {
        let sym = buf[(x, y)].symbol();
        let w = sym.width().max(1) as u16;
        byte_to_col.push((text.len(), x));
        text.push_str(sym);
        x = x.saturating_add(w);
    }
    (text.trim_end().to_string(), byte_to_col)
}

fn area_lines(buf: &Buffer, area: Rect) -> Vec<String> {
    (area.y..area.bottom())
        .map(|y| row_text_with_cols(buf, area, y).0)
        .collect()
}

fn find_text_pos(buf: &Buffer, area: Rect, needle: &str) -> Option<(u16, u16)> {
    for y in area.y..area.bottom() {
        let (line, cols) = row_text_with_cols(buf, area, y);
        if let Some(byte_idx) = line.find(needle) {
            let col = cols
                .iter()
                .rev()
                .find(|(b, _)| *b <= byte_idx)
                .map(|(_, c)| *c)
                .unwrap_or(area.x);
            return Some((col, y));
        }
    }
    None
}

#[tokio::test]
async fn slash_cd_flow_switches_cwd_syncs_mention_and_highlights_top_rule() {
    let temp = TempDir::new("slash-cd");
    let ws = temp.path().join("ws");
    let sub = ws.join("sub");
    std::fs::create_dir_all(&sub).expect("create subdir");
    let canonical_sub = canonical_or_self(&sub);

    let mut h = Harness::new(Rect::new(0, 0, 120, 30));
    h.set_workspace(&ws);
    // D5：消息列表非空才允许执行 /cd。
    h.state
        .pane_mut_anywhere(h.pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .push(ChatMessageView {
            id: "u0".into(),
            sequence: 0,
            turn_index: 0,
            role: "user".into(),
            status: "complete".into(),
            kind: "chat".into(),
            shell: None,
            steps: Vec::new(),
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_context: None,
        });

    // 1. Type `/cd` -> slash panel opens -> Enter opens `/cd` secondary panel with `/cd ` and `[path]` argument hint.
    h.type_text("/cd");
    assert!(matches!(
        h.lx().slash.as_ref(),
        Some(SlashPanel::Commands { .. })
    ));

    h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(h.lx().slash.as_ref(), Some(SlashPanel::Cd(_))));
    assert_eq!(h.lx().input, "/cd ");
    assert_eq!(h.lx().active_argument_hint(), Some("[path]"));

    // 2. Type subdirectory path and press Enter -> queues Effect::ChangeSessionCwd.
    h.type_text("sub");
    assert_eq!(h.lx().input, "/cd sub");
    h.state.effects.clear();
    h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        h.state.effects.iter().any(|effect| matches!(
            effect,
            Effect::ChangeSessionCwd {
                pane,
                raw_path,
                ..
            } if *pane == h.pane && raw_path == "sub"
        )),
        "Enter on `/cd sub` should queue Effect::ChangeSessionCwd: {:?}",
        h.state.effects
    );

    // 3. Dispatch through `pump_chat_streams` and apply async `FinishManualCd` completion.
    let mut streams = crate::event::chat::ChatStreams::default();
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    streams.set_event_sender(sender.clone());
    let persistence = Persistence::without_database();

    crate::event::chat::pump_chat_streams(&mut h.state, &mut streams, &sender, &persistence);
    let AppEvent::AgentHost(host_event) =
        tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("manual cd timeout")
            .expect("manual cd event")
    else {
        panic!("expected AgentHost event from pump_chat_streams");
    };
    assert!(crate::event::chat::handle_agent_host_event(
        &mut h.state,
        &mut streams,
        &persistence,
        host_event,
    ));

    // 4. Verify active_cwd, @ mention root sync, and in-pane toast.
    assert_eq!(
        h.lx().cwd_switch.active_cwd.as_ref(),
        Some(&canonical_sub),
        "active_cwd should update to canonical subdirectory"
    );
    assert_eq!(
        h.lx().mention().root(),
        Some(canonical_sub.as_path()),
        "@ mention root should sync to switched cwd"
    );
    let expected_toast = crate::ui::text::cwd_switched_toast(&abbreviate_home(&canonical_sub));
    assert_eq!(
        h.lx().toast.as_ref().map(|t| (t.kind, t.message.as_str())),
        Some((ToastKind::Default, expected_toast.as_str()))
    );
    assert!(h.state.toast.is_none(), "lx toast must stay in-pane");

    // 5. Render buffer and verify input top-rule shows switched cwd with `lx_cwd_switched()` style.
    let buf = h.render();
    let pane_area = h.state.pane_inner(h.geo.screen);
    let (_, top_rule_y) = find_text_pos(&buf, pane_area, "Workspace Write")
        .expect("input top-rule with Workspace Write should render");
    let expected_style = ui::style::lx_cwd_switched();
    let expected_fg = expected_style.fg.unwrap_or(Color::Reset);

    let (top_rule_text, cols) = row_text_with_cols(&buf, pane_area, top_rule_y);
    let abbr = abbreviate_home(&canonical_sub);
    let max_label_end = top_rule_text
        .find("Workspace Write")
        .expect("Workspace Write on top rule");
    let cwd_slice = &top_rule_text[..max_label_end];
    let cwd_byte_offset = cwd_slice.find(&abbr).unwrap_or_else(|| {
        panic!("top-rule should display switched cwd `{abbr}`: {top_rule_text:?}")
    });
    let label_start_x = cols
        .iter()
        .rev()
        .find(|(byte, _)| *byte <= cwd_byte_offset)
        .map(|(_, col)| *col)
        .expect("start col for cwd label");
    let label_end_x = cols
        .iter()
        .find(|(byte, _)| *byte >= cwd_byte_offset + abbr.len())
        .map(|(_, col)| *col)
        .unwrap_or(pane_area.right());
    let mut styled_cells = 0usize;
    for x in label_start_x..label_end_x {
        let cell = &buf[(x, top_rule_y)];
        assert_eq!(
            cell.fg, expected_fg,
            "switched cwd cell at col {x} should use lx_cwd_switched() fg: {top_rule_text:?}"
        );
        assert!(
            cell.modifier.contains(expected_style.add_modifier),
            "switched cwd cell at col {x} should keep accent modifiers"
        );
        styled_cells += 1;
    }
    assert!(styled_cells > 0, "expected styled cwd cells on top-rule");
}

#[test]
fn clicking_change_directory_tool_card_and_working_directory_system_card_toggles_expansion() {
    let mut h = Harness::new(Rect::new(0, 0, 100, 30));

    let mut call = ToolCallView::new("call-cd-1", "change_directory", 0);
    call.status = ToolStatus::Completed;
    call.arguments_json = r#"{"directory":"../sub","reason":"verify click"}"#.into();
    call.summary = Some(Box::new(ToolSummary {
        path: Some("/ws/sub".into()),
        ..Default::default()
    }));
    call.detail = Some(Box::new(ToolDetailView::Cwd(CwdToolDetailView {
        from: "/ws/main".into(),
        to: "/ws/sub".into(),
        changed: true,
        reason: Some("verify click".into()),
        context_update_text: None,
    })));

    if let Some(target) = h.state.pane_mut_anywhere(h.pane) {
        let chat = &mut target.lx.chat;
        chat.follow_bottom = true;
        chat.messages = vec![
            ChatMessageView {
                sequence: 0,
                id: "u0".into(),
                role: "user".into(),
                status: "complete".into(),
                turn_index: 0,
                kind: "chat".into(),
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "switch dir".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: Vec::new(),
                turn_output_tokens: None,
                decode_ms: None,
                turn_context: None,
            },
            ChatMessageView {
                sequence: 1,
                id: "a1".into(),
                role: "assistant".into(),
                status: "complete".into(),
                turn_index: 0,
                kind: "chat".into(),
                shell: None,
                steps: vec![AssistantStepView::Tool { position: 0, call }],
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: Vec::new(),
                turn_output_tokens: None,
                decode_ms: None,
                turn_context: None,
            },
        ];
        target.lx.cwd_switch.set_switches(vec![CwdSwitchNoticeView {
            id: "csw-1".into(),
            sequence: 2,
            from_cwd: "/ws/sub".into(),
            to_cwd: "/ws/other".into(),
            source: CwdSwitchSource::User,
            injected_prompt: "Preview line 1\nPreview line 2\nPreview line 3\nHidden line 4".into(),
            created_at_ms: 1_761_300_000_000,
        }]);
    }

    // 1. Initial render: `■ Change directory` directly shows full tree; `◆ Working directory` starts collapsed.
    let buf = h.render();
    let lines = area_lines(&buf, h.geo.screen).join("\n");
    assert!(
        lines.contains("■ Change directory\n") || lines.contains("■ Change directory "),
        "{lines}"
    );
    assert!(
        lines.contains("├─ reason: verify click")
            && lines.contains("├─ from: /ws/main")
            && lines.contains("└─ to: /ws/sub"),
        "Change directory should directly show reason/from/to:\n{lines}"
    );
    assert!(lines.contains("◆ Working directory"), "{lines}");
    assert!(lines.contains("Preview line 1"), "{lines}");
    assert!(!lines.contains("Hidden line 4"), "{lines}");

    // 2. Click `■ Change directory` header row -> no-op (already directly shown).
    let (cd_x, cd_y) = find_text_pos(&buf, h.geo.screen, "Change directory")
        .expect("Change directory card visible");
    h.click(cd_x, cd_y);
    assert!(
        !h.chat().detail_is_expanded("a1", "call-cd-1"),
        "Change directory has no collapsible region"
    );

    // 3. Click `◆ Working directory` collapsible prompt preview -> expands hidden line.
    let (wd_x, wd_y) = find_text_pos(&buf, h.geo.screen, "Preview line 1")
        .expect("Working directory preview row visible");
    h.click(wd_x, wd_y);

    let buf_after_sys_expand = h.render();
    let text_after_sys_expand = area_lines(&buf_after_sys_expand, h.geo.screen).join("\n");
    assert!(
        text_after_sys_expand.contains("Hidden line 4"),
        "clicking Working directory preview should expand full prompt:\n{text_after_sys_expand}"
    );
    assert!(
        h.lx().cwd_switch.is_expanded("csw-1"),
        "cwd switch notice should be expanded"
    );

    // 5. Click `◆ Working directory` body again -> collapses back.
    let (wd_x2, wd_y2) = find_text_pos(&buf_after_sys_expand, h.geo.screen, "Hidden line 4")
        .expect("Working directory expanded line visible");
    h.click(wd_x2, wd_y2);

    let buf_after_sys_collapse = h.render();
    let text_after_sys_collapse = area_lines(&buf_after_sys_collapse, h.geo.screen).join("\n");
    assert!(
        !text_after_sys_collapse.contains("Hidden line 4"),
        "clicking Working directory body again should collapse prompt:\n{text_after_sys_collapse}"
    );
    assert!(
        !h.lx().cwd_switch.is_expanded("csw-1"),
        "cwd switch notice should be collapsed"
    );
}

#[test]
fn paste_while_cd_panel_open_refreshes_filter_skips_paste_panel_and_closes_on_multiline() {
    let temp = TempDir::new("cd-paste");
    let ws = temp.path().join("ws");
    let target_dir = temp.path().join("zq9target-repo");
    let other_dir = temp.path().join("other-repo");
    std::fs::create_dir_all(&ws).expect("create ws");
    std::fs::create_dir_all(&target_dir).expect("create target_dir");
    std::fs::create_dir_all(&other_dir).expect("create other_dir");
    let canon_ws = canonical_or_self(&ws);
    let canon_target = canonical_or_self(&target_dir);
    let canon_other = canonical_or_self(&other_dir);

    let mut h = Harness::new(Rect::new(0, 0, 120, 30));
    h.set_workspace(&canon_ws);
    assert!(update::apply_session_cwd_switched(
        &mut h.state,
        h.pane,
        None,
        &canon_target,
        None,
        true,
        true,
    ));
    assert!(update::apply_session_cwd_switched(
        &mut h.state,
        h.pane,
        None,
        &canon_other,
        None,
        true,
        true,
    ));

    let paste = |h: &mut Harness, text: String| {
        let mut sessions = HashMap::new();
        let mut dirty = false;
        handle_terminal_event(
            TerminalEvent::Paste(text),
            &mut h.state,
            &mut sessions,
            &h.geo,
            &h.config,
            &mut h.cache,
            &mut dirty,
        );
        dirty
    };

    // 1. 打开 `/cd ` 面板后粘贴普通文本过滤词 -> 实时刷新 CdPanel 过滤结果。
    h.type_text("/cd ");
    assert!(matches!(h.lx().slash.as_ref(), Some(SlashPanel::Cd(_))));
    assert!(paste(&mut h, "zq9target".into()));
    assert_eq!(h.lx().input, "/cd zq9target");
    let Some(SlashPanel::Cd(panel)) = h.lx().slash.as_ref() else {
        panic!("expected CdPanel after text paste");
    };
    assert_eq!(panel.query, "zq9target");
    assert_eq!(panel.filtered.len(), 1);
    assert_eq!(
        panel.active_entry().map(|e| e.path.as_path()),
        Some(canon_target.as_path())
    );

    // 2. 清空回到 `/cd ` 后粘贴磁盘上存在的目录路径 -> 跳过 PastePanel，直接写入字面量并刷新过滤。
    h.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(h.lx().input.is_empty());
    h.type_text("/cd ");
    assert!(matches!(h.lx().slash.as_ref(), Some(SlashPanel::Cd(_))));

    let target_str = canon_target.to_string_lossy().into_owned();
    assert!(paste(&mut h, target_str.clone()));
    assert!(
        h.lx().paste_panel().is_none(),
        "CdPanel 打开时粘贴已有目录不得打开 PastePanel"
    );
    assert_eq!(h.lx().input, format!("/cd {target_str}"));
    let Some(SlashPanel::Cd(panel)) = h.lx().slash.as_ref() else {
        panic!("expected CdPanel after existing dir path paste");
    };
    assert_eq!(panel.query, target_str);
    assert_eq!(
        panel.active_entry().map(|e| e.path.as_path()),
        Some(canon_target.as_path())
    );

    // 3. 粘贴短多行文本 -> 写入换行并关闭 CdPanel。
    assert!(paste(&mut h, "\nextra-line".into()));
    assert!(h.lx().slash.is_none(), "粘贴多行文本后应关闭 CdPanel");

    // 4. 达到折叠阈值（5 行）的多行粘贴 -> 打开 TextPastePanel 且不得被 refresh_slash_panel 重开 CdPanel。
    h.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    h.type_text("/cd ");
    assert!(matches!(h.lx().slash.as_ref(), Some(SlashPanel::Cd(_))));
    assert!(paste(&mut h, "l1\nl2\nl3\nl4\nl5".into()));
    assert!(
        h.lx().text_paste_panel().is_some(),
        "达到阈值时打开长文本折叠面板"
    );
    assert!(
        h.lx().slash.is_none(),
        "TextPastePanel 打开后不得重开 CdPanel"
    );
}
