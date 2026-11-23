//! 纯文本流图与单线/双线/圆角字符框图的轻量识别助手。
//!
//! 用于把模型直接输出的无围栏纯文本流程图（`│`/`▼`/`├─>`/`└─>`）和布局草图（`┌─┐`）
//! 从 4 空格缩进代码块与行内 Markdown 标记折叠中豁免，保持树形缩进与右侧边框精确对齐。

use super::PrevBlock;

/// 判断一行是否以制表符/框线字符或纵向流向箭头开头（忽略前导空白）。
pub(super) fn is_diagram_line(line: &str) -> bool {
    line.trim_start().chars().next().is_some_and(|ch| {
        matches!(
            ch,
            '┌' | '┐'
                | '└'
                | '┘'
                | '├'
                | '┤'
                | '┬'
                | '┴'
                | '┼'
                | '─'
                | '│'
                | '▼'
                | '▲'
                | '╭'
                | '╮'
                | '╰'
                | '╯'
                | '╔'
                | '╗'
                | '╚'
                | '╝'
                | '╠'
                | '╣'
                | '╦'
                | '╩'
                | '╬'
                | '═'
                | '║'
        )
    })
}

/// 判断一行是否为闭合字符框图行（顶边、底边、分隔行或左右双竖线围合的内容行）。
///
/// 命中后跳过行内 Markdown 解析，避免框内的反引号/星号/下划线/删除线被折叠后导致右边框错位。
pub(super) fn is_box_frame_line(line: &str) -> bool {
    let trimmed = line.trim();
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    match first {
        '┌' | '╭' | '╔' => chars.any(|ch| matches!(ch, '┐' | '╮' | '╗')),
        '└' | '╰' | '╚' => chars.any(|ch| matches!(ch, '┘' | '╯' | '╝')),
        '├' | '╠' => chars.any(|ch| matches!(ch, '┤' | '╣')),
        '│' | '║' => chars.any(|ch| matches!(ch, '│' | '║')),
        _ => false,
    }
}

/// CommonMark §4.4：缩进代码块不得在无空行间隔的情况下直接打断段落（`Paragraph`）。
pub(super) fn can_start_indented_code(prev_block: Option<PrevBlock>, saw_blank_line: bool) -> bool {
    saw_blank_line || !matches!(prev_block, Some(PrevBlock::Paragraph { .. }))
}
