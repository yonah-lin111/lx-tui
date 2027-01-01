use std::collections::BTreeMap;

use super::*;
use crate::app::prompt::PromptMode;
use crate::app::state::ModelsSnapshot;
use crate::config::ai::{
    AiSettings, ModelConfig, ModelSelection, ProviderConfig, ProviderOptions, ProviderTransport,
};

fn sample_models(with_title_model: bool) -> ModelsSnapshot {
    let mut models = BTreeMap::new();
    models.insert(
        "chat-main".to_string(),
        ModelConfig {
            id: "chat-main".to_string(),
            name: "Chat Main".to_string(),
            transport: None,
            limit: None,
            modalities: None,
            variants: BTreeMap::new(),
            variant: None,
            pricing: None,
            extra: serde_json::Map::new(),
        },
    );
    models.insert(
        "title-fast".to_string(),
        ModelConfig {
            id: "title-fast".to_string(),
            name: "Title Fast".to_string(),
            transport: None,
            limit: None,
            modalities: None,
            variants: BTreeMap::new(),
            variant: None,
            pricing: None,
            extra: serde_json::Map::new(),
        },
    );
    let mut providers = BTreeMap::new();
    providers.insert(
        "p".to_string(),
        ProviderConfig {
            id: "p".to_string(),
            kind: ProviderTransport::OpenaiCompatible,
            name: "Provider".to_string(),
            options: ProviderOptions {
                api_key: Some("test-key".to_string()),
                base_url: "https://api.example.invalid/v1".to_string(),
            },
            models,
            extra: serde_json::Map::new(),
        },
    );
    ModelsSnapshot {
        settings: AiSettings {
            enabled_providers: vec!["p".to_string()],
            providers,
            default_model: Some(ModelSelection {
                provider: "p".to_string(),
                model: "chat-main".to_string(),
                variant: None,
            }),
            recent_models: Vec::new(),
            favorite_models: Vec::new(),
            title_summary: with_title_model.then(|| ModelSelection {
                provider: "p".to_string(),
                model: "title-fast".to_string(),
                variant: None,
            }),
            recap_enabled: true,
            update_plan_enabled: true,
            recap_summary: None,
            compact_summary: None,
            report_summary: None,
            title_language: None,
            stream_idle_timeout_ms: None,
            web_search: Default::default(),
            extra: serde_json::Map::new(),
        },
    }
}

