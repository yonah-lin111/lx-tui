//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn text_skip_rows_drops_the_header() {
    let cols = CardCols::Text(vec![Some((0, 1)), None, Some((2, 3))]);
    assert_eq!(cols.skip_rows(1), CardCols::Text(vec![None, Some((2, 3))]));
    assert_eq!(cols.skip_rows(9), CardCols::Text(Vec::new()));
}

#[test]
fn text_is_blank_only_when_every_row_is_none() {
    assert!(CardCols::Text(vec![None, None]).text_is_blank());
    assert!(!CardCols::Text(vec![None, Some((1, 2))]).text_is_blank());
    assert!(!CardCols::Full.text_is_blank());
}

#[test]
fn full_and_chip_skip_keeps_their_own_semantics() {
    assert_eq!(CardCols::Full.skip_rows(3), CardCols::Full);
    let chip = CardCols::Chip { first: 1, last: 9 };
    assert_eq!(chip.skip_rows(0), chip);
}
