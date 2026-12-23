//! `<think>` / `<thinking>` 正文标签状态机：跨 chunk 拆分 thinking 与正文。
//!
//! 协议原生 reasoning（如 Google `thought: true`、Anthropic `thinking_delta`、
//! Responses `reasoning_*`）不经过此模块——仅 OpenAI 兼容网关的正文使用本状态机。
//! 完整开/闭标签才切换模式，跨 chunk 的半截标签或围栏标记先缓冲，不泄漏进正文；
//! Markdown 行内代码（`` `...` ``）与围栏代码块（```` ``` ```` / `~~~`）内的字面量标签
//! 不会触发状态翻转，原样保留输出。

use super::events::PartKind;

/// 开标签集合（正文 → 思考）。
const OPEN_TAGS: [&str; 2] = ["<think>", "<thinking>"];
/// 闭标签集合（思考 → 正文）。
const CLOSE_TAGS: [&str; 2] = ["</think>", "</thinking>"];

/// 标签状态机的输出：一段正文或一段思考。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub kind: PartKind,
    pub text: String,
}

/// 跨 chunk 标签拆分器（Markdown 代码上下文感知）。
#[derive(Debug)]
pub struct TagSplitter {
    /// 当前模式：正文内检测开标签，思考内检测闭标签。
    in_reasoning: bool,
    /// 尚未判定的尾部缓冲（可能是半截标签、半截反引号/波浪线串或未定行的闭围栏）。
    pending: String,
    /// 是否仍位于行首（允许最多 3 个前导空格，用于识别围栏代码块开/闭）。
    at_line_start: bool,
    /// 当前行首累计前导空格数（`> 3` 时退出行首围栏资格）。
    leading_spaces: u8,
    /// 围栏代码块状态：`Some((fence_char, open_len))`（``'`'`` 或 `'~'`，`open_len >= 3`）。
    fenced_code: Option<(char, usize)>,
    /// 行内代码反引号数量（`0` 表示不在行内代码中）。
    inline_code_ticks: usize,
    /// 连续换行计数（`\n\n` 段落边界用于重置未闭合的孤立反引号）。
    consecutive_newlines: u8,
}

impl Default for TagSplitter {
    fn default() -> Self {
        Self {
            in_reasoning: false,
            pending: String::new(),
            at_line_start: true,
            leading_spaces: 0,
            fenced_code: None,
            inline_code_ticks: 0,
            consecutive_newlines: 0,
        }
    }
}