#[test]
fn first_turn_schedules_session_title_and_manual_rename_cancels_it() {
    let mut state = AppState::demo_lx();
    state.models = sample_models(true);
    let pane = state.active_tab().layout.focus();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "Implement session title".into();
    crate::app::update::try_send(&mut state, pane);
    let generation = match &state.pane_anywhere(pane).expect("pane").lx.chat.request {
        crate::app::state::RequestState::Committing { generation, .. } => *generation,
        _ => panic!("expected committing"),
    };
    let committed = TurnCommitted {
        session_id: "sess-title-1".into(),
        user_message_id: "u1".into(),
        assistant_message_id: "a1".into(),
        turn_index: 0,
        user_sequence: 0,
        assistant_sequence: 1,
        revision: 1,
        created_at_ms: 1000,
        attachments: Vec::new(),
        model_switch: None,
    };
    assert!(crate::app::update::on_turn_committed(
        &mut state, pane, generation, &committed
    ));
    let title_effect = state.effects.iter().find_map(|effect| match effect {
        Effect::GenerateSessionTitle {
            session_id,
            initial_title,
            model,
            ..
        } => Some((
            session_id.clone(),
            initial_title.clone(),
            model.model.clone(),
        )),
        _ => None,
    });
    assert_eq!(
        title_effect,
        Some((
            "sess-title-1".to_string(),
            "Implement session title".to_string(),
            "title-fast".to_string()
        )),
        "首轮提交应使用配置的 titleSummary 模型入队 GenerateSessionTitle"
    );
    assert!(state.pending_session_titles.contains("sess-title-1"));

    // 手动 /rename 立即作废在途自动标题生成
    assert!(crate::app::update::rename_session(
        &mut state,
        pane,
        "sess-title-1",
        "Manual Name"
    ));
    assert!(
        !take_pending_session_title(&mut state, "sess-title-1"),
        "手动重命名后自动标题已被作废"
    );

    // 自动标题落库回执或手动重命名回执更新窗格顶边框标题胶囊，且同会话再次改名保持配色槽位稳定
    assert!(apply_generated_session_title(
        &mut state,
        "sess-title-1",
        "Auto Title"
    ));
    let palette_first = {
        let chat = &state.pane_anywhere(pane).expect("pane").lx.chat;
        assert_eq!(chat.session_title.as_deref(), Some("Auto Title"));
        chat.session_title_palette
    };
    assert!(crate::app::update::on_session_renamed(
        &mut state,
        pane,
        "sess-title-1",
        "Manual Name"
    ));
    {
        let chat = &state.pane_anywhere(pane).expect("pane").lx.chat;
        assert_eq!(chat.session_title.as_deref(), Some("Manual Name"));
        assert_eq!(
            chat.session_title_palette, palette_first,
            "同会话改名保持配色槽位稳定不闪烁"
        );
    }

    // /new 解绑会话时清空顶边框标题胶囊，下一次新会话分配不同的配色槽位
    assert!(crate::app::update::new_session(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .session_title,
        None
    );
    let next_chat = &mut state.pane_mut_anywhere(pane).expect("pane").lx.chat;
    next_chat.session_id = Some("sess-title-2".into());
    assert!(next_chat.set_session_title(Some("Second Session".into())));
    assert_ne!(
        next_chat.session_title_palette, palette_first,
        "相邻新会话应分配不同的配色槽位"
    );
    assert!(
        next_chat.set_session_title(Some("   \n\t ".into())),
        "空白标题应将原标题清空为 None，不得回退为 Working..."
    );
    assert_eq!(next_chat.session_title, None);
}

#[test]
fn prompt_block_title_effect_uses_outer_template_and_own_supple_content() {
    let mut state = AppState::demo_lx();
    state.models = sample_models(false);
    let text = "&&& addTemplate --start\n{title: Main}\n\n- Description: Outer task\n\n+++ supplement --start\n{title: }\n\n- Notes: Inner detail\n/title\n+++ supplement --end\n\n+++ sibling --start\n- Notes: Sibling detail\n+++ sibling --end\n&&& addTemplate --end";
    state.prompt.set_text(text);
    let cursor = text.find("/title").expect("slash") + "/title".len();
    state.prompt.set_cursor_offset(cursor);

    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    let prompt = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::GeneratePromptBlockTitle { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .expect("prompt effect");
    assert!(prompt.contains("- Description: Outer task"), "{prompt}");
    assert!(prompt.contains("- Notes: Inner detail"), "{prompt}");
    assert!(!prompt.contains("Sibling detail"), "{prompt}");
    assert!(!prompt.contains("+++"), "{prompt}");
}

#[test]
fn prompt_block_title_handles_rollback_supersede_pages_mode_and_inline_title() {
    let mut state = AppState::demo_lx();
    let initial = "&&& addTemplate --start {title: Old}\n\n- Description: Build feature\n/title\n&&& addTemplate --end";
    state.prompt.set_text(initial);
    let cursor = initial.find("/title").expect("slash") + "/title".len();
    state.prompt.set_cursor_offset(cursor);

    // 1. 未配置任何模型：立即回滚为 Old 并弹 Toast
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    assert!(
        state.prompt.text().contains("{title: Old}"),
        "无模型时应回滚内联标题为 Old: {}",
        state.prompt.text()
    );
    assert_eq!(
        state.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::PROMPT_TITLE_NO_MODEL)
    );

    // 2. 配置默认模型后（无 titleSummary 回退 defaultModel）：触发阶段不提前发送 SavePromptContent
    state.models = sample_models(false);
    state.effects.clear();
    state.prompt.set_text(initial);
    state.prompt.set_cursor_offset(cursor);
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    assert!(state.prompt.text().contains("{title: Generating title...}"));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SavePromptContent { .. })),
        "触发阶段不得把 Generating title... 占位符提前持久化入库"
    );
    let req1 = state.prompt_title_request_counter;

    // 3. 在同一块再次触发 /title：旧 request_id 被覆盖失效，且保留最初的 Old 作为回滚基准
    let text_with_second_slash = state.prompt.text().replace(
        "- Description: Build feature",
        "- Description: Build feature\n/title",
    );
    state.prompt.set_text(&text_with_second_slash);
    let cursor2 = text_with_second_slash.find("/title").expect("slash2") + "/title".len();
    state.prompt.set_cursor_offset(cursor2);
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    let req2 = state.prompt_title_request_counter;
    assert_ne!(req1, req2);

    let ws = state.prompt_workspace();
    // 旧请求 req1 迟到返回：被忽略，不覆盖也不报错
    assert!(!on_prompt_block_title_generated(
        &mut state,
        req1,
        ws,
        PromptEditing::Temp(0),
        PromptPageId::Temp(0),
        0,
        Some("Old"),
        Some("Stale Title"),
    ));

    // 切换到 Pages 列表视图期间新请求 req2 完成：同步更新 state.prompt 缓冲
    state.workspaces[ws].prompt_panel.mode = PromptMode::Pages;
    assert!(on_prompt_block_title_generated(
        &mut state,
        req2,
        ws,
        PromptEditing::Temp(0),
        PromptPageId::Temp(0),
        0,
        None,
        Some("Build feature title"),
    ));
    assert!(
        state.prompt.text().contains("{title: Build feature title}"),
        "Pages 模式下完成回填也应同步更新编辑器缓冲: {}",
        state.prompt.text()
    );
}

