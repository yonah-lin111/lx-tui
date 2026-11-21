//! Notice 正文文本清洗与按显示宽度安全折行（宽字符 / CJK / 英文单词不断裂）。

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::ui::text;

/// 将单行文本中的换行符与控制字符折叠为空格。
pub(super) fn sanitize_single_line(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 保留显式换行并对宽字符/CJK 与英文单词按显示宽度安全折行，超出 `max_lines` 时末行尾追加 `…`。
pub(super) fn wrap_notice_body(body: &str, width: usize, max_lines: usize) -> Vec<String> {
    if body.trim().is_empty() {
        return Vec::new();
    }
    let width = width.max(1);
    let max_lines = max_lines.max(1);
    let normalized = normalize_body_text(body);
    let mut lines = Vec::new();

    for raw_line in normalized.split('\n') {
        if raw_line.is_empty() {
            lines.push(String::new());
        } else {
            wrap_paragraph(raw_line, width, &mut lines);
        }
    }

    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            if last.width() < width {
                last.push('…');
            } else {
                *last = text::ellipsize_width(last, width);
            }
        }
    }
    lines
}

fn normalize_body_text(body: &str) -> String {
    let trimmed = body.trim_end_matches(['\r', '\n']);
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        match ch {
            '\r' => {}
            '\t' => out.push_str("  "),
            '\n' => out.push('\n'),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn wrap_paragraph(raw_line: &str, width: usize, lines: &mut Vec<String>) {
    let mut current = String::new();
    let mut col = 0usize;
    let mut seen_non_space = false;
    let mut iter = raw_line.char_indices().peekable();

    let flush = |cur: &mut String, col_ref: &mut usize, out: &mut Vec<String>| {
        out.push(cur.trim_end_matches(' ').to_string());
        cur.clear();
        *col_ref = 0;
    };

    while let Some(&(start, ch)) = iter.peek() {
        if ch == ' ' {
            iter.next();
            if !seen_non_space && col + 1 < width {
                current.push(' ');
                col += 1;
            } else if seen_non_space && col > 0 {
                if col < width {
                    current.push(' ');
                    col += 1;
                } else {
                    flush(&mut current, &mut col, lines);
                }
            }
            continue;
        }

        seen_non_space = true;
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        let mut end = start + ch.len_utf8();
        iter.next();
        if cw < 2 {
            // 收集连续窄字符，保持英文单词不断裂；宽字符与空格处允许断行。
            while let Some(&(idx, next_ch)) = iter.peek() {
                if next_ch == ' ' || UnicodeWidthChar::width(next_ch).unwrap_or(0) >= 2 {
                    break;
                }
                end = idx + next_ch.len_utf8();
                iter.next();
            }
        }

        let token = &raw_line[start..end];
        let tw = token.width();
        if col + tw <= width {
            current.push_str(token);
            col += tw;
        } else if tw <= width {
            if col > 0 {
                flush(&mut current, &mut col, lines);
            }
            current.push_str(token);
            col = tw;
        } else {
            // 超宽无空白片段或 width==1 的宽字符：按字符显示宽度硬断。
            if col > 0 {
                flush(&mut current, &mut col, lines);
            }
            for wch in token.chars() {
                let w_cw = UnicodeWidthChar::width(wch).unwrap_or(0);
                if col > 0 && col + w_cw > width {
                    flush(&mut current, &mut col, lines);
                }
                current.push(wch);
                col += w_cw;
            }
        }
        if col >= width && cw >= 2 {
            flush(&mut current, &mut col, lines);
        }
    }

    if !current.is_empty() || !seen_non_space {
        lines.push(current.trim_end_matches(' ').to_string());
    }
}
