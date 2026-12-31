//! 会话工作模式（Build / Plan）与实施审批领域契约。
//!
//! 纯数据与纯校验逻辑，无 `app`/`ui`/`event` 依赖：
//! - [`WorkMode`] 独立于 `entry_mode`（Native/Hybrid）、`SandboxMode`（权限上限）与
//!   `PlanSnapshot`（`update_todo` 进度清单）；
//! - 未知模式字符串一律返回 `None`（由调用方拒绝放行），绝不静默回退 `Build`；
//! - Plan 下仅允许写入显式绑定的计划文档路径，且在真正写入与提审前做规范化路径与内容指纹核验；
//! - 模型工具（`enter_plan` / `request_build`）只允许申请进入 Plan 或提交待审提案，
//!   没有任何 `approved: bool` 或 `switch_to_build` 字段。

use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 模型工具名：主动进入 Plan 模式。
pub const ENTER_PLAN_TOOL: &str = "enter_plan";
/// 模型工具名：在 Plan 模式下绑定/追加可写计划文档。
pub const BIND_PLAN_DOCS_TOOL: &str = "bind_plan_docs";
/// 模型工具名：在 Plan 模式下提交提案/计划文档以申请用户批准进入 Build。
pub const REQUEST_BUILD_TOOL: &str = "request_build";

/// 计划文档路径最大条数。
pub const MAX_BOUND_PLAN_DOCS: usize = 8;
/// 单个绑定文档路径最大字符数。
pub const MAX_BOUND_DOC_PATH_CHARS: usize = 256;
/// 提案标题最大字符数。
pub const MAX_REVIEW_TITLE_CHARS: usize = 160;
/// 提案正文最大字符数。
pub const MAX_REVIEW_PROPOSAL_CHARS: usize = 24_000;
/// `enter_plan` 原因最大字符数。
pub const MAX_ENTER_PLAN_REASON_CHARS: usize = 500;

/// 会话工作模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkMode {
    /// 默认执行模式：可按现有沙箱策略读写文件与运行命令。
    #[default]
    Build,
    /// 规划模式：默认只读；仅允许显式绑定的计划文档写入，必须经用户独立批准才可切回 Build。
    Plan,
}

impl WorkMode {
    /// 稳定持久化/协议字符串（全小写）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Plan => "plan",
        }
    }

    /// 输入框顶边框左侧小写标签。
    pub const fn badge_label(self) -> &'static str {
        self.as_str()
    }

    /// 严格解析持久化/协议字符串；未知值返回 `None`，绝不默认放行 Build。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "build" => Some(Self::Build),
            "plan" => Some(Self::Plan),
            _ => None,
        }
    }

    /// 是否处于 Plan 模式。
    pub const fn is_plan(self) -> bool {
        matches!(self, Self::Plan)
    }
}

impl fmt::Display for WorkMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 带单调版本号的模式快照：旧 epoch 下发出的工具或审批必须重判/失效。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ModeSnapshot {
    pub mode: WorkMode,
    pub epoch: u64,
}

/// 经主机读取并核验过内容版本的绑定计划文档快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewedFile {
    /// 相对工作区根的规范化路径（统一 `/` 分隔）。
    pub path: String,
    /// 文件正文 SHA-256 十六进制摘要。
    pub sha256: String,
    /// 文件字节数（提审时必须 > 0）。
    pub bytes: u64,
}

/// 待审提案正文：文档型（绑定文档集合）或纯对话方案正文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewBody {
    Proposal { text: String },
    Documents { files: Vec<ReviewedFile> },
}

impl ReviewBody {
    /// 持久化 `body_kind` 字段值。
    pub const fn kind_str(&self) -> &'static str {
        match self {
            Self::Proposal { .. } => "proposal",
            Self::Documents { .. } => "documents",
        }
    }

    /// 计算稳定的内容版本指纹（用于审批前与实施前一致性核验）。
    pub fn content_version(&self) -> String {
        let mut hasher = Sha256::new();
        match self {
            Self::Proposal { text } => {
                hasher.update(b"proposal\0");
                hasher.update(text.as_bytes());
            }
            Self::Documents { files } => {
                hasher.update(b"documents\0");
                let mut sorted: Vec<&ReviewedFile> = files.iter().collect();
                sorted.sort_by(|a, b| a.path.cmp(&b.path));
                for file in sorted {
                    hasher.update(file.path.as_bytes());
                    hasher.update(b"\0");
                    hasher.update(file.sha256.as_bytes());
                    hasher.update(b"\0");
                    hasher.update(file.bytes.to_string().as_bytes());
                    hasher.update(b"\n");
                }
            }
        }
        format_sha256_hex(&hasher.finalize())
    }
}

/// 绑定到 `(session_id, epoch, request_id, content_version)` 的待审实施请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildReviewRequest {
    pub session_id: String,
    pub request_id: String,
    pub epoch: u64,
    pub title: String,
    pub body: ReviewBody,
    pub content_version: String,
}

impl BuildReviewRequest {
    /// 构造并自动计算稳定 `content_version`。
    pub fn new(
        session_id: String,
        request_id: String,
        epoch: u64,
        title: String,
        body: ReviewBody,
    ) -> Self {
        let content_version = body.content_version();
        Self {
            session_id,
            request_id,
            epoch,
            title,
            body,
            content_version,
        }
    }
}