impl TagSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂入一段正文增量；返回拆分后的段列表（可能为空：全部进缓冲）。
    pub fn feed(&mut self, text: &str) -> Vec<Segment> {
        let mut buffer = std::mem::take(&mut self.pending);
        buffer.push_str(text);
        let chars: Vec<char> = buffer.chars().collect();
        let mut out = Vec::new();
        let mut current = String::new();
        let mut index = 0_usize;

        while index < chars.len() {
            let ch = chars[index];

            // 1. 反引号 / 波浪线串：用于识别围栏代码块与行内代码跨度。
            if ch == '`' || ch == '~' {
                let mut run_len = 1_usize;
                while index + run_len < chars.len() && chars[index + run_len] == ch {
                    run_len += 1;
                }
                // 串到达当前 chunk 尾部：无法确定下一 chunk 是否还有同字符，先缓冲。
                if index + run_len == chars.len() {
                    self.pending = chars[index..].iter().collect();
                    break;
                }
                if let Some((fence_ch, open_len)) = self.fenced_code {
                    if ch == fence_ch
                        && self.at_line_start
                        && self.leading_spaces <= 3
                        && run_len >= open_len
                    {
                        let mut k = index + run_len;
                        while k < chars.len() && matches!(chars[k], ' ' | '\t' | '\r') {
                            k += 1;
                        }
                        if k == chars.len() {
                            // 闭围栏尚未看到换行，无法确认该行后续是否为空白，先缓冲。
                            self.pending = chars[index..].iter().collect();
                            break;
                        }
                        if chars[k] == '\n' {
                            for &c in &chars[index..=k] {
                                current.push(c);
                            }
                            self.fenced_code = None;
                            self.at_line_start = true;
                            self.leading_spaces = 0;
                            self.consecutive_newlines = 1;
                            index = k + 1;
                            continue;
                        }
                    }
                    for _ in 0..run_len {
                        current.push(ch);
                    }
                    self.at_line_start = false;
                    self.consecutive_newlines = 0;
                    index += run_len;
                    continue;
                }
                if self.inline_code_ticks == 0 {
                    if self.at_line_start && self.leading_spaces <= 3 && run_len >= 3 {
                        if ch == '`' {
                            // CommonMark §4.5：反引号围栏的 info string 不能包含反引号；
                            // 行首 ```foo``` 是 3 反引号行内代码而非围栏代码块。
                            let mut k = index + run_len;
                            let mut info_has_backtick = false;
                            let mut saw_newline = false;
                            while k < chars.len() {
                                if chars[k] == '\n' {
                                    saw_newline = true;
                                    break;
                                }
                                if chars[k] == '`' {
                                    info_has_backtick = true;
                                    break;
                                }
                                k += 1;
                            }
                            if !info_has_backtick && !saw_newline {
                                self.pending = chars[index..].iter().collect();
                                break;
                            }
                            if !info_has_backtick {
                                for _ in 0..run_len {
                                    current.push(ch);
                                }
                                self.fenced_code = Some((ch, run_len));
                                self.at_line_start = false;
                                self.consecutive_newlines = 0;
                                index += run_len;
                                continue;
                            }
                        } else {
                            for _ in 0..run_len {
                                current.push(ch);
                            }
                            self.fenced_code = Some((ch, run_len));
                            self.at_line_start = false;
                            self.consecutive_newlines = 0;
                            index += run_len;
                            continue;
                        }
                    }
                    if ch == '`' {
                        for _ in 0..run_len {
                            current.push(ch);
                        }
                        self.inline_code_ticks = run_len;
                        self.at_line_start = false;
                        self.consecutive_newlines = 0;
                        index += run_len;
                        continue;
                    }
                    for _ in 0..run_len {
                        current.push(ch);
                    }
                    self.at_line_start = false;
                    self.consecutive_newlines = 0;
                    index += run_len;
                    continue;
                }
                // 已在行内代码中：等长反引号串闭合行内代码。
                for _ in 0..run_len {
                    current.push(ch);
                }
                if ch == '`' && run_len == self.inline_code_ticks {
                    self.inline_code_ticks = 0;
                }
                self.at_line_start = false;
                self.consecutive_newlines = 0;
                index += run_len;
                continue;
            }

            // 2. 非代码态遇到 `<`：尝试匹配开/闭思考标签，或缓冲半截标签真前缀。
            if ch == '<' && self.fenced_code.is_none() && self.inline_code_ticks == 0 {
                let rest: String = chars[index..].iter().collect();
                if let Some(tag) = self.match_tag(&rest) {
                    self.emit(&mut out, &current);
                    current.clear();
                    self.in_reasoning = !self.in_reasoning;
                    self.at_line_start = false;
                    self.consecutive_newlines = 0;
                    index += tag.chars().count();
                    continue;
                }
                if self.is_tag_prefix(&rest) {
                    self.pending = rest;
                    break;
                }
            }

            // 3. 普通字符：原样输出并维护行首/段落换行状态。
            current.push(ch);
            match ch {
                '\n' => {
                    self.at_line_start = true;
                    self.leading_spaces = 0;
                    self.consecutive_newlines = self.consecutive_newlines.saturating_add(1);
                    if self.consecutive_newlines >= 2 && self.inline_code_ticks > 0 {
                        self.inline_code_ticks = 0;
                    }
                }
                '\r' => {}
                ' ' if self.at_line_start => {
                    self.leading_spaces = self.leading_spaces.saturating_add(1);
                    if self.leading_spaces > 3 {
                        self.at_line_start = false;
                    }
                }
                _ => {
                    self.at_line_start = false;
                    self.consecutive_newlines = 0;
                }
            }
            index += 1;
        }

        self.emit(&mut out, &current);
        out
    }

    /// 流结束：吐出残余缓冲；已进入 reasoning 时归 thinking（调用方据此
    /// 把终态标为不完整，不能把残余标签写进正文）。
    pub fn finish(&mut self) -> Vec<Segment> {
        let mut out = Vec::new();
        if !self.pending.is_empty() {
            let text = std::mem::take(&mut self.pending);
            self.emit(&mut out, &text);
        }
        out
    }

    /// 是否处于 reasoning 模式（流中断时保留 partial 判定用）。
    pub fn is_in_reasoning(&self) -> bool {
        self.in_reasoning
    }

    /// 追加一段文本到输出（相邻同 kind 自动合并，避免碎片化）。
    fn emit(&self, out: &mut Vec<Segment>, text: &str) {
        if text.is_empty() {
            return;
        }
        let kind = if self.in_reasoning {
            PartKind::Reasoning
        } else {
            PartKind::Text
        };
        if let Some(last) = out.last_mut()
            && last.kind == kind
        {
            last.text.push_str(text);
            return;
        }
        out.push(Segment {
            kind,
            text: text.to_string(),
        });
    }

    /// 当前模式下候选标签集合。
    fn candidates(&self) -> &'static [&'static str] {
        if self.in_reasoning {
            &CLOSE_TAGS
        } else {
            &OPEN_TAGS
        }
    }

    /// 在字符串开头尝试匹配完整标签。
    fn match_tag(&self, rest: &str) -> Option<&'static str> {
        self.candidates()
            .iter()
            .copied()
            .find(|tag| rest.starts_with(tag))
    }

    /// 判断 `rest` 是否为任一候选标签的真前缀（尚未完整到达的半截标签，如 `<thi`）。
    fn is_tag_prefix(&self, rest: &str) -> bool {
        self.candidates()
            .iter()
            .any(|tag| tag.starts_with(rest) && rest.len() < tag.len())
    }
}

#[cfg(test)]
mod tests;
