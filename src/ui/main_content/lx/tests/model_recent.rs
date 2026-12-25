//! `/model` 最近模型分组 UI 渲染、分组头高亮样式、命中映射与键盘跨组导航测试。

use super::*;
use crate::app::state::{ModelCandidate, ModelPicker, ModelPickerStage, PanelWindow, SlashPanel};
use ratatui::style::Modifier;

/// 把整页缓冲区拼成文本行。
fn buffer_lines(buf: &Buffer, area: Rect) -> Vec<String> {
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol().chars().next().unwrap_or(' '))
                .collect()
        })
        .collect()
}

/// 构造指定候选与 recent 索引的 `/model` 面板。
fn grouped_model_lx(models: &[(&str, &str)], recent: Vec<usize>, current: Option<usize>) -> Lx {
    let candidates: Vec<ModelCandidate> = models
        .iter()
        .enumerate()
        .map(|(i, &(name, provider))| ModelCandidate {
            selection: crate::config::ai::ModelSelection {
                provider: provider.to_lowercase(),
                model: format!("m-{i}"),
                variant: None,
            },
            provider_name: provider.to_string(),
            model_name: name.to_string(),
        })
        .collect();
    let mut picker = ModelPicker {
        stage: ModelPickerStage::Models,
        candidates,
        favorites: Vec::new(),
        recent,
        current,
        current_variant: None,
        window: PanelWindow::default(),
        filter: String::new(),
        filtered: Vec::new(),
    };
    picker.filtered = picker.unfiltered_order();
    let active = current
        .and_then(|real| picker.filtered.iter().position(|idx| *idx == real))
        .unwrap_or(0);
    picker.window = PanelWindow::new(active);
    let mut lx = Lx::new();
    lx.slash = Some(SlashPanel::Model(Box::new(picker)));
    lx
}

#[test]
fn recent_and_all_models_headers_render_yellow_bold_without_marker() {
    let area = Rect::new(0, 0, 80, 24);
    let lx = grouped_model_lx(
        &[
            ("GPT-5", "OpenAI"),
            ("Gemini 4 Neon", "Google"),
            ("Claude Sonnet 4", "Anthropic"),
            ("DeepSeek R1", "DeepSeek"),
        ],
        vec![1, 2],
        Some(1),
    );
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let panel = slash_layout(area, &lx).expect("model panel layout");
    let lines = buffer_lines(&buf, area);

    let y0 = panel.content.y;
    let recent_row = &lines[usize::from(y0)];
    let item0_row = &lines[usize::from(y0 + 1)];
    let item1_row = &lines[usize::from(y0 + 2)];
    let all_row = &lines[usize::from(y0 + 3)];
    let item2_row = &lines[usize::from(y0 + 4)];
    let item3_row = &lines[usize::from(y0 + 5)];

    assert!(
        recent_row.contains(text::chat::LX_MODEL_SECTION_RECENT),
        "{recent_row:?}"
    );
    assert!(
        !recent_row.contains(text::CURRENT_ITEM_MARKER),
        "{recent_row:?}"
    );
    assert!(item0_row.contains("Gemini 4 Neon"), "{item0_row:?}");
    assert!(
        item0_row.contains(text::CURRENT_ITEM_MARKER),
        "{item0_row:?}"
    );
    assert!(item1_row.contains("Claude Sonnet 4"), "{item1_row:?}");
    assert!(
        all_row.contains(text::chat::LX_MODEL_SECTION_ALL),
        "{all_row:?}"
    );
    assert!(!all_row.contains(text::CURRENT_ITEM_MARKER), "{all_row:?}");
    assert!(item2_row.contains("GPT-5"), "{item2_row:?}");
    assert!(item3_row.contains("DeepSeek R1"), "{item3_row:?}");

    // 验证两个分组头主文案均为 Color::Yellow + Modifier::BOLD。
    for (row_y, first_ch) in [(y0, "R"), (y0 + 3, "A")] {
        let ch_x = (panel.content.x..panel.content.right())
            .find(|&x| buf[(x, row_y)].symbol() == first_ch)
            .expect("header start char");
        let cell = &buf[(ch_x, row_y)];
        assert_eq!(cell.fg, Color::Yellow, "分组头前景色应为 Yellow");
        assert!(cell.modifier.contains(Modifier::BOLD), "分组头应为 BOLD");
    }

    // 命中测试：点击 Recent 与 All models 行均返回 None；点击模型行准确返回 filtered 下标。
    let col = panel.content.x + 2;
    assert_eq!(slash_item_at(area, &lx, col, y0), None, "Recent 标题不可点");
    assert_eq!(slash_item_at(area, &lx, col, y0 + 1), Some(0));
    assert_eq!(slash_item_at(area, &lx, col, y0 + 2), Some(1));
    assert_eq!(
        slash_item_at(area, &lx, col, y0 + 3),
        None,
        "All models 标题不可点"
    );
    assert_eq!(slash_item_at(area, &lx, col, y0 + 4), Some(2));
    assert_eq!(slash_item_at(area, &lx, col, y0 + 5), Some(3));
}

