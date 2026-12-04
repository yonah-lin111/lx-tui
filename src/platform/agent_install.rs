//! 外部 Agent CLI 与 ACP 适配器的跨平台安装/更新命令规格及安装源推导。
//!
//! 所有 Unix / Windows 平台命令差异集中于此，按 `#[cfg(...)]` 门控。

use std::path::Path;

/// 外部组件安装来源分类（决定更新策略）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallSource {
    Npm,
    Homebrew,
    Native,
}

impl InstallSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Homebrew => "homebrew",
            Self::Native => "native",
        }
    }
}

/// Web Settings `Agents` 页可管理的全部白名单安装/更新目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentInstallTarget {
    OpenCode,
    Codex,
    CodexAcp,
    Claude,
    ClaudeAgentAcp,
    Agy,
}

impl AgentInstallTarget {
    pub const ALL: [Self; 6] = [
        Self::OpenCode,
        Self::Codex,
        Self::CodexAcp,
        Self::Claude,
        Self::ClaudeAgentAcp,
        Self::Agy,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::Codex => "codex",
            Self::CodexAcp => "codex-acp",
            Self::Claude => "claude",
            Self::ClaudeAgentAcp => "claude-agent-acp",
            Self::Agy => "agy",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenCode => "OpenCode CLI",
            Self::Codex => "Codex CLI",
            Self::CodexAcp => "Codex ACP Adapter",
            Self::Claude => "Claude Code CLI",
            Self::ClaudeAgentAcp => "Claude ACP Adapter",
            Self::Agy => "Antigravity CLI",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "opencode" => Some(Self::OpenCode),
            "codex" => Some(Self::Codex),
            "codex-acp" => Some(Self::CodexAcp),
            "claude" => Some(Self::Claude),
            "claude-agent-acp" => Some(Self::ClaudeAgentAcp),
            "agy" => Some(Self::Agy),
            _ => None,
        }
    }
}

/// 跨平台可执行命令规格（供后端执行与前端命令预览共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCommandSpec {
    /// 展示给用户的明文命令字符串。
    pub display: String,
    /// 主进程可执行程序名。
    pub program: String,
    /// 传给 `Command::args` 的参数数组。
    pub args: Vec<String>,
    /// 执行前必须存在于 PATH 的前置二进制列表。
    pub required_bins: Vec<&'static str>,
}

/// 依据可执行文件路径（含符号链接解析）推导安装来源，避免更新时误切换包管理器产生双份安装。
pub fn infer_install_source(binary_path: &Path) -> InstallSource {
    let canonical = std::fs::canonicalize(binary_path).ok();
    let check = |p: &Path| -> Option<InstallSource> {
        let lower = p.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        let is_windows_nodejs_shim = lower.ends_with(".cmd")
            && (lower.contains("/nodejs/") || lower.contains("/appdata/roaming/npm/"));
        if lower.contains("node_modules")
            || lower.contains("/.nvm/")
            || lower.contains("/nvm/")
            || lower.contains("/.volta/")
            || lower.contains("/volta/")
            || lower.contains("/.fnm/")
            || lower.contains("/fnm/")
            || lower.contains("/pnpm/")
            || lower.contains("/.pnpm/")
            || lower.contains("/yarn/")
            || lower.contains("/.yarn/")
            || lower.contains("/.bun/")
            || lower.contains("/npm/")
            || is_windows_nodejs_shim
        {
            return Some(InstallSource::Npm);
        }
        if lower.contains("/homebrew/")
            || lower.contains("/linuxbrew/")
            || lower.contains("/opt/homebrew/")
            || lower.contains("/cellar/")
            || lower.contains("/caskroom/")
        {
            return Some(InstallSource::Homebrew);
        }
        None
    };

    canonical
        .as_deref()
        .and_then(check)
        .or_else(|| check(binary_path))
        .unwrap_or(InstallSource::Native)
}

#[cfg(windows)]
fn npm_program() -> &'static str {
    "npm.cmd"
}

#[cfg(not(windows))]
fn npm_program() -> &'static str {
    "npm"
}

#[cfg(windows)]
fn shell_script_spec(ps_script: &str) -> AgentCommandSpec {
    AgentCommandSpec {
        display: format!("powershell -NoProfile -ExecutionPolicy Bypass -Command \"{ps_script}\""),
        program: "powershell.exe".to_string(),
        args: vec![
            "-NoProfile".to_string(),
            "-ExecutionPolicy".to_string(),
            "Bypass".to_string(),
            "-Command".to_string(),
            ps_script.to_string(),
        ],
        required_bins: vec!["powershell.exe"],
    }
}