/// 审批记录状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Pending,
    Approved,
    Rejected,
    Stale,
}

impl ReviewStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Stale => "stale",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            "stale" => Some(Self::Stale),
            _ => None,
        }
    }
}

/// 用户在独立审批界面中的类型化裁决（绝不通过文本或 XML 推断）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BuildReviewDecision {
    /// 批准当前版本并切换到 Build 模式（使用默认批准指令，不误发无关草稿）。
    ApproveAndBuild,
    /// 批准当前版本并切换到 Build 模式，携带用户冻结的草稿消息发起实施轮。
    ApproveAndBuildWithMessage { message: String },
    /// 先执行 `/compact` 压缩当前 Plan 上下文，成功后自动批准切入 Build 并按审定计划执行。
    CompactAndBuild,
    /// 先执行 `/compact` 压缩当前 Plan 上下文，成功后自动批准切入 Build 并携带冻结草稿发起实施轮。
    CompactAndBuildWithMessage { message: String },
    /// 留在 Plan 模式并作废待审提案（可选携带修订反馈）。
    RequestChanges { feedback: String },
    /// 留在 Plan 模式（仅关闭审批面板）。
    StayInPlan,
    /// 空白 Plan（无提案且无绑定文档）下的显式退出，仅切回 Build，不启动新任务。
    ReturnToBuildEmpty,
}

/// `enter_plan` 模型工具参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnterPlanArgs {
    pub reason: Option<String>,
    pub bound_docs: Vec<String>,
}

/// `request_build` 模型工具参数（无 `approved` 字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestBuildArgs {
    pub title: String,
    pub proposal: Option<String>,
    pub files: Vec<String>,
}

/// `enter_plan` / `request_build` 工具结果的结构化详情（供结果 JSON 落库与历史系统卡片渲染）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkModeToolDetail {
    EnterPlan {
        reason: Option<String>,
        bound_docs: Vec<String>,
    },
    RequestBuild {
        title: String,
        files: Vec<String>,
        proposal: Option<String>,
        content_version: Option<String>,
    },
    Notice,
}

/// 解析 `enter_plan` 参数（严格白名单）。
pub fn parse_enter_plan_args(raw: &str) -> Result<EnterPlanArgs, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid enter_plan arguments: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "enter_plan arguments must be a JSON object".to_string())?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "reason" | "bound_docs") {
            return Err(format!("unknown enter_plan field: {key}"));
        }
    }
    let reason = match obj.get("reason") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.chars().count() > MAX_ENTER_PLAN_REASON_CHARS {
                return Err(format!(
                    "reason exceeds {MAX_ENTER_PLAN_REASON_CHARS} characters"
                ));
            }
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        _ => return Err("reason must be a string".to_string()),
    };
    let bound_docs = parse_doc_list(obj.get("bound_docs"), "bound_docs")?;
    Ok(EnterPlanArgs { reason, bound_docs })
}

/// 解析 `bind_plan_docs` 参数（严格白名单：仅接受非空 `files`）。
pub fn parse_bind_plan_docs_args(raw: &str) -> Result<EnterPlanArgs, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid bind_plan_docs arguments: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "bind_plan_docs arguments must be a JSON object".to_string())?;
    for key in obj.keys() {
        if key != "files" {
            return Err(format!("unknown bind_plan_docs field: {key}"));
        }
    }
    let bound_docs = parse_doc_list(obj.get("files"), "files")?;
    if bound_docs.is_empty() {
        return Err(
            "bind_plan_docs requires at least one workspace-relative .md/.txt file path."
                .to_string(),
        );
    }
    Ok(EnterPlanArgs {
        reason: None,
        bound_docs,
    })
}

/// 解析 `request_build` 参数（严格白名单，绝不接受 `approved` 字段）。
pub fn parse_request_build_args(raw: &str) -> Result<RequestBuildArgs, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid request_build arguments: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "request_build arguments must be a JSON object".to_string())?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "title" | "proposal" | "files") {
            return Err(format!("unknown request_build field: {key}"));
        }
    }
    let title = obj
        .get("title")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "title is required and must be non-empty".to_string())?;
    if title.chars().count() > MAX_REVIEW_TITLE_CHARS {
        return Err(format!("title exceeds {MAX_REVIEW_TITLE_CHARS} characters"));
    }
    let proposal = match obj.get("proposal") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.chars().count() > MAX_REVIEW_PROPOSAL_CHARS {
                return Err(format!(
                    "proposal exceeds {MAX_REVIEW_PROPOSAL_CHARS} characters"
                ));
            }
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        _ => return Err("proposal must be a string".to_string()),
    };
    let files = parse_doc_list(obj.get("files"), "files")?;
    if proposal.is_none() && files.is_empty() {
        return Err("either non-empty proposal text or files must be provided".to_string());
    }
    Ok(RequestBuildArgs {
        title: title.to_string(),
        proposal,
        files,
    })
}