#[test]
fn hides_all_models_header_when_every_candidate_is_in_recent() {
    let area = Rect::new(0, 0, 80, 24);
    let lx = grouped_model_lx(
        &[
            ("Gemini 4 Neon", "Google"),
            ("Claude Sonnet 4", "Anthropic"),
        ],
        vec![0, 1],
        Some(0),
    );
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let text_all = buffer_lines(&buf, area).join("\n");
    assert!(text_all.contains(text::chat::LX_MODEL_SECTION_RECENT));
    assert!(
        !text_all.contains(text::chat::LX_MODEL_SECTION_ALL),
        "全部模型都在 Recent 中时不得渲染空的 All models 分组头:\n{text_all}"
    );
}

#[test]
fn hides_all_section_headers_when_fuzzy_filtering() {
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = grouped_model_lx(
        &[
            ("Gemini 4 Neon", "Google"),
            ("Gemini 2.5 Flash", "Google"),
            ("GPT-5", "OpenAI"),
        ],
        vec![0],
        Some(0),
    );
    if let Some(SlashPanel::Model(picker)) = lx.slash.as_mut() {
        picker.refilter("gem");
    }
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let panel = slash_layout(area, &lx).expect("filtered model panel");
    let text_all = buffer_lines(&buf, area).join("\n");
    assert!(!text_all.contains(text::chat::LX_MODEL_SECTION_RECENT));
    assert!(!text_all.contains(text::chat::LX_MODEL_SECTION_ALL));
    // 过滤后第 0 行即首个命中模型，可直接点击命中 Some(0)。
    assert_eq!(
        slash_item_at(area, &lx, panel.content.x + 2, panel.content.y),
        Some(0)
    );
}

#[test]
fn up_down_navigation_crosses_section_headers_and_keeps_top_recent_visible() {
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = grouped_model_lx(
        &[
            ("Model A", "P"),
            ("Model B", "P"),
            ("Model C", "P"),
            ("Model D", "P"),
        ],
        vec![2, 0],
        Some(2),
    );
    // 4 个模型，filtered 顺序为 [2, 0, 1, 3]，从 0 连续向下按 4 次循环跨过 All models 回到 0。
    let Some(panel) = lx.slash.as_mut() else {
        panic!("slash panel");
    };
    assert_eq!(panel.window().active, 0);
    assert!(panel.move_active(1));
    assert_eq!(panel.window().active, 1);
    assert!(panel.move_active(1));
    assert_eq!(panel.window().active, 2, "自动跨越 All models 分组头");
    assert!(panel.move_active(1));
    assert_eq!(panel.window().active, 3);
    assert!(panel.move_active(1));
    assert_eq!(panel.window().active, 0, "回绕至 Recent 首项");

    // 回到首项时，顶部 Recent 分组头仍处于视口第 0 行。
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lay = slash_layout(area, &lx).expect("layout");
    let first_line = buffer_lines(&buf, area)[usize::from(lay.content.y)].clone();
    assert!(
        first_line.contains(text::chat::LX_MODEL_SECTION_RECENT),
        "回到首项时顶部 Recent 标题必须保持可见: {first_line:?}"
    );
}

