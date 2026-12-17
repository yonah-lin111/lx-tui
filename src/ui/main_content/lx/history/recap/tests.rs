//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn running_card_diamond_blinks_with_loading_frame() {
    let pending = RecapPending {
        message_id: "a-1".into(),
        generation: 1,
        manual: true,
        started_at: std::time::Instant::now(),
        elapsed_ms: 3_000,
    };
    let solid = running_card(&pending, 60, 0, true);
    let hollow = running_card(&pending, 60, text::agent::STEP_BREATH_TICKS, true);
    assert_eq!(solid.rows(), 1);
    assert_eq!(hollow.rows(), 1);
    assert_ne!(
        format!("{solid:?}"),
        format!("{hollow:?}"),
        "running recap diamond must alternate between solid and hollow frames"
    );
}