fn parse_doc_list(val: Option<&serde_json::Value>, field: &str) -> Result<Vec<String>, String> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    if val.is_null() {
        return Ok(Vec::new());
    }
    let arr = val
        .as_array()
        .ok_or_else(|| format!("{field} must be an array of relative file paths"))?;
    if arr.len() > MAX_BOUND_PLAN_DOCS {
        return Err(format!("{field} exceeds max {MAX_BOUND_PLAN_DOCS} entries"));
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let raw = item
            .as_str()
            .ok_or_else(|| format!("{field} entries must be strings"))?;
        let norm = normalize_plan_doc_relative(raw)?;
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    Ok(out)
}

/// 规范化 Plan 绑定文档相对路径：
/// - 必须是非空相对路径（无 `..`、无控制字符、无根前缀）；
/// - 禁止绑定规则/脚本/配置文件（如 `AGENTS.md`、`.git/`、`Cargo.toml`、`*.sh`/`*.rs`/`*.py`/`*.js`/`*.ts`）；
/// - 必须是 `.md` / `.txt` 计划文档文件。
pub fn normalize_plan_doc_relative(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed.chars().count() > MAX_BOUND_DOC_PATH_CHARS {
        return Err("plan document path is empty or too long".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("plan document path contains control characters".to_string());
    }
    let path = Path::new(&trimmed);
    if path.is_absolute() {
        return Err(format!(
            "plan document path '{trimmed}' must be relative to the current workspace root (e.g. 'docs/feature/<slug>/design.md'). Do not use '..' or symlinks; if the target directory is outside the current workspace, call `change_directory` first to request switching the session working directory into it, or bind workspace-relative docs."
        ));
    }
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| "plan document path must be valid UTF-8".to_string())?;
                parts.push(s);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "disallowed path component in '{trimmed}': plan documents must stay inside the current workspace root (e.g. 'docs/feature/<slug>/design.md'). Do not use '..' or symlinks; call `change_directory` first to switch into an external directory."
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err("plan document path must identify a file".to_string());
    }
    if matches!(
        parts[0].to_ascii_lowercase().as_str(),
        ".git" | ".lx" | ".github" | ".opencode" | ".claude" | ".cursor"
    ) {
        return Err(format!("cannot bind protected directory in '{trimmed}'"));
    }
    let file_name = *parts.last().unwrap_or(&"");
    let lower_name = file_name.to_ascii_lowercase();
    if matches!(
        lower_name.as_str(),
        "agents.md"
            | "claude.md"
            | "gemini.md"
            | "readme.md"
            | "changelog.md"
            | "license.md"
            | "license.txt"
            | "cargo.toml"
            | "package.json"
    ) {
        return Err(format!(
            "cannot bind protected instruction file '{file_name}'"
        ));
    }
    if !(lower_name.ends_with(".md") || lower_name.ends_with(".txt")) {
        return Err(format!(
            "plan document '{file_name}' must be a .md or .txt file"
        ));
    }
    Ok(parts.join("/"))
}

/// 检查给定目标路径是否严格命中 Plan 绑定文档列表（防止软链接逃逸与父目录逃逸）。
pub fn is_path_allowed_in_plan(root: &Path, target: &Path, bound_docs: &[String]) -> bool {
    if bound_docs.is_empty() {
        return false;
    }
    let Ok(canon_root) = std::fs::canonicalize(root) else {
        return false;
    };
    let resolved = if target.is_absolute() {
        target.to_path_buf()
    } else {
        root.join(target)
    };
    let Some(canon_target) = canonicalize_allowing_missing_leaf(&resolved) else {
        return false;
    };
    let Ok(rel) = canon_target.strip_prefix(&canon_root) else {
        return false;
    };
    let rel_str = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    if rel_str.is_empty() {
        return false;
    }
    // 禁止经软链接指向外部或指向另一文件。
    if let Ok(meta) = std::fs::symlink_metadata(&resolved)
        && meta.file_type().is_symlink()
    {
        return false;
    }
    bound_docs.iter().any(|allowed| allowed == &rel_str)
}

/// 绑定计划文档核验错误分类：区分“已确认文件失效”与“暂时性环境/权限读取故障”。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyBoundDocsError {
    /// 已确认的文件变更/缺失/空白/软链/越界/非法 UTF-8/路径非法：可据此将匹配旧单标为 stale。
    DocumentInvalid(String),
    /// 工作区暂不可用、权限不足或其他暂时性 IO 错误：阻止执行并允许重试，绝不误清待审单。
    Unavailable(String),
}

impl VerifyBoundDocsError {
    pub fn into_message(self) -> String {
        match self {
            Self::DocumentInvalid(msg) | Self::Unavailable(msg) => msg,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::DocumentInvalid(msg) | Self::Unavailable(msg) => msg.as_str(),
        }
    }
}

