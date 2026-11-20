//! OpenClaw（`LxEntry::Automation`）`/` 面板核心 TUI 交互命令裁剪逻辑。

use super::{SlashCommand, SlashEntry, alias_prefix_score, command_score};

/// Automation 模式 TUI 原生交互命令（固定 12 项核心命令）。
pub const AUTOMATION_COMMANDS: [SlashCommand; 12] = [
    SlashCommand::Agent,
    SlashCommand::Model,
    SlashCommand::New,
    SlashCommand::Resume,
    SlashCommand::Rename,
    SlashCommand::Rewind,
    SlashCommand::Fork,
    SlashCommand::Compact,
    SlashCommand::Reset,
    SlashCommand::Stop,
    SlashCommand::Tasks,
    SlashCommand::Exit,
];

/// 按 `query` 过滤 Automation 模式 12 项核心 TUI 交互命令。
pub fn openclaw_command_entries(query: &str) -> Vec<SlashEntry> {
    let query = query.trim_start_matches('/').to_lowercase();
    let mut scored: Vec<(u32, usize, SlashEntry)> = Vec::new();
    for (index, command) in AUTOMATION_COMMANDS.into_iter().enumerate() {
        let name_score = command_score(command.name(), &query);
        let alias_score = command
            .aliases()
            .iter()
            .filter_map(|alias| alias_prefix_score(alias, &query))
            .map(|score| score.saturating_sub(1))
            .max();
        if let Some(score) = name_score.into_iter().chain(alias_score).max() {
            scored.push((score, index, SlashEntry::Command(command)));
        }
    }

    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    scored.into_iter().map(|(_, _, entry)| entry).collect()
}
