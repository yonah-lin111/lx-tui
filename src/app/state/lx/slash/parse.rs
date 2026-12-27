//! `/` 命令模糊打分与单行命令解析（从 `slash.rs` 拆分）。

use super::{SlashCommand, composer};

/// 命令名模糊匹配打分（对齐 `@` 提及的层次：精确 > 前缀 > 子串 > 子序列）。
///
/// 返回 None 表示不匹配；分数越高越靠前。空查询给基础分（保持固定顺序）。
///
/// 二级面板（`/resume`、`/model`）的过滤复用同一套打分，只把 `name` 换成条目文本。
pub(crate) fn command_score(name: &str, query: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(100);
    }
    if name == query {
        return Some(1000);
    }
    if name.starts_with(query) {
        return Some(800);
    }
    if name.contains(query) {
        return Some(600);
    }
    // 子序列：query 的字符按序出现在 name 中。
    let mut chars = name.chars();
    let mut matched = 0usize;
    for needle in query.chars() {
        if chars.by_ref().any(|ch| ch == needle) {
            matched += 1;
        } else {
            return None;
        }
    }
    (matched == query.chars().count()).then_some(400)
}

/// 别名匹配打分：仅精确/前缀（不做子串/子序列，避免 `/r` 之类误命中别名）。
///
/// 别名是「用另一个名字访问同一命令」，按从头输入的名字匹配即可。
pub(crate) fn alias_prefix_score(alias: &str, query: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(100);
    }
    if alias == query {
        return Some(1000);
    }
    alias.starts_with(query).then_some(800)
}

/// 全文首行首词命令位置判定：仅当光标位于首行（前方无换行）、首个非空字符是 `/` 且不在围栏代码块内时触发。
///
/// 输入 `/model` 并确认后消费整条命令，不写入草稿或 DB；第 2 行起输入 `/plan` 等不会误弹命令面板。
pub fn slash_trigger(input: &str, cursor: usize) -> Option<String> {
    if cursor > input.len() || !input.is_char_boundary(cursor) {
        return None;
    }
    let before = &input[..cursor];
    // 围栏代码块内不触发。
    if crate::app::prompt::list::in_fence(input, cursor) {
        return None;
    }
    // lx 聊天斜杠命令只认全文首行首词；光标前存在换行（含裸 `\r`）即处于第 2+ 行，永不触发 `/` 候选面板。
    if before.contains('\n') || before.contains('\r') {
        return None;
    }
    // 行首前导空白（空格或 Tab）后必须是 `/`，且命令词内部不含空白（输入空格即进入命令参数区，关闭候选面板）。
    let trimmed_prefix = before.trim_start_matches([' ', '\t']);
    if !trimmed_prefix.starts_with('/') || trimmed_prefix.contains(char::is_whitespace) {
        return None;
    }
    Some(trimmed_prefix.to_string())
}

/// 当输入框全文处于某带参命令的「已回显命令 + 尾随空格、尚无有效参数」状态时，
/// 返回应当紧跟渲染的灰色参数说明文案（如 `"[name]"`）。
///
/// 兼容主名（`/rename `）与别名（`/title `）。
pub fn active_argument_hint(input: &str) -> Option<&'static str> {
    active_argument_hint_for(input, true)
}

/// 按当前编辑器是否允许 `/report` 返回参数说明文案（Native/Hybrid/Automation 主输入框不提示 `/report `）。
pub fn active_argument_hint_for(input: &str, allow_report: bool) -> Option<&'static str> {
    if input.contains('\n') || input.contains('\r') {
        return None;
    }
    let trimmed = input.trim_start_matches([' ', '\t']);
    let line = trimmed.strip_prefix('/')?;
    for command in [
        SlashCommand::Rename,
        SlashCommand::Btw,
        SlashCommand::Plan,
        SlashCommand::Build,
        SlashCommand::Review,
        SlashCommand::Cd,
    ] {
        let matched = std::iter::once(command.name())
            .chain(command.aliases().iter().copied())
            .any(|keyword| {
                line.strip_prefix(keyword)
                    .is_some_and(|rest| rest.starts_with(' ') && rest.trim().is_empty())
            });
        if matched {
            return command.argument_hint();
        }
    }
    if allow_report {
        composer::argument_hint(input)
    } else {
        None
    }
}