/// 核验绑定文档列表均存在于工作区根内、非软链接、且正文非空；区分已确认失效与暂时性读取故障。
pub fn verify_bound_documents_detailed(
    root: &Path,
    relative_paths: &[String],
) -> Result<Vec<ReviewedFile>, VerifyBoundDocsError> {
    if relative_paths.is_empty() {
        return Err(VerifyBoundDocsError::DocumentInvalid(
            "no bound plan documents to verify".to_string(),
        ));
    }
    let canon_root = std::fs::canonicalize(root).map_err(|e| {
        VerifyBoundDocsError::Unavailable(format!("workspace root unavailable: {e}"))
    })?;
    let mut out = Vec::with_capacity(relative_paths.len());
    for raw in relative_paths {
        let norm =
            normalize_plan_doc_relative(raw).map_err(VerifyBoundDocsError::DocumentInvalid)?;
        let full = root.join(&norm);
        let meta = std::fs::symlink_metadata(&full).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                VerifyBoundDocsError::DocumentInvalid(format!(
                    "required plan document is missing: {norm}"
                ))
            } else {
                VerifyBoundDocsError::Unavailable(format!(
                    "failed to stat plan document '{norm}': {e}"
                ))
            }
        })?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(VerifyBoundDocsError::DocumentInvalid(format!(
                "plan document must be a regular file: {norm}"
            )));
        }
        let canon = std::fs::canonicalize(&full).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                VerifyBoundDocsError::DocumentInvalid(format!(
                    "required plan document is missing: {norm}"
                ))
            } else {
                VerifyBoundDocsError::Unavailable(format!(
                    "failed to resolve plan document '{norm}': {e}"
                ))
            }
        })?;
        if !canon.starts_with(&canon_root) {
            return Err(VerifyBoundDocsError::DocumentInvalid(format!(
                "plan document escapes workspace root: {norm}"
            )));
        }
        let bytes = std::fs::read(&canon).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                VerifyBoundDocsError::DocumentInvalid(format!(
                    "required plan document is missing: {norm}"
                ))
            } else {
                VerifyBoundDocsError::Unavailable(format!(
                    "failed to read plan document '{norm}': {e}"
                ))
            }
        })?;
        let text = std::str::from_utf8(&bytes).map_err(|_| {
            VerifyBoundDocsError::DocumentInvalid(format!(
                "plan document is not valid UTF-8: {norm}"
            ))
        })?;
        if text.trim().is_empty() {
            return Err(VerifyBoundDocsError::DocumentInvalid(format!(
                "plan document is empty: {norm}"
            )));
        }
        let sha256 = sha256_hex(&bytes);
        out.push(ReviewedFile {
            path: norm,
            sha256,
            bytes: bytes.len() as u64,
        });
    }
    Ok(out)
}

/// 核验绑定文档列表均存在于工作区根内、非软链接、且正文非空；返回带 SHA-256 的只读快照。
pub fn verify_bound_documents(
    root: &Path,
    relative_paths: &[String],
) -> Result<Vec<ReviewedFile>, String> {
    verify_bound_documents_detailed(root, relative_paths)
        .map_err(VerifyBoundDocsError::into_message)
}

/// 合并已有与新增的 Plan 绑定文档列表（去重保序并校验数量上限）。
pub fn merge_bound_docs(existing: &[String], incoming: &[String]) -> Result<Vec<String>, String> {
    let mut merged = Vec::with_capacity(existing.len().saturating_add(incoming.len()));
    for raw in existing.iter().chain(incoming.iter()) {
        let norm = normalize_plan_doc_relative(raw)?;
        if !merged.contains(&norm) {
            merged.push(norm);
        }
    }
    if merged.len() > MAX_BOUND_PLAN_DOCS {
        return Err(format!(
            "bound_docs exceeds max {MAX_BOUND_PLAN_DOCS} entries"
        ));
    }
    Ok(merged)
}

/// 生成注入 `<runtime_context>` 的 Plan 模式英文规则与绑定文档说明（使用默认 Plan 配置）。
pub fn render_plan_mode_context(bound_docs: &[String]) -> String {
    let default_cfg = crate::config::plan_mode::PlanModeConfig::default();
    let empty_mcp = crate::mcp::McpToolSnapshot::default();
    render_plan_mode_context_with_tools(bound_docs, &default_cfg, &empty_mcp)
}

