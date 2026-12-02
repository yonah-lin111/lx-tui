//! Docs 编辑器渲染门控（`!templates`）单测：
//! 占位文案为 Docs 专用，且 `&&&`/`+++` 不渲染左色条、顶边或块按钮。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::prompt::Prompt;
use crate::tiling::PaneId;
use crate::ui::right_panel::prompt::render;
use crate::ui::text;

#[test]
fn docs_editor_renders_docs_placeholder_and_skips_template_chrome() {
    let area = Rect::new(0, 0, 36, 8);
    let mut empty = Prompt::new_docs(PaneId::from_raw_for_test(2));
    empty.resize(area.width, area.height);
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &empty, None);
    let row0: String = (0..area.width)
        .map(|dx| buf[(area.x + dx, area.y)].symbol().to_string())
        .collect();
    assert!(row0.starts_with(text::DOCS_PLACEHOLDER), "row0={row0:?}");

    let mut docs = Prompt::new_docs(PaneId::from_raw_for_test(3));
    docs.resize(area.width, area.height);
    docs.set_text(
        "&&& addTemplate --start {title: Note}\n- Reference: src/main.rs\n&&& addTemplate --end",
    );
    let mut buf2 = Buffer::empty(area);
    render(area, &mut buf2, &docs, None);

    // 首列不得出现模板块左侧色条 `▎` 或顶边 `▂`。
    for dy in 0..area.height {
        let sym = buf2[(area.x, area.y + dy)].symbol();
        assert_ne!(
            sym,
            text::PROMPT_BLOCK_BAR,
            "row {dy} should not draw block bar"
        );
        assert_ne!(
            sym,
            text::PROMPT_BLOCK_TOP_BORDER,
            "row {dy} should not draw block top border"
        );
    }
    let first_line: String = (0..area.width)
        .map(|dx| buf2[(area.x + dx, area.y)].symbol().to_string())
        .collect();
    assert!(first_line.starts_with("&&& addTemplate"));
}