/// 仅当全文首行首个非空词为 `/<cmd>`（允许行首空格或 Tab，禁止前导换行），
/// 且其后为空或任意空白（空格 / Tab / 换行）时匹配；返回剥离命令与首尾空白后的可选多行正文。
fn parse_head_slash_command<'a>(input: &'a str, cmd: &str) -> Option<Option<&'a str>> {
    let trimmed = input.trim_start_matches([' ', '\t']);
    let rest = trimmed.strip_prefix('/')?.strip_prefix(cmd)?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let payload = rest.trim();
    Some((!payload.is_empty()).then_some(payload))
}

/// 解析 `/plan [task]`（支持多行正文）：首行首词为 `/plan` 且后接空白（含换行）或结尾时生效。
pub fn parse_plan_command(input: &str) -> Option<Option<&str>> {
    parse_head_slash_command(input, SlashCommand::Plan.name())
}

/// 解析 `/build [note]`（支持多行附言）：首行首词为 `/build` 且后接空白（含换行）或结尾时生效。
pub fn parse_build_command(input: &str) -> Option<Option<&str>> {
    parse_head_slash_command(input, SlashCommand::Build.name())
}

/// 解析 `/btw [prompt]`：返回 `(prompt, 是否为裸命令)`。
///
/// 与 `/rename` 不同，问题允许换行：命令词必须是首个非空白词，其余全文都是问题。
pub fn parse_btw_command(input: &str) -> Option<(&str, bool)> {
    let trimmed = input.trim_start_matches([' ', '\t']);
    let line = trimmed.strip_prefix('/')?;
    let rest = line.strip_prefix(SlashCommand::Btw.name())?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let prompt = rest.trim();
    Some((prompt, prompt.is_empty()))
}

/// 解析单行 `/rename`（或别名 `/title`）命令输入；
/// 若匹配，返回命令后的参数切片（已去除首尾空白，可能为空串 `""`）。
pub fn parse_rename_command(input: &str) -> Option<&str> {
    let trimmed = input.trim_start_matches([' ', '\t']);
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }
    let line = trimmed.strip_prefix('/')?;
    for keyword in std::iter::once(SlashCommand::Rename.name())
        .chain(SlashCommand::Rename.aliases().iter().copied())
    {
        if let Some(rest) = line.strip_prefix(keyword)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return Some(rest.trim());
        }
    }
    None
}

/// 解析单行 `/cd`（或别名 `/dir`、`/cwd`）命令输入；
/// 若匹配，返回命令后的参数切片（已去除首尾空白，可能为空串 `""`）。
pub fn parse_cd_command(input: &str) -> Option<&str> {
    let trimmed = input.trim_start_matches([' ', '\t']);
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }
    let line = trimmed.strip_prefix('/')?;
    for keyword in
        std::iter::once(SlashCommand::Cd.name()).chain(SlashCommand::Cd.aliases().iter().copied())
    {
        if let Some(rest) = line.strip_prefix(keyword)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return Some(rest.trim());
        }
    }
    None
}

/// 解析 `/review [instructions]`（或别名 `/code-review`）；支持多行自定义评审指令。
///
/// 返回 `Some("")` 表示裸 `/review`（应打开交互目标选择面板），`Some(args)` 表示直接按自定义指令启动。
pub fn parse_review_command(input: &str) -> Option<&str> {
    let trimmed = input.trim_start_matches([' ', '\t']);
    let line = trimmed.strip_prefix('/')?;
    for keyword in std::iter::once(SlashCommand::Review.name())
        .chain(SlashCommand::Review.aliases().iter().copied())
    {
        if let Some(rest) = line.strip_prefix(keyword)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return Some(rest.trim());
        }
    }
    None
}

/// 解析 Web 主输入框的 `/report [note]` 命令；支持多行备注，与详情 composer 保持一致。
pub fn parse_report_command(input: &str) -> Option<&str> {
    let trimmed = input.trim_start_matches([' ', '\t']);
    let line = trimmed.strip_prefix('/')?;
    let (word, rest) = line
        .split_once(char::is_whitespace)
        .map_or((line, ""), |(word, rest)| (word, rest));
    if !word.eq_ignore_ascii_case(SlashCommand::Report.name()) {
        return None;
    }
    Some(rest.trim())
}

#[cfg(test)]
mod tests;