/// 生成注入 `<runtime_context>` 的 Plan 模式英文规则、绑定文档说明与当前实际开放的工具/MCP 清单。
pub fn render_plan_mode_context_with_tools(
    bound_docs: &[String],
    plan_config: &crate::config::plan_mode::PlanModeConfig,
    mcp_snapshot: &crate::mcp::McpToolSnapshot,
) -> String {
    let docs_block = if bound_docs.is_empty() {
        "Bound writable plan documents: none.\n\
         - File write tools (`write`/`edit`/`apply_patch`) are blocked at runtime while no plan documents are bound.\n\
         - If you need to write a plan to workspace `.md`/`.txt` file(s) (for example `docs/feature/<topic>/design.md`), call `bind_plan_docs(files=[...])` alone in its own step to bind them and unlock write access to those exact files.\n\
         - If no plan file is needed, submit your complete plan directly via `request_build(title, proposal)`."
            .to_string()
    } else {
        let list = bound_docs
            .iter()
            .map(|doc| format!("  - `{doc}`"))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "Bound writable plan documents (the ONLY files you may write or edit in Plan mode):\n\
             {list}\n\
             - To bind additional workspace-relative `.md`/`.txt` plan files, call `bind_plan_docs(files=[...])` alone in its own step."
        )
    };
    let inspect_summary = if plan_config.is_builtin_enabled("inspect_command")
        && !plan_config.inspect_programs.is_empty()
    {
        let progs: Vec<&str> = plan_config
            .inspect_programs
            .iter()
            .map(String::as_str)
            .collect();
        format!(
            "Available `inspect_command` programs: {}.",
            progs.join(", ")
        )
    } else {
        "Available `inspect_command` programs: disabled by Settings -> Plan Mode.".to_string()
    };
    let allowed_mcp: Vec<&str> = mcp_snapshot
        .tools()
        .iter()
        .filter(|tool| crate::chat::tools::is_mcp_tool_allowed_in_plan(tool, plan_config))
        .map(|tool| tool.qualified.as_str())
        .collect();
    let mcp_summary = if allowed_mcp.is_empty() {
        "Available Plan-mode MCP tools: none currently connected.".to_string()
    } else {
        const MAX_LISTED: usize = 24;
        let shown: Vec<&str> = allowed_mcp.iter().copied().take(MAX_LISTED).collect();
        let extra = allowed_mcp.len().saturating_sub(MAX_LISTED);
        if extra > 0 {
            format!(
                "Available Plan-mode MCP tools ({} total): {}, ... (+{extra} more).",
                allowed_mcp.len(),
                shown.join(", ")
            )
        } else {
            format!(
                "Available Plan-mode MCP tools ({}): {}.",
                allowed_mcp.len(),
                shown.join(", ")
            )
        }
    };
    let inspect_allowed = plan_config.is_builtin_enabled("inspect_command")
        && !plan_config.inspect_programs.is_empty();
    let inspect_note = if inspect_allowed {
        ", `inspect_command`"
    } else {
        ""
    };
    let cwd_note = if plan_config.is_builtin_enabled("change_directory") {
        ", switching working directory (`change_directory`, subject to user approval)"
    } else {
        ""
    };
    let spawn_allowed = plan_config.is_builtin_enabled("spawn_agent");
    let subagent_allowed_note = if spawn_allowed {
        ", read-only `explorer` subagents"
    } else {
        ""
    };
    let subagent_spawn_line = if spawn_allowed {
        "\nFor new research, spawn only a read-only explorer."
    } else {
        ""
    };
    format!(
        "<plan_mode>\n\
         Plan mode is active. Do NOT modify source code, run non-readonly shell commands, or spawn writable subagents. Plan mode disables `exec_command` and `write_stdin`, even for read-only commands.\n\
         User messages do not authorize Build. Plan the work even when asked to execute it.\n\
         Only the host can switch modes after an explicit selection in the Build panel.\n\
         Discuss submitted documents without resubmitting an unchanged version.\n\
         After revising the documents, request a new review when the plan is ready.\n\
         Do not resume or send input to existing subagents in Plan mode.\n\
         Use available reports to answer questions about earlier work.{subagent_spawn_line}\n\
         Note: `update_todo` is a Build-mode task execution checklist and is disabled in Plan mode; author plans in bound `.md`/`.txt` documents or pass a proposal to `request_build`.\n\
         Allowed actions: read-only inspection (`read`, `search`, `glob`{inspect_note}, `web_search`, allowed MCP tools including `codebase-memory-mcp:index_repository` without `persistence: true`{subagent_allowed_note}), clarifying user questions (`ask`){cwd_note}, binding plan documents (`bind_plan_docs`), writing only bound plan documents, and submitting for approval (`request_build`).\n\
         {inspect_summary}\n\
         {mcp_summary}\n\
         {docs_block}\n\
         Workflow:\n\
         1. Explore the codebase inside Plan mode before designing; use `ask` only when genuine requirements or approach choices need user input.\n\
         2. Bind plan documents via `bind_plan_docs(files=[...])` if writing `.md`/`.txt` files, then write/update them (or prepare a concise proposal).\n\
         3. First submission: when the plan is ready for sign-off, call `request_build` and end your turn (never ask in plain text \"ready to implement?\" or use `ask` for approval).\n\
         4. Discussing already-submitted documents: answer questions directly in Plan mode without calling `request_build` again if the documents have not changed.\n\
         5. After revising documents: once edits are complete and ready, call `request_build` to submit the updated version.\n\
         </plan_mode>"
    )
}

