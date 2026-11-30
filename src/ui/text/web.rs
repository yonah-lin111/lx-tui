//! AI Web 提示词注入相关 TUI 文案（输入框角标、首页说明与提示 Toast）。

use crate::app::state::AiWebSite;

use super::ai_web_site_label;

pub const LX_AI_WEB_PROMPT_BADGE_ON: &str = "Prompt: On";
pub const LX_AI_WEB_PROMPT_BADGE_ON_SHORT: &str = "Prompt";
pub const LX_AI_WEB_PROMPT_BADGE_OFF: &str = "Prompt: Off";
pub const LX_AI_WEB_PROMPT_BADGE_OFF_SHORT: &str = "Off";
pub const LX_AI_WEB_PROMPT_BADGE_NONE: &str = "Prompt: None";
pub const LX_AI_WEB_PROMPT_BADGE_NONE_SHORT: &str = "None";
pub const LX_AI_WEB_PROMPT_HOME_ON: &str = "Prompt injection: On";
pub const LX_AI_WEB_PROMPT_HOME_OFF: &str = "Prompt injection: Off";
pub const LX_AI_WEB_PROMPT_HOME_TOGGLE_HINT: &str = "Shift+Tab to toggle";
pub const LX_AI_WEB_PROMPT_HOME_NONE: &str = "No prompt configured";
pub const LX_AI_WEB_PROMPT_SAVE_FAILED: &str = "Failed to save prompt toggle";

/// 按 AI Web 站点返回“未配置注入提示词”提示文案（`Shift+Tab` 切换提示用）。
pub fn lx_ai_web_prompt_not_configured(site: AiWebSite) -> String {
    format!("No prompt configured for {}", ai_web_site_label(site))
}