#[test]
fn explicit_viewport_on_all_models_first_item_keeps_yellow_header_and_no_oscillation() {
    // 3 个 Recent + 12 个其余模型：面板超过单屏可见上限（MAX_POPUP_ROWS=10）触发滚动。
    let models = [
        ("Model 0", "P"),
        ("Model 1", "P"),
        ("Model 2", "P"),
        ("Model 3", "P"),
        ("Model 4", "P"),
        ("Model 5", "P"),
        ("Model 6", "P"),
        ("Model 7", "P"),
        ("Model 8", "P"),
        ("Model 9", "P"),
        ("Model 10", "P"),
        ("Model 11", "P"),
        ("Model 12", "P"),
        ("Model 13", "P"),
        ("Model 14", "P"),
    ];
    // recent = [0, 1, 2] -> filtered = [0, 1, 2, 3, 4, ..., 14]
    // 可见行：0=Recent, 1=M0, 2=M1, 3=M2, 4=All models, 5=M3 (filtered=3), ...
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = grouped_model_lx(&models, vec![0, 1, 2], Some(0));

    // 显式视口停在 All models 首项（filtered idx = 3）：应回退 1 行将第 4 行 All models 头保留在视口顶部。
    if let Some(panel) = lx.slash.as_mut() {
        let mut win = panel.window();
        win.viewport = Some(3);
        panel.set_window(win);
    }
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lay = slash_layout(area, &lx).expect("layout at All models start");
    let lines = buffer_lines(&buf, area);
    let y0 = lay.content.y;
    let top_row = &lines[usize::from(y0)];
    let second_row = &lines[usize::from(y0 + 1)];
    assert!(
        top_row.contains(text::chat::LX_MODEL_SECTION_ALL),
        "显式视口落在 All models 首项时，顶行必须保留 All models 分组头: {top_row:?}"
    );
    assert!(
        second_row.contains("Model 3"),
        "分组头下一行应紧接 All models 首项 Model 3: {second_row:?}"
    );
    let ch_x = (lay.content.x..lay.content.right())
        .find(|&x| buf[(x, y0)].symbol() == "A")
        .expect("All models header start char");
    assert_eq!(buf[(ch_x, y0)].fg, Color::Yellow);
    assert!(buf[(ch_x, y0)].modifier.contains(Modifier::BOLD));

    // layout().start 必须稳定回算为 3（All models 首项），再次以此作为 base 渲染无任何跳行/抖动。
    assert_eq!(lay.start, 3, "layout().start 应稳定 round-trip 为 3");
    if let Some(panel) = lx.slash.as_mut() {
        let mut win = panel.window();
        win.viewport = Some(lay.start);
        panel.set_window(win);
        assert_eq!(
            slash_layout(area, &lx).expect("stable").start,
            3,
            "重用 layout().start 渲染不得抖动"
        );
    }
    if let Some(panel) = lx.slash.as_mut() {
        assert!(panel.scroll_viewport(1, lay.start));
    }
    let lay_down = slash_layout(area, &lx).expect("scroll down 1");
    assert_eq!(lay_down.start, 4);
    if let Some(panel) = lx.slash.as_mut() {
        assert!(panel.scroll_viewport(-1, lay_down.start));
    }
    let lay_back = slash_layout(area, &lx).expect("scroll back to 3");
    assert_eq!(lay_back.start, 3);

    // 同时验证 slash::rendered_labels 与渲染同源包含 Recent 与 All models 分组头。
    let panel = lx.slash.as_ref().expect("slash panel");
    let labels = super::slash::rendered_labels(panel);
    assert_eq!(labels[0], text::chat::LX_MODEL_SECTION_RECENT);
    assert_eq!(labels[4], text::chat::LX_MODEL_SECTION_ALL);
    assert_eq!(labels[5], "Model 3");
}