/// 生成注入无头 `exec` 模式 `<runtime_context>` 的裁剪版 Plan 英文规则：
/// 保留权限、文档、子代理禁续用与只读调查边界，不引导调用无头 `ExecMain` 缺失的交互工具（`ask` / `enter_plan` / `request_build`）。
pub fn render_exec_plan_mode_context_with_tools(
    bound_docs: &[String],
    plan_config: &crate::config::plan_mode::PlanModeConfig,
    mcp_snapshot: &crate::mcp::McpToolSnapshot,
) -> String {
    let docs_block = if bound_docs.is_empty() {
        "Bound writable plan documents: none. File write tools (`write`/`edit`/`apply_patch`) are blocked at runtime."
            .to_string()
    } else {
        let list = bound_docs
            .iter()
            .map(|doc| format!("  - `{doc}`"))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "Bound writable plan documents (the ONLY files you may write or edit in Plan mode):\n{list}"
        )
    };
    let inspect_allowed = plan_config.is_builtin_enabled("inspect_command")
        && !plan_config.inspect_programs.is_empty();
    let inspect_note = if inspect_allowed {
        ", `inspect_command`"
    } else {
        ""
    };
    let spawn_allowed = plan_config.is_builtin_enabled("spawn_agent");
    let subagent_spawn_line = if spawn_allowed {
        "\nFor new research, spawn only a read-only explorer."
    } else {
        ""
    };
    let allowed_mcp: Vec<&str> = mcp_snapshot
        .tools()
        .iter()
        .filter(|tool| crate::chat::tools::is_mcp_tool_allowed_in_plan(tool, plan_config))
        .map(|tool| tool.qualified.as_str())
        .collect();
    let mcp_summary = if allowed_mcp.is_empty() {
        "Available Plan-mode MCP tools: none currently connected.".to_string()
    } else {
        let shown: Vec<&str> = allowed_mcp.iter().copied().take(24).collect();
        format!(
            "Available Plan-mode MCP tools ({}): {}.",
            allowed_mcp.len(),
            shown.join(", ")
        )
    };
    format!(
        "<plan_mode>\n\
         Plan mode is active in headless exec. Do NOT modify source code, run non-readonly shell commands, or spawn writable subagents. `exec_command`, `write_stdin`, and `update_plan` are disabled in Plan mode.\n\
         User messages do not authorize Build. Headless exec cannot switch modes or open an interactive approval panel; if Build approval is needed, explain in plain text that the user should approve in an interactive session.\n\
         Do not resume or send input to existing subagents in Plan mode.\n\
         Use available reports to answer questions about earlier work.{subagent_spawn_line}\n\
         Allowed read-only tools: `read`, `search`, `glob`{inspect_note}, `web_search`.\n\
         {mcp_summary}\n\
         {docs_block}\n\
         </plan_mode>"
    )
}

/// 生成注入 `<turn_context><runtime_context>` 的系统提示：
/// 用户关闭审批面板后在 Plan 模式继续发消息，旧待审提案已自动作废（不污染用户消息正文）。
pub fn render_plan_review_superseded_context(title: &str) -> String {
    let trimmed = escape_xml_text(title.trim());
    if trimmed.is_empty() {
        "<plan_review_superseded>\n\
         The user sent a new message in Plan mode instead of approving your previous `request_build` proposal, so that pending review was automatically cancelled. Stay in Plan mode (do NOT modify source code), address the user's message or revise any bound plan documents as requested, and call `request_build` again once ready for approval.\n\
         </plan_review_superseded>"
            .to_string()
    } else {
        format!(
            "<plan_review_superseded>\n\
             The user sent a new message in Plan mode instead of approving your previous `request_build` proposal (\"{trimmed}\"), so that pending review was automatically cancelled. Stay in Plan mode (do NOT modify source code), address the user's message or revise any bound plan documents as requested, and call `request_build` again once ready for approval.\n\
             </plan_review_superseded>"
        )
    }
}

fn escape_xml_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() {
            out.push(' ');
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Build 批准后注入给模型的系统提示词外层标签（用于免迁移识别 `◆ Build approved` 系统事件卡）。
pub const BUILD_APPROVED_OPEN_TAG: &str = "<build_approved";
pub const BUILD_APPROVED_CLOSE_TAG: &str = "</build_approved>";

/// 解析后的 Build 批准执行提示词结构（供 `◆ Build approved` 系统卡片展示元信息与折叠正文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildApprovedPromptInfo {
    pub compacted: bool,
    pub version: Option<String>,
    pub title: Option<String>,
    pub docs: Vec<String>,
    pub user_note: Option<String>,
    /// 去掉外层 `<build_approved ...>` 标签后实际注入给模型的完整英文指令正文。
    pub prompt_body: String,
}

/// 面向 UI / 复制 / 置顶 / 撤销回填的单点 Build 交接展示投影（不修改原始模型交接与 DB 文本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildApprovedDisplay {
    pub info: BuildApprovedPromptInfo,
    /// 真实用户附言（保留粘贴芯片原标记与换行）；无附言或存在不可判定分隔符歧义时为 `None`。
    pub user_note: Option<String>,
    /// 去掉已独立展示附言段后的卡片正文（歧义降级时保留去外层标签的完整正文）。
    pub card_body: String,
}

impl BuildApprovedDisplay {
    /// 返回上方用户正文块/复制/置顶使用的展示文本：有真实附言取原文，否则回退调用方传入的默认短句。
    pub fn display_note_or_default<'a>(&'a self, default_note: &'a str) -> &'a str {
        self.user_note.as_deref().unwrap_or(default_note)
    }
}

const ADDITIONAL_USER_INSTRUCTIONS_SEP: &str = "\n\nAdditional user instructions:\n";

fn has_valid_build_approved_open_tag(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix(BUILD_APPROVED_OPEN_TAG) else {
        return false;
    };
    matches!(
        rest.as_bytes().first(),
        Some(b'>' | b' ' | b'\t' | b'\n' | b'\r')
    )
}

fn has_known_build_approved_lead_in(inner: &str) -> bool {
    inner.starts_with("Approved after compacting context.")
        || inner.starts_with("Approved. Proceed with implementing")
        || inner.starts_with("Switched to Build mode after compacting")
        || inner.starts_with("Switched to Build mode from the Plan discussion.")
}

