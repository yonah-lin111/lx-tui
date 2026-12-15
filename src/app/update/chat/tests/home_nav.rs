//! lx 欢迎页键盘与点击导航测试：`Tab` 一/二级焦点、`←`/`→` 切换、`Esc` 退回与伪首页守卫。

use crate::app::actions::LxInput;
use crate::app::state::{AiWebSite, LxEntry, RequestState};
use crate::app::update::{apply_lx_input, select_ai_web_site_from_click, set_lx_entry};

use super::ready_state;

#[test]
fn home_tab_does_not_switch_primary_entries_and_toggles_web_site_focus() {
    let mut state = ready_state("");
    let pane = state.active_tab().layout.focus();
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // Native / Hybrid / Automation 首页按 Tab 不再切换一级 Agent。
    for entry in [LxEntry::Native, LxEntry::Hybrid, LxEntry::Automation] {
        set_lx_entry(&mut state, pane, entry);
        apply_lx_input(&mut state, LxInput::Tab);
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert_eq!(lx.entry, entry, "非 Web 首页按 Tab 不得切换一级入口");
        assert!(!lx.ai_web_site_focus);
    }

    // 切到 Web 首页：默认一级态（ai_web_site_focus == false），按 Tab 切到二级站点行。
    set_lx_entry(&mut state, pane, LxEntry::AiWeb);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.ai_web_site,
        AiWebSite::Deepseek
    );

    // 输入框非空时，Tab 不得切换到二级站点焦点（与 ←/→ 判空条件一致）。
    apply_lx_input(&mut state, LxInput::Char('x'));
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(
        !state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus,
        "非空输入时按 Tab 不得进入二级焦点"
    );
    state.pane_mut_anywhere(pane).unwrap().lx.clear();

    apply_lx_input(&mut state, LxInput::Tab);
    assert!(state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::AiWeb);

    // 二级态下空输入框 ←/→ 循环切换 DeepSeek ↔ Gemini ↔ Grok，且保持二级态。
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.ai_web_site,
        AiWebSite::Gemini
    );
    assert!(state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.ai_web_site,
        AiWebSite::Grok
    );
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.ai_web_site,
        AiWebSite::Deepseek
    );
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.ai_web_site,
        AiWebSite::Grok
    );

    // 再按 Tab 回到一级态，此时 → 切回一级入口（Native）。
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // Esc 也能从二级态退回一级态；重复点击一级 Web 也退回一级态。
    set_lx_entry(&mut state, pane, LxEntry::AiWeb);
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    set_lx_entry(&mut state, pane, LxEntry::AiWeb);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);

    // 绑定会话离开首页（含首轮 /rewind 伪首页）后：Tab 与点击当前站点均不得锁死二级焦点。
    let current_site = state.pane_anywhere(pane).unwrap().lx.ai_web_site;
    state.pane_mut_anywhere(pane).unwrap().lx.chat.session_id = Some("ai-web-ds-1".into());
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    select_ai_web_site_from_click(&mut state, pane, current_site);
    assert!(
        !state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus,
        "非真首页（已绑定 session_id）点击当前站点不得锁死二级焦点"
    );
}

#[test]
fn home_tab_does_not_switch_entry_while_mention_visible_or_request_busy() {
    let mut state = ready_state("");
    let pane = state.active_tab().layout.focus();

    // 1. `@` 无匹配时 mention_visible() 为 true 而 mention_open() 为 false：Tab 不得切模式。
    for ch in "@zz_no_match".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert!(lx.mention_visible());
        assert!(!lx.mention_open());
    }
    apply_lx_input(&mut state, LxInput::Tab);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // 2. Committing 请求在途时，即使仍未绑定 session_id，Tab 也不得切模式。
    state.pane_mut_anywhere(pane).unwrap().lx.clear();
    state.pane_mut_anywhere(pane).unwrap().lx.chat.request = RequestState::Committing {
        generation: 1,
        draft: "hi".into(),
        record_history: true,
    };
    apply_lx_input(&mut state, LxInput::Tab);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
}