#[test]
fn empty_builtin_template_then_filled_block_generates_title_cleanly() {
    let mut state = AppState::demo_lx();
    state.models = sample_models(false);

    // 1. 插入内置空模板块并在空块内执行 /title -> 弹出 Template block is empty
    let empty_block = "&&& commonTemplate --start\n{title: }\n\n- Description:\n\n- Requirements:\n/title\n&&& commonTemplate --end";
    state.prompt.set_text(empty_block);
    let cursor = empty_block.find("/title").expect("slash") + "/title".len();
    state.prompt.set_cursor_offset(cursor);
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    assert_eq!(
        state.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::PROMPT_TITLE_EMPTY_BLOCK)
    );
    assert!(state.pending_prompt_titles.is_empty());
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::GeneratePromptBlockTitle { .. }))
    );

    // 2. 在同一模板块内填入正文后再次执行 /title -> 正常入队并回填标题
    state.toast = None;
    state.effects.clear();
    let filled = state.prompt.text().replace(
        "- Description:",
        "- Description: 修复 Prompt /title 无法生成标题与滚动失效\n/title",
    );
    state.prompt.set_text(&filled);
    let cursor2 = filled.rfind("/title").expect("slash2") + "/title".len();
    state.prompt.set_cursor_offset(cursor2);
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    assert!(state.prompt.text().contains("{title: Generating title...}"));
    let req_id = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::GeneratePromptBlockTitle { request_id, .. } => Some(*request_id),
            _ => None,
        })
        .expect("GeneratePromptBlockTitle effect");
    let ws = state.prompt_workspace();
    assert!(on_prompt_block_title_generated(
        &mut state,
        req_id,
        ws,
        PromptEditing::Temp(0),
        PromptPageId::Temp(0),
        0,
        Some(""),
        Some("修复 /title 无法生成标题"),
    ));
    assert!(
        state
            .prompt
            .text()
            .contains("{title: 修复 /title 无法生成标题}"),
        "应成功写入生成标题: {}",
        state.prompt.text()
    );
}