/// 判断一段消息正文是否为系统生成的 Build 批准执行注入块（校验合法标签边界与已知开场语）。
pub fn is_build_approved_prompt(raw: &str) -> bool {
    let trimmed = raw.trim();
    if !has_valid_build_approved_open_tag(trimmed) || !trimmed.ends_with(BUILD_APPROVED_CLOSE_TAG) {
        return false;
    }
    let Some(open_end) = trimmed.find('>') else {
        return false;
    };
    let Some(inner_end) = trimmed.len().checked_sub(BUILD_APPROVED_CLOSE_TAG.len()) else {
        return false;
    };
    if open_end + 1 > inner_end {
        return false;
    }
    let inner = trimmed[open_end + 1..inner_end].trim();
    has_known_build_approved_lead_in(inner)
}

/// 单点拆出 Build 交接消息的展示结构：区分真实附言（`Option`）与去附言后的卡片正文。
///
/// 歧义降级规则（design §6.4）：
/// - 文档与上下文交接结构固定，首处分隔符之后均归属真实附言（允许附言内再含同名小标题）；
/// - 内联 `Reviewed plan proposal:` 若出现多处候选分隔符无法可靠归属，保留完整正文在卡片内、
///   `user_note = None`（气泡显示默认动作，撤销不回填方案正文）。
pub fn project_build_approved_display(raw: &str) -> Option<BuildApprovedDisplay> {
    let mut info = parse_build_approved_prompt(raw)?;
    let inner = info.prompt_body.as_str();
    let matches: Vec<usize> = inner
        .match_indices(ADDITIONAL_USER_INSTRUCTIONS_SEP)
        .map(|(idx, _)| idx)
        .collect();
    // 仅检查首处分隔符之前的交接正文，避免文档交接的用户附言中包含同名文本被误判为内联提案歧义。
    let body_before_first_sep = matches.first().map_or(inner, |&first| &inner[..first]);
    let is_inline_proposal = body_before_first_sep.contains("\nReviewed plan proposal:\n");
    let (user_note, card_body) = match matches.as_slice() {
        [] => (None, inner.to_string()),
        [idx] => {
            let note = inner[*idx + ADDITIONAL_USER_INSTRUCTIONS_SEP.len()..].trim();
            let body = inner[..*idx].trim_end().to_string();
            if note.is_empty() {
                (None, body)
            } else {
                (Some(note.to_string()), body)
            }
        }
        [first, ..] if !is_inline_proposal => {
            let note = inner[*first + ADDITIONAL_USER_INSTRUCTIONS_SEP.len()..].trim();
            let body = inner[..*first].trim_end().to_string();
            if note.is_empty() {
                (None, body)
            } else {
                (Some(note.to_string()), body)
            }
        }
        _ => (None, inner.to_string()),
    };
    info.user_note = user_note.clone();
    Some(BuildApprovedDisplay {
        info,
        user_note,
        card_body,
    })
}

/// 解析 `<build_approved ...>...</build_approved>` 块的结构化元信息与纯指令正文。
pub fn parse_build_approved_prompt(raw: &str) -> Option<BuildApprovedPromptInfo> {
    let trimmed = raw.trim();
    if !is_build_approved_prompt(trimmed) {
        return None;
    }
    let open_end = trimmed.find('>')?;
    let open_header = &trimmed[..=open_end];
    let inner_end = trimmed.len().checked_sub(BUILD_APPROVED_CLOSE_TAG.len())?;
    if open_end + 1 > inner_end {
        return None;
    }
    let inner = trimmed[open_end + 1..inner_end].trim();

    let compacted = open_header.contains("compacted=\"true\"")
        || inner.starts_with("Approved after compacting context.");
    let version = extract_xml_attr(open_header, "version");

    let mut title = None;
    let mut docs = Vec::new();
    let mut in_docs = false;
    let mut user_note = None;

    if let Some(idx) = inner.find("\n\nAdditional user instructions:\n") {
        let note = inner[idx + "\n\nAdditional user instructions:\n".len()..].trim();
        if !note.is_empty() {
            user_note = Some(note.to_string());
        }
    }

    for line in inner.lines() {
        let l = line.trim();
        if l.starts_with("Reviewed plan proposal:")
            || l.starts_with("Additional user instructions:")
        {
            break;
        }
        if let Some(rest) = l.strip_prefix("Reviewed plan title:") {
            in_docs = false;
            let raw_title = rest.trim();
            // 去掉末尾的 ` (v:xxxxxxxx)` 版本标签，版本号已在卡片标题展示。
            let clean = match raw_title.rfind(" (v:") {
                Some(pos) if raw_title.ends_with(')') => raw_title[..pos].trim(),
                _ => raw_title,
            };
            if !clean.is_empty() {
                title = Some(clean.to_string());
            }
            continue;
        }
        if l.starts_with("Reviewed plan documents") {
            in_docs = true;
            continue;
        }
        if in_docs {
            if let Some(doc) = l.strip_prefix("- ") {
                let doc = doc.trim();
                if !doc.is_empty() {
                    docs.push(doc.to_string());
                }
                continue;
            }
            in_docs = false;
        }
    }

    Some(BuildApprovedPromptInfo {
        compacted,
        version,
        title,
        docs,
        user_note,
        prompt_body: inner.to_string(),
    })
}

