//! OpenClaw（`LxEntry::Automation`）动态斜杠命令与 TUI 交互命令合并逻辑。

use std::collections::HashSet;

use crate::openclaw::OpenClawCommandInfo;
pub use crate::openclaw::OpenClawCommandSource;
use crate::ui::text;

use super::{SlashCommand, SlashEntry, alias_prefix_score, command_score};

/// Gateway `commands.list` 动态发现的 OpenClaw 斜杠命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawDynamicCommand {
    /// 规范命令名（不含前导 `/`），如 `"status"`、`"think"`。
    pub name: String,
    pub aliases: Vec<String>,
    pub description: String,
    pub source: OpenClawCommandSource,
    pub accepts_args: bool,
    pub argument_hint: Option<String>,
    /// 带前导 `/` 的显示文本（供渲染层直接借用）。
    pub command_text: String,
}

impl OpenClawDynamicCommand {
    pub fn from_info(info: &OpenClawCommandInfo) -> Self {
        let clean_name = info.name.trim().trim_start_matches('/').to_string();
        let command_text = format!("/{clean_name}");
        Self {
            name: clean_name,
            aliases: info
                .aliases
                .iter()
                .map(|a| a.trim().trim_start_matches('/').to_string())
                .filter(|a| !a.is_empty())
                .collect(),
            description: info.description.clone(),
            source: info.source,
            accepts_args: info.accepts_args,
            argument_hint: info.argument_hint.clone(),
            command_text,
        }
    }

    pub fn source_tag(&self) -> &'static str {
        match self.source {
            OpenClawCommandSource::Native => text::SLASH_TAG_OPENCLAW,
            OpenClawCommandSource::Skill => text::SLASH_TAG_SKILL,
            OpenClawCommandSource::Plugin => text::SLASH_TAG_PLUGIN,
        }
    }
}

/// Automation 模式 TUI 原生交互命令（顺序固定，排在动态命令之前）。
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

/// 按 `query` 合并 Automation TUI 交互命令与 Gateway `commands.list` 动态命令（去重同名词与别名）。
pub fn openclaw_command_entries(
    query: &str,
    dynamic_commands: &[OpenClawCommandInfo],
) -> Vec<SlashEntry> {
    let query = query.trim_start_matches('/').to_lowercase();
    let mut handled: HashSet<String> = HashSet::new();
    for cmd in AUTOMATION_COMMANDS {
        handled.insert(cmd.name().to_ascii_lowercase());
        for alias in cmd.aliases() {
            handled.insert(alias.to_ascii_lowercase());
        }
    }

    let mut scored: Vec<(u32, usize, SlashEntry)> = Vec::new();
    for (index, command) in AUTOMATION_COMMANDS.into_iter().enumerate() {
        let name_score = command_score(command.name(), &query);
        // Automation 专属 `/models` 别名仅匹配 `/model`（保持全局 `SlashCommand::Model.aliases()` 为空），
        // 让输入 `/models` 并回车优先打开交互模型选择器，而 `/models <provider>` 仍透传 Gateway。
        let automation_models_score = (command == SlashCommand::Model)
            .then(|| alias_prefix_score("models", &query))
            .flatten();
        let alias_score = command
            .aliases()
            .iter()
            .filter_map(|alias| alias_prefix_score(alias, &query))
            .map(|score| score.saturating_sub(1))
            .chain(automation_models_score)
            .max();
        if let Some(score) = name_score.into_iter().chain(alias_score).max() {
            scored.push((score, index, SlashEntry::Command(command)));
        }
    }

    let base_idx = AUTOMATION_COMMANDS.len();
    let mut seen_dynamic: HashSet<String> = HashSet::new();
    for (offset, info) in dynamic_commands.iter().enumerate() {
        let dyn_cmd = OpenClawDynamicCommand::from_info(info);
        if dyn_cmd.name.is_empty() {
            continue;
        }
        let key = dyn_cmd.name.to_ascii_lowercase();
        if handled.contains(&key) || !seen_dynamic.insert(key.clone()) {
            continue;
        }
        let name_score = command_score(&key, &query);
        let alias_score = dyn_cmd
            .aliases
            .iter()
            .filter_map(|alias| alias_prefix_score(&alias.to_ascii_lowercase(), &query))
            .map(|score| score.saturating_sub(1))
            .max();
        if let Some(score) = name_score.into_iter().chain(alias_score).max() {
            scored.push((
                score,
                base_idx.saturating_add(offset),
                SlashEntry::OpenClawDynamic(dyn_cmd),
            ));
        }
    }

    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    scored.into_iter().map(|(_, _, entry)| entry).collect()
}