#[test]
fn pending_prompt_title_pauses_autosave_until_completion() {
    use std::time::Duration;

    use crate::db::{PromptPageRecord, PromptRecord};

    let mut state = AppState::demo_lx();
    state.models = sample_models(false);
    let ws = state.prompt_workspace();
    let cwd = std::path::PathBuf::from("/tmp/prompt-title-autosave");
    state.workspaces[ws].cwd = Some(cwd.clone());
    let initial = "&&& commonTemplate --start\n{title: Old}\n\n- Description: Fix autosave race\n/title\n&&& commonTemplate --end";
    crate::app::update::apply_prompt_tree(
        &mut state,
        ws,
        &cwd,
        Vec::new(),
        vec![PromptRecord {
            id: 10,
            folder_id: None,
            name: "doc".into(),
            content: initial.into(),
            active_page_id: Some(100),
            pages: vec![PromptPageRecord {
                id: 100,
                position: 0,
                name: "Page 1".into(),
                content: initial.into(),
                updated_at: 1,
                todo_binding: None,
            }],
        }],
    );
    assert!(crate::app::update::edit_prompt_item(&mut state, ws, 10));
    let cursor = initial.find("/title").expect("slash") + "/title".len();
    state.prompt.set_cursor_offset(cursor);

    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    state.effects.clear();
    let req1 = state.prompt_title_request_counter;

    // 1. 生成中超过 800ms：update::tick 与 update::next_deadline 均不得把 Generating title... 落库
    let t0 = Instant::now();
    assert!(!crate::app::update::tick(&mut state, t0));
    assert!(
        crate::app::update::next_deadline(&state).is_none(),
        "在途 /title 期间不应安排自动保存唤醒"
    );
    let t1 = t0 + Duration::from_millis(900);
    assert!(!crate::app::update::tick(&mut state, t1));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SavePromptContent { .. })),
        "在途 /title 超过 800ms 时不得把 Generating title... 写入 SQLite"
    );

    // 2. 回调完成：一次性提交最终标题
    assert!(on_prompt_block_title_generated(
        &mut state,
        req1,
        ws,
        PromptEditing::Item(10),
        PromptPageId::Saved(100),
        0,
        Some("Old"),
        Some("Fix autosave race"),
    ));
    let saved_content = state
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::SavePromptContent { content, .. } => Some(content.clone()),
            _ => None,
        })
        .expect("completion should emit SavePromptContent");
    assert!(
        saved_content.contains("{title: Fix autosave race}"),
        "{saved_content}"
    );
    assert!(!saved_content.contains(text::PROMPT_TITLE_GENERATING));

    // 3. 再次触发 /title，但生成中途用户手动改写了标题（applied == false）-> 解除暂停并恢复 800ms 自动保存
    state.effects.clear();
    let with_slash2 = state.prompt.text().replace(
        "- Description: Fix autosave race",
        "- Description: Fix autosave race\n/title",
    );
    state.prompt.set_text(&with_slash2);
    let cursor2 = with_slash2.find("/title").expect("slash2") + "/title".len();
    state.prompt.set_cursor_offset(cursor2);
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    let req2 = state.prompt_title_request_counter;
    state.effects.clear();

    // 用户手动改写标题（破坏占位符）
    assert!(state.prompt.set_block_title(0, Some("Manual Title")));
    let t2 = t1 + Duration::from_millis(100);
    assert!(!crate::app::update::tick(&mut state, t2));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SavePromptContent { .. }))
    );

    // 回调到达：applied == false，解除暂停并重置 autosave 观测
    assert!(!on_prompt_block_title_generated(
        &mut state,
        req2,
        ws,
        PromptEditing::Item(10),
        PromptPageId::Saved(100),
        0,
        Some("Fix autosave race"),
        Some("Ignored AI Title"),
    ));
    let t3 = t2 + Duration::from_millis(100);
    // 第一拍 tick 按最新 revision 重新起表
    let _ = crate::app::update::tick(&mut state, t3);
    assert!(
        crate::app::update::next_deadline(&state).is_some(),
        "解除暂停后应恢复自动保存定时唤醒"
    );
    let t4 = t3 + Duration::from_millis(900);
    assert!(crate::app::update::tick(&mut state, t4));
    let manual_saved = state
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::SavePromptContent { content, .. } => Some(content.clone()),
            _ => None,
        })
        .expect("manual edit should autosave after pending title clears");
    assert!(
        manual_saved.contains("{title: Manual Title}"),
        "{manual_saved}"
    );
}