#[test]
fn home_left_right_cycles_entries_only_when_input_empty_and_on_home() {
    let mut state = ready_state("");
    let pane = state.active_tab().layout.focus();
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // 首页空输入框按 → 正向循环切换 4 个入口。
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Hybrid);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.entry,
        LxEntry::Automation
    );
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::AiWeb);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // 首页空输入框按 ← 反向首尾循环切换。
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::AiWeb);
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.entry,
        LxEntry::Automation
    );
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Hybrid);
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // 输入任意字符后，←/→ 恢复为普通光标移动，不再切换 Agent。
    apply_lx_input(&mut state, LxInput::Char('a'));
    apply_lx_input(&mut state, LxInput::Char('b'));
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.cursor, 2);
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.cursor, 1);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.cursor, 2);

    // 清空输入框后，若处于 Shell 模式或已离开首页或请求在途，←/→ 均不得切换。
    state.pane_mut_anywhere(pane).unwrap().lx.clear();
    apply_lx_input(&mut state, LxInput::Char('!'));
    assert!(state.pane_anywhere(pane).unwrap().lx.shell_mode());
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
    state.pane_mut_anywhere(pane).unwrap().lx.exit_shell();

    state.pane_mut_anywhere(pane).unwrap().lx.chat.request = RequestState::Committing {
        generation: 1,
        draft: "hi".into(),
        record_history: true,
    };
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
    state.pane_mut_anywhere(pane).unwrap().lx.chat.request = RequestState::Idle;

    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .chat
        .pending_shells
        .push(crate::app::state::PendingShell {
            generation: 1,
            revision: 0,
            command: "sleep 1".into(),
            session: None,
        });
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .chat
        .pending_shells
        .clear();

    state.pane_mut_anywhere(pane).unwrap().lx.chat.session_id = Some("sess-bound".into());
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
}

#[test]
fn right_web_home_nav_cycles_sites_directly_and_blocks_exit() {
    use crate::app::state::{AiWebSite, AppState, FocusedContainer, RightTab, SlashCommand};
    use crate::app::update::{apply_slash_command, select_right_tab, set_lx_entry};

    let mut state = AppState::demo();
    let web_id = state.right_web_id;
    assert!(select_right_tab(&mut state, RightTab::Web));
    assert_eq!(state.focus(), FocusedContainer::Web);

    // Tab 静默无动作，不切换二级焦点也不离站
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(!state.right_web.lx.ai_web_site_focus);
    assert_eq!(state.right_web.lx.entry, LxEntry::AiWeb);

    // ←/→ 直接循环切换站点
    assert_eq!(state.right_web.lx.ai_web_site, AiWebSite::Deepseek);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.right_web.lx.ai_web_site, AiWebSite::Gemini);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.right_web.lx.ai_web_site, AiWebSite::Grok);
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.right_web.lx.ai_web_site, AiWebSite::Gemini);

    // 禁止切换离开 AiWeb
    set_lx_entry(&mut state, web_id, LxEntry::Native);
    assert_eq!(state.right_web.lx.entry, LxEntry::AiWeb);

    // 禁止 /exit 退出应用（面板采纳与手敲 /exit 回车均被拒绝）
    assert!(apply_slash_command(&mut state, web_id, SlashCommand::Exit));
    assert!(!state.should_quit);
    assert!(state.right_web.lx.toast.is_some());

    state.right_web.lx.toast = None;
    state.right_web.lx.input = "/exit".into();
    assert!(crate::app::update::try_send(&mut state, web_id));
    assert!(!state.should_quit);
    assert_eq!(
        state
            .right_web
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(crate::ui::text::LX_WEB_ALLOWED_CMDS)
    );
}

#[test]
fn right_web_clears_expired_arms_and_standalone_web_allows_manual_exit() {
    use crate::app::state::{AppState, LxEntry, RightTab, SlashPanel, StopPanel};
    use crate::app::update::{clear_expired_arms, select_right_tab, set_lx_entry, try_send};
    use std::time::{Duration, Instant};

    // P2-3: clear_expired_arms 必须清理 right_web_id 的过期待命与无目标的 SlashPanel::Stop
    let mut state = AppState::demo();
    select_right_tab(&mut state, RightTab::Web);
    state.right_web.lx.rewind.armed_at = Some(Instant::now() - Duration::from_secs(10));
    state.right_web.lx.chat.stop_armed_at = Some(Instant::now() - Duration::from_secs(10));
    state.right_web.lx.slash = Some(SlashPanel::Stop(Box::new(StopPanel::new(
        crate::app::state::StopAvailability {
            main: true,
            ..Default::default()
        },
    ))));

    assert!(clear_expired_arms(&mut state));
    assert!(state.right_web.lx.rewind.armed_at.is_none());
    assert!(state.right_web.lx.chat.stop_armed_at.is_none());
    assert!(state.right_web.lx.slash.is_none());

    // P3-3: 独立 lx 窗口 AiWeb 模式手敲 /exit 直接退出，不误弹警告
    let mut standalone = AppState::standalone_lx();
    let pane = standalone.standalone_pane_id().expect("standalone pane");
    set_lx_entry(&mut standalone, pane, LxEntry::AiWeb);
    standalone.pane_mut_anywhere(pane).expect("pane").lx.input = "/exit".into();
    assert!(try_send(&mut standalone, pane));
    assert!(standalone.should_quit);
}