fn extract_xml_attr(header: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = header.find(&needle)? + needle.len();
    let rest = &header[start..];
    let end = rest.find('"')?;
    let val = rest[..end].trim();
    (!val.is_empty()).then(|| val.to_string())
}

/// 构造审批通过后的 Build 实施首轮英文指令（以 `<build_approved>` 系统标签包裹，
/// 模型侧照常读取完整计划与附言，UI 层渲染为 `◆ Build approved` 系统事件卡片而非普通用户消息）。
pub fn build_approved_execution_prompt(
    title: &str,
    body: &ReviewBody,
    content_version: &str,
    custom_message: Option<&str>,
    compacted: bool,
) -> String {
    let short_ver: String = content_version.chars().take(8).collect();
    let mut lines = Vec::new();
    if compacted {
        lines.push(
            "Approved after compacting context. Switch to Build mode and implement the reviewed plan."
                .to_string(),
        );
    } else {
        lines.push(
            "Approved. Proceed with implementing the reviewed plan in Build mode.".to_string(),
        );
    }
    let clean_title = title.trim();
    if !clean_title.is_empty() {
        if short_ver.is_empty() {
            lines.push(format!("Reviewed plan title: {clean_title}"));
        } else {
            lines.push(format!(
                "Reviewed plan title: {clean_title} (v:{short_ver})"
            ));
        }
    }
    match body {
        ReviewBody::Documents { files } => {
            lines.push(
                "Reviewed plan documents (read and follow these files as the source of truth):"
                    .to_string(),
            );
            for file in files {
                lines.push(format!("- {}", file.path));
            }
        }
        ReviewBody::Proposal { text } => {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                lines.push("Reviewed plan proposal:".to_string());
                lines.push(trimmed.to_string());
            }
        }
    }
    if let Some(msg) = custom_message.map(str::trim).filter(|s| !s.is_empty()) {
        lines.push(String::new());
        lines.push(format!("Additional user instructions:\n{msg}"));
    }
    let mut attrs = Vec::new();
    if !short_ver.is_empty() {
        attrs.push(format!("version=\"{short_ver}\""));
    }
    if compacted {
        attrs.push("compacted=\"true\"".to_string());
    }
    let open = if attrs.is_empty() {
        format!("{BUILD_APPROVED_OPEN_TAG}>")
    } else {
        format!("{BUILD_APPROVED_OPEN_TAG} {}>", attrs.join(" "))
    };
    format!("{open}\n{}\n{BUILD_APPROVED_CLOSE_TAG}", lines.join("\n"))
}

/// 构造从 Plan 多轮 Q&A（无正式 `request_build` 提案）直接切 Build 实施的首轮英文指令。
/// 复用 `<build_approved>` 系统标签，使历史列表自动渲染为统一的 `◆ Build approved` 系统卡片。
pub fn build_plan_context_execution_prompt(
    bound_docs: &[String],
    custom_message: Option<&str>,
    compacted: bool,
) -> String {
    let mut lines = Vec::new();
    if compacted {
        lines.push(
            "Switched to Build mode after compacting the Plan discussion. Implement the agreed plan based on the compacted summary and any referenced plan documents."
                .to_string(),
        );
    } else {
        lines.push(
            "Switched to Build mode from the Plan discussion. Implement the agreed plan based on the Q&A and design decisions above."
                .to_string(),
        );
    }
    if !bound_docs.is_empty() {
        lines.push(
            "Reviewed plan documents (read and follow these files as the source of truth):"
                .to_string(),
        );
        for path in bound_docs {
            lines.push(format!("- {path}"));
        }
    }
    if let Some(msg) = custom_message.map(str::trim).filter(|s| !s.is_empty()) {
        lines.push(String::new());
        lines.push(format!("Additional user instructions:\n{msg}"));
    }
    let open = if compacted {
        format!("{BUILD_APPROVED_OPEN_TAG} compacted=\"true\">")
    } else {
        format!("{BUILD_APPROVED_OPEN_TAG}>")
    };
    format!("{open}\n{}\n{BUILD_APPROVED_CLOSE_TAG}", lines.join("\n"))
}

/// 计算字节切片的 SHA-256 小写十六进制字符串。
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format_sha256_hex(&hasher.finalize())
}

fn format_sha256_hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// 解析尚不存在的新文件/子目录路径：沿父目录上溯到最近已存在的祖先做 `canonicalize`，
/// 再拼接剩余相对段；若路径中出现 `..` 或软链接祖先逃逸，将在 `strip_prefix` 被拦截。
fn canonicalize_allowing_missing_leaf(path: &Path) -> Option<PathBuf> {
    if let Ok(existing) = std::fs::canonicalize(path) {
        return Some(existing);
    }
    let mut missing = Vec::new();
    let mut cursor = path;
    while std::fs::symlink_metadata(cursor).is_err() {
        let name = cursor.file_name()?.to_os_string();
        missing.push(name);
        cursor = cursor.parent()?;
    }
    let mut base = std::fs::canonicalize(cursor).ok()?;
    for seg in missing.into_iter().rev() {
        base.push(seg);
    }
    Some(base)
}

#[cfg(test)]
mod tests;