#[test]
fn stale_generating_placeholder_rolls_back_to_empty_title_on_failure() {
    let mut state = AppState::demo_lx();
    let stale_doc = "&&& commonTemplate --start\n{title: Generating title...}\n\n- Description: Retry stale block\n/title\n&&& commonTemplate --end";

    // 1. 无模型早退：正文残留 Generating title... 且无在途请求 -> 回滚为空 {title: } 并弹无模型 Warning Toast
    state.prompt.set_text(stale_doc);
    let cursor = stale_doc.find("/title").expect("slash") + "/title".len();
    state.prompt.set_cursor_offset(cursor);
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    assert!(
        state.prompt.text().contains("{title: }"),
        "无模型早退应将残留占位符清理为空标题: {}",
        state.prompt.text()
    );
    assert!(!state.prompt.text().contains(text::PROMPT_TITLE_GENERATING));
    assert_eq!(
        state.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::PROMPT_TITLE_NO_MODEL)
    );

    // 2. 后台失败回调：残留占位符重试失败 -> 回滚为空 {title: } 并弹 Failed to generate title
    state.models = sample_models(false);
    state.toast = None;
    state.effects.clear();
    state.prompt.set_text(stale_doc);
    state.prompt.set_cursor_offset(cursor);
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    let req_id = state.prompt_title_request_counter;
    let ws = state.prompt_workspace();
    assert!(on_prompt_block_title_generated(
        &mut state,
        req_id,
        ws,
        PromptEditing::Temp(0),
        PromptPageId::Temp(0),
        0,
        Some(text::PROMPT_TITLE_GENERATING),
        None,
    ));
    assert!(
        state.prompt.text().contains("{title: }"),
        "后台失败回调应将残留占位符清理为空标题: {}",
        state.prompt.text()
    );
    assert!(!state.prompt.text().contains(text::PROMPT_TITLE_GENERATING));
    assert_eq!(
        state.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::PROMPT_TITLE_FAILED)
    );

    // 3. 已有在途请求（original_title = Some("Old")）时第二次 /title 触发无模型早退 -> 移除旧请求并回滚为 Old（不误抹为空）
    state.toast = None;
    state.effects.clear();
    let with_old = "&&& commonTemplate --start\n{title: Old}\n\n- Description: Keep old title on early exit\n/title\n&&& commonTemplate --end";
    state.prompt.set_text(with_old);
    let cursor_old = with_old.find("/title").expect("slash") + "/title".len();
    state.prompt.set_cursor_offset(cursor_old);
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    assert_eq!(state.pending_prompt_titles.len(), 1);
    assert!(state.prompt.text().contains("{title: Generating title...}"));

    // 清空模型配置后同块再次触发 /title
    state.models = ModelsSnapshot::default();
    let second_slash = state.prompt.text().replace(
        "- Description: Keep old title on early exit",
        "- Description: Keep old title on early exit\n/title",
    );
    state.prompt.set_text(&second_slash);
    let cursor_second = second_slash.find("/title").expect("slash2") + "/title".len();
    state.prompt.set_cursor_offset(cursor_second);
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    assert!(
        state.pending_prompt_titles.is_empty(),
        "早退回滚前应作废并移除旧在途请求"
    );
    assert!(
        state.prompt.text().contains("{title: Old}"),
        "已有在途请求早退时应继承并回滚为 Old 而非空串: {}",
        state.prompt.text()
    );
    assert_eq!(
        state.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::PROMPT_TITLE_NO_MODEL)
    );
}

