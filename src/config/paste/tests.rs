//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn valid_and_invalid_paste_item_names() {
    assert!(is_valid_paste_item_name("sql"));
    assert!(is_valid_paste_item_name("my_tag-1"));
    assert!(is_valid_paste_item_name("subagent-report"));
    assert!(!is_valid_paste_item_name(""));
    assert!(!is_valid_paste_item_name("SQL"));
    assert!(!is_valid_paste_item_name("1abc"));
    assert!(!is_valid_paste_item_name("a b"));
    assert!(!is_valid_paste_item_name(&"a".repeat(25)));

    assert!(is_valid_custom_paste_item_name("sql"));
    for reserved in RESERVED_PASTE_NAMES {
        assert!(!is_valid_custom_paste_item_name(reserved));
    }
}

#[test]
fn validate_paste_config_checks_bounds_reserved_and_duplicates() {
    assert!(validate_paste_config(4, &[]).is_ok());
    assert!(validate_paste_config(1, &[]).is_ok());
    assert!(validate_paste_config(99, &[]).is_ok());
    assert!(validate_paste_config(0, &[]).is_err());
    assert!(validate_paste_config(100, &[]).is_err());

    let dup = vec![
        CustomPasteItem {
            name: "sql".into(),
            color: PasteItemColor::Purple,
        },
        CustomPasteItem {
            name: "sql".into(),
            color: PasteItemColor::Blue,
        },
    ];
    assert!(validate_paste_config(4, &dup).is_err());

    let reserved = vec![CustomPasteItem {
        name: "code".into(),
        color: PasteItemColor::Cyan,
    }];
    assert!(validate_paste_config(4, &reserved).is_err());

    let too_many: Vec<CustomPasteItem> = (0..=MAX_CUSTOM_PASTE_ITEMS)
        .map(|i| CustomPasteItem {
            name: format!("item_{i}"),
            color: PasteItemColor::Purple,
        })
        .collect();
    assert!(validate_paste_config(4, &too_many).is_err());
}

#[test]
fn color_roundtrip_covers_all_palette_entries() {
    for &color in PasteItemColor::ALL {
        let parsed = PasteItemColor::from_str(color.as_str()).expect("valid color");
        assert_eq!(parsed, color);
        assert!(color.hex().starts_with('#'));
        assert!(!color.label().is_empty());
    }
    assert!(PasteItemColor::from_str("neon").is_err());
}
