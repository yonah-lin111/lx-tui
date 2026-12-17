//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn tick_models_catalog_refresh_fires_once_and_advances_deadline() {
    let mut state = AppState::demo();
    let base = Instant::now();
    assert!(!tick_models_catalog_refresh(&mut state, base));

    let due = base + Duration::from_secs(10);
    state.models_catalog_refresh_due = Some(due);
    assert_eq!(next_deadline(&state), Some(due));
    assert!(!tick_models_catalog_refresh(&mut state, base));
    assert!(state.effects.is_empty());

    assert!(tick_models_catalog_refresh(&mut state, due));
    assert_eq!(
        state.models_catalog_refresh_due,
        Some(due + MODELS_CATALOG_REFRESH_INTERVAL)
    );
    assert_eq!(
        state
            .effects
            .iter()
            .filter(|effect| matches!(
                effect,
                crate::app::effects::Effect::RefreshModelsCatalog {
                    pane: None,
                    provider_id: None
                }
            ))
            .count(),
        1
    );
    // 再次以同一时刻 tick 不会重复触发。
    assert!(!tick_models_catalog_refresh(&mut state, due));
}