#[test]
fn concurrent_two_blocks_on_same_page_do_not_persist_second_placeholder_early() {
    use crate::db::{PromptPageRecord, PromptRecord};

    let mut state = AppState::demo_lx();
    state.models = sample_models(false);
    let ws = state.prompt_workspace();
    let cwd = std::path::PathBuf::from("/tmp/prompt-title-two-blocks");
    state.workspaces[ws].cwd = Some(cwd.clone());
    let doc = "&&& commonTemplate --start\n{title: First}\n\n- Description: Block A\n/title\n\n+++ supplement --start\n{title: Second}\n\n- Notes: Block B\n+++ supplement --end\n&&& commonTemplate --end";
    crate::app::update::apply_prompt_tree(
        &mut state,
        ws,
        &cwd,
        Vec::new(),
        vec![PromptRecord {
            id: 20,
            folder_id: None,
            name: "two".into(),
            content: doc.into(),
            active_page_id: Some(200),
            pages: vec![PromptPageRecord {
                id: 200,
                position: 0,
                name: "Page 1".into(),
                content: doc.into(),
                updated_at: 1,
                todo_binding: None,
            }],
        }],
    );
    assert!(crate::app::update::edit_prompt_item(&mut state, ws, 20));
    let cursor_a = doc.find("/title").expect("slash a") + "/title".len();
    state.prompt.set_cursor_offset(cursor_a);
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    let req_a = state.prompt_title_request_counter;

    // 在同页的补充块（+++ supplement）触发第二个 /title
    let b_pos = state
        .prompt
        .text()
        .find("- Notes: Block B")
        .expect("block b")
        + "- Notes: Block B".len();
    state.prompt.clear_panel();
    state.prompt.set_cursor_offset(b_pos);
    state.prompt.insert_str("\n/title");
    assert!(state.prompt.slash_confirm());
    assert!(flush_prompt_title_action(&mut state));
    let req_b = state.prompt_title_request_counter;
    state.effects.clear();

    // 块 A 先完成：此时补充块 B 仍在生成，不得提前发送含 Generating title... 的 SavePromptContent
    assert!(on_prompt_block_title_generated(
        &mut state,
        req_a,
        ws,
        PromptEditing::Item(20),
        PromptPageId::Saved(200),
        0,
        Some("First"),
        Some("Title A"),
    ));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SavePromptContent { .. })),
        "同页另一块仍在生成时，不得提前把整页占位符写入 SQLite"
    );

    // 补充块 B 完成：所有在途请求结束，一次性落库且不含任何占位符
    let block_b_start = state
        .prompt
        .text()
        .lines()
        .enumerate()
        .find(|(_, line)| line.starts_with("+++ supplement --start"))
        .map(|(idx, _)| idx)
        .expect("block b start");
    assert!(on_prompt_block_title_generated(
        &mut state,
        req_b,
        ws,
        PromptEditing::Item(20),
        PromptPageId::Saved(200),
        block_b_start,
        Some("Second"),
        Some("Title B"),
    ));
    let saved = state
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::SavePromptContent { content, .. } => Some(content.clone()),
            _ => None,
        })
        .expect("last block completion should persist final page");
    assert!(saved.contains("{title: Title A}"), "{saved}");
    assert!(saved.contains("{title: Title B}"), "{saved}");
    assert!(!saved.contains(text::PROMPT_TITLE_GENERATING), "{saved}");
}