#[test]
fn ai_web_shift_tab_toggles_prompt_injection_on_home_with_draft_and_right_web() {
    use crate::app::effects::Effect;
    use crate::app::state::{
        AiWebPromptIndicator, AiWebSite, AppState, LxEntry, RightTab,
        resolve_ai_web_prompt_indicator,
    };
    use crate::app::update::{select_right_tab, set_lx_entry};

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state.pane_mut_anywhere(pane).expect("pane").view = crate::app::state::PaneView::Lx;
    set_lx_entry(&mut state, pane, LxEntry::AiWeb);

    // 1. 未配置提示词时按 Shift+Tab：不改开关，在窗格内弹 Warning Toast
    apply_lx_input(&mut state, LxInput::PrevStep);
    assert!(state.ai_web_prompts.deepseek.enabled);
    assert!(state.effects.is_empty());
    let toast = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .toast
        .as_ref()
        .expect("warning toast");
    assert_eq!(toast.kind, crate::app::toast::ToastKind::Warning);
    assert_eq!(
        toast.message,
        crate::ui::text::lx_ai_web_prompt_not_configured(AiWebSite::Deepseek)
    );

    // 2. 配置提示词后，即使输入框已有草稿，按 Shift+Tab 仍切换并入队持久化 Effect
    state.ai_web_prompts.deepseek.prompt = "Be concise.".into();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "already typed draft".into();
    apply_lx_input(&mut state, LxInput::PrevStep);
    assert!(!state.ai_web_prompts.deepseek.enabled);
    assert_eq!(
        state.effects.last(),
        Some(&Effect::SaveAiWebPromptEnabled {
            site: AiWebSite::Deepseek,
            enabled: false,
        })
    );

    // 再按一次恢复开启
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::PrevStep);
    assert!(state.ai_web_prompts.deepseek.enabled);
    assert_eq!(
        state.effects.last(),
        Some(&Effect::SaveAiWebPromptEnabled {
            site: AiWebSite::Deepseek,
            enabled: true,
        })
    );

    // 3. `/` 命令面板打开时，Shift+Tab 不应穿透切换
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::Clear);
    apply_lx_input(&mut state, LxInput::Char('/'));
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.slash.is_some(),
        "slash panel should be open"
    );
    apply_lx_input(&mut state, LxInput::PrevStep);
    assert!(state.ai_web_prompts.deepseek.enabled);
    assert!(state.effects.is_empty());
    apply_lx_input(&mut state, LxInput::Escape);

    // 4. 右侧 Web Tab 同样支持 Shift+Tab，且按站点独立生效；开始对话后忽略
    assert!(select_right_tab(&mut state, RightTab::Web));
    state.ai_web_prompts.gemini.prompt = "Use tables.".into();
    apply_lx_input(&mut state, LxInput::Right); // Deepseek -> Gemini
    assert_eq!(state.right_web.lx.ai_web_site, AiWebSite::Gemini);
    state.right_web.lx.input = "draft in right web".into();
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::PrevStep);
    assert!(!state.ai_web_prompts.gemini.enabled);
    assert_eq!(
        state.effects.last(),
        Some(&Effect::SaveAiWebPromptEnabled {
            site: AiWebSite::Gemini,
            enabled: false,
        })
    );
    assert_eq!(
        resolve_ai_web_prompt_indicator(&state.right_web.lx, &state.ai_web_prompts),
        AiWebPromptIndicator::Off
    );

    // 首轮发送进入对话后锁定，再按 Shift+Tab 不改变开关
    let web_id = state.right_web_id;
    assert!(crate::app::update::try_send(&mut state, web_id));
    state.effects.clear();
    apply_lx_input(&mut state, LxInput::PrevStep);
    assert!(!state.ai_web_prompts.gemini.enabled);
    assert!(state.effects.is_empty());
}