#[cfg(not(windows))]
fn shell_script_spec(unix_cmd: &str) -> AgentCommandSpec {
    AgentCommandSpec {
        display: unix_cmd.to_string(),
        program: "bash".to_string(),
        args: vec!["-c".to_string(), unix_cmd.to_string()],
        required_bins: vec!["curl", "bash"],
    }
}

fn npm_install_spec(package: &str) -> AgentCommandSpec {
    let npm = npm_program();
    AgentCommandSpec {
        display: format!("npm install -g {package}@latest"),
        program: npm.to_string(),
        args: vec![
            "install".to_string(),
            "-g".to_string(),
            format!("{package}@latest"),
        ],
        required_bins: vec![npm],
    }
}

/// 构造安装命令规格。
pub fn install_command_spec(target: AgentInstallTarget) -> AgentCommandSpec {
    match target {
        AgentInstallTarget::OpenCode => {
            #[cfg(windows)]
            {
                shell_script_spec("irm https://opencode.ai/install.ps1 | iex")
            }
            #[cfg(not(windows))]
            {
                shell_script_spec("curl -fsSL https://opencode.ai/install | bash")
            }
        }
        AgentInstallTarget::Codex => npm_install_spec("@openai/codex"),
        AgentInstallTarget::CodexAcp => npm_install_spec("@agentclientprotocol/codex-acp"),
        AgentInstallTarget::Claude => {
            #[cfg(windows)]
            {
                shell_script_spec("irm https://claude.ai/install.ps1 | iex")
            }
            #[cfg(not(windows))]
            {
                shell_script_spec("curl -fsSL https://claude.ai/install.sh | bash")
            }
        }
        AgentInstallTarget::ClaudeAgentAcp => {
            npm_install_spec("@agentclientprotocol/claude-agent-acp")
        }
        AgentInstallTarget::Agy => {
            #[cfg(windows)]
            {
                shell_script_spec("irm https://antigravity.google/cli/install.ps1 | iex")
            }
            #[cfg(not(windows))]
            {
                shell_script_spec("curl -fsSL https://antigravity.google/cli/install.sh | bash")
            }
        }
    }
}

/// 构造更新命令规格（尊重本机已有安装源，避免 npm 与原生安装源冲突）。
pub fn update_command_spec(
    target: AgentInstallTarget,
    binary_path: Option<&Path>,
    command: Option<&str>,
    source: Option<InstallSource>,
) -> AgentCommandSpec {
    let fallback_bin = match target {
        AgentInstallTarget::OpenCode => "opencode",
        AgentInstallTarget::Codex => "codex",
        AgentInstallTarget::CodexAcp => "codex-acp",
        AgentInstallTarget::Claude => "claude",
        AgentInstallTarget::ClaudeAgentAcp => "claude-agent-acp",
        AgentInstallTarget::Agy => "agy",
    };
    let bin_display = command.unwrap_or(fallback_bin);
    let bin_program = binary_path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| bin_display.to_string());

    match target {
        AgentInstallTarget::OpenCode => AgentCommandSpec {
            display: format!("{bin_display} upgrade"),
            program: bin_program,
            args: vec!["upgrade".to_string()],
            required_bins: Vec::new(),
        },
        AgentInstallTarget::Codex => {
            if source == Some(InstallSource::Npm) {
                npm_install_spec("@openai/codex")
            } else {
                AgentCommandSpec {
                    display: format!("{bin_display} update"),
                    program: bin_program,
                    args: vec!["update".to_string()],
                    required_bins: Vec::new(),
                }
            }
        }
        AgentInstallTarget::CodexAcp => npm_install_spec("@agentclientprotocol/codex-acp"),
        AgentInstallTarget::Claude => {
            if source == Some(InstallSource::Npm) {
                npm_install_spec("@anthropic-ai/claude-code")
            } else {
                AgentCommandSpec {
                    display: format!("{bin_display} update"),
                    program: bin_program,
                    args: vec!["update".to_string()],
                    required_bins: Vec::new(),
                }
            }
        }
        AgentInstallTarget::ClaudeAgentAcp => {
            npm_install_spec("@agentclientprotocol/claude-agent-acp")
        }
        AgentInstallTarget::Agy => AgentCommandSpec {
            display: format!("{bin_display} update"),
            program: bin_program,
            args: vec!["update".to_string()],
            required_bins: Vec::new(),
        },
    }
}
