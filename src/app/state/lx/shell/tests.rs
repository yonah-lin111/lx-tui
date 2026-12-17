//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn first_non_blank_marker_enters_shell() {
    assert_eq!(marker_offset("!pwd"), Some(0));
    assert_eq!(marker_offset("  ！pwd"), Some(2));
    assert_eq!(marker_offset("  !pwd"), Some(2));
}

#[test]
fn marker_later_in_text_is_not_a_shell_prefix() {
    assert_eq!(marker_offset("你好！"), None);
    assert_eq!(marker_offset("说明\n！pwd"), None);
    assert_eq!(marker_offset("¥100"), None);
    assert_eq!(marker_offset("￥100"), None);
}

#[test]
fn split_only_strips_the_prefix_marker() {
    assert_eq!(
        split_mode("  ！echo 好！ ¥HOME"),
        (LxInputMode::Shell, "  echo 好！ ¥HOME".to_string())
    );
    assert_eq!(split_mode("!pwd"), (LxInputMode::Shell, "pwd".to_string()));
    assert_eq!(
        split_mode("hi !there"),
        (LxInputMode::Chat, "hi !there".to_string())
    );
}

#[test]
fn serialize_round_trips_shell_body() {
    assert_eq!(serialize(LxInputMode::Chat, "hi"), "hi");
    assert_eq!(serialize(LxInputMode::Shell, "pwd"), "!pwd");
}