#[test]
fn favorites_recent_all_sections_dedup_and_star_click_hits_toggle_favorite() {
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = grouped_model_lx(
        &[
            ("GPT-5", "OpenAI"),
            ("Gemini 4 Neon", "Google"),
            ("Claude Sonnet 4", "Anthropic"),
            ("DeepSeek R1", "DeepSeek"),
        ],
        vec![1, 2],
        Some(0),
    );
    if let Some(SlashPanel::Model(picker)) = lx.slash.as_mut() {
        // 收藏 index 2（原本也在 recent 中）：应只在 Favorites 出现，从 Recent 中去重。
        picker.favorites = vec![2];
        picker.recent = vec![1];
        picker.filtered = picker.unfiltered_order();
        picker.window = PanelWindow::new(0);
    }

    let panel = lx.slash.as_ref().expect("slash panel");
    let labels = super::slash::rendered_labels(panel);
    assert_eq!(labels[0], text::chat::LX_MODEL_SECTION_FAVORITES);
    assert_eq!(labels[1], "Claude Sonnet 4");
    assert_eq!(labels[2], text::chat::LX_MODEL_SECTION_RECENT);
    assert_eq!(labels[3], "Gemini 4 Neon");
    assert_eq!(labels[4], text::chat::LX_MODEL_SECTION_ALL);
    assert_eq!(labels[5], "GPT-5");
    assert_eq!(labels[6], "DeepSeek R1");

    let mut buf = Buffer::empty(area);
    let mut cache = PaneCache::default();
    render(area, &mut buf, &lx, true, None, &mut cache);
    let lines = buffer_lines(&buf, area);
    let fav_row_y = lines
        .iter()
        .position(|line| line.contains("Claude Sonnet 4"))
        .expect("favorite model row") as u16;
    assert!(
        lines[usize::from(fav_row_y)].contains(text::chat::SESSION_FAVORITE_STAR),
        "收藏模型行应渲染星标：{:?}",
        lines[usize::from(fav_row_y)]
    );

    let lay = slash_layout(area, &lx).expect("layout");
    let star_x = lay.content.x + lay.content.width - 1;
    assert_eq!(
        model_hit_at(area, &lx, star_x, fav_row_y),
        Some(ModelHit::ToggleFavorite(0)),
        "点击右侧星标列应命中 ToggleFavorite"
    );
    assert_eq!(
        model_hit_at(area, &lx, lay.content.x + 3, fav_row_y),
        Some(ModelHit::SelectModel(0)),
        "点击条目主体应命中 SelectModel"
    );
}

#[test]
fn ctrl_f_toggles_model_favorite_in_place_without_closing_panel() {
    let mut state = crate::app::state::AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    let ai_json = r#"{
        "ai": {
            "enabled_providers": ["p"],
            "providers": {
                "p": {
                    "id": "p",
                    "name": "Provider",
                    "type": "openai",
                    "npm": "@ai-sdk/openai-compatible",
                    "options": { "apiKey": "k", "baseURL": "https://api.example.com/v1" },
                    "models": {
                        "alpha": { "id": "alpha", "name": "alpha" },
                        "beta": { "id": "beta", "name": "beta" }
                    }
                }
            }
        }
    }"#;
    state.models.settings =
        crate::config::ai::parse_ai(ai_json).expect("parse ai settings for favorite test");
    assert!(crate::app::update::open_model_picker(&mut state, pane));

    // Ctrl+F 原地收藏，面板保持打开并落盘 favoriteModels。
    crate::app::update::apply_lx_input(&mut state, crate::app::actions::LxInput::ToggleFavorite);
    assert!(
        matches!(
            state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()),
            Some(SlashPanel::Model(p)) if p.favorites.len() == 1
        ),
        "Ctrl+F 后应保持面板打开且收藏数=1"
    );
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            crate::app::effects::Effect::SaveModelChoice {
                favorites: Some(favs),
                ..
            } if favs.len() == 1
        )),
        "应入队 SaveModelChoice.favorites"
    );

    // 再次 Ctrl+F 原地取消收藏。
    crate::app::update::apply_lx_input(&mut state, crate::app::actions::LxInput::ToggleFavorite);
    assert!(
        matches!(
            state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()),
            Some(SlashPanel::Model(p)) if p.favorites.is_empty()
        ),
        "再次 Ctrl+F 应取消收藏且保持面板打开"
    );
}
