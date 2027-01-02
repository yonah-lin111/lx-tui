//! 事件循环接收的后台异步事件枚举（`AppEvent`）。

use std::collections::HashMap;
use std::path::PathBuf;

use crate::app::markdown::MentionEntry;
use crate::app::update;
use crate::tiling::PaneId;

use super::{agent_worktree, chat};

/// 应用级事件：后台任务（PTY 读线程、提及扫描、远程 SSH 与 git 查询）经此汇入主循环。
#[derive(Debug)]
pub enum AppEvent {
    PaneOutput(PaneId, u64, Vec<u8>),
    PaneExit(PaneId, u64),
    MentionScanned {
        /// 发起扫描的 prompt 编辑器标识；结果按此路由到显示中或挂起的草稿。
        prompt: PaneId,
        generation: u64,
        entries: Vec<MentionEntry>,
    },
    /// Remote 工作区 Prompt `@` 远端目录扫描结果。
    RemoteMentionScanned {
        prompt: PaneId,
        generation: u64,
        mount_prefix: String,
        resolved_root: Option<String>,
        truncated: bool,
        result: Result<Vec<MentionEntry>, String>,
    },
    /// Docs `@` 面板文件扫描结果；按编辑器标识与代号路由。
    DocsMentionScanned {
        editor: PaneId,
        generation: u64,
        entries: Vec<MentionEntry>,
    },
    /// lx 输入框 `@` 面板的目录扫描结果；按窗格、编辑器归属、代号与根路由。
    LxMentionScanned {
        pane: PaneId,
        owner: update::MentionScanOwner,
        generation: u64,
        root: PathBuf,
        entries: Vec<MentionEntry>,
    },
    /// 首页 skill 计数：后台预扫描完成。
    SkillsLoaded {
        root: Option<PathBuf>,
        total: usize,
        errors: usize,
        entries: Vec<crate::skills::SkillEntry>,
    },
    /// 工作区 git 元数据查询结果。
    GitRefreshed {
        query_key: PathBuf,
        cwd: PathBuf,
        result: crate::app::update::GitRefresh,
    },
    /// 信任检查的仓库根解析结果；主循环以其重新入队信任检查。
    TrustRootResolved {
        path: PathBuf,
        root: PathBuf,
        trigger: crate::app::trust::TrustTrigger,
    },
    /// 引用文件夹内容扫描结果。
    ReferencedScanned {
        id: u64,
        outcome: Result<crate::app::referenced::ReferencedScanOutcome, ()>,
    },
    /// 引用文件夹新增路径后台校验结果：规范化绝对路径或失败原因（含重复）。
    ReferencedValidated {
        id: u64,
        outcome: Result<PathBuf, crate::app::referenced::PathValidation>,
    },
    /// lx 聊天网络流事件（delta / finished）；按 request key 过滤。
    ChatNet(chat::ChatNetEvent),
    /// 旁路问答（`/btw`）的加载、提交与回答状态回投。
    Btw(chat::btw::BtwEvent),
    /// lx agent loop 的工具调用握手（pending/running/结果落库 ack）。
    /// 事件层在 DB 与状态都就绪后才回执，因此 loop 拿到 ticket 才执行文件 IO。
    AgentHost(chat::AgentHostEvent),
    /// 子 agent 轮次终态（需要 DB，回投事件循环结算）。
    SubagentFinished {
        key: crate::app::state::RequestKey,
        reason: crate::chat::events::StopReason,
        /// 多步累计 Token 预算耗尽（子轮专用）；与普通取消区分。
        budget_exceeded: bool,
        /// 细分部分/中断原因（如 Explorer 触顶无工具总结 `step_limit`）。
        partial_reason: Option<String>,
        usage: crate::db::chat::Usage,
        billing: crate::db::chat::Usage,
        /// 整轮累计吞吐（tok/s 口径）。
        throughput: crate::chat::agent_loop::TurnThroughput,
    },
    /// 子 agent 运行时自动压缩完成：把摘要作为 compact 检查点写入 DB 并挂到子 agent 面板。
    SubagentAutoCompact {
        key: crate::app::state::RequestKey,
        notice: crate::chat::compact::AutoCompactNotice,
        reply: Option<tokio::sync::oneshot::Sender<Result<(), crate::chat::agent_loop::HostError>>>,
    },
    /// 子 agent `wait_agent` 到期：事件层读库结算并回执。
    SubagentWaitReady {
        key: crate::app::state::RequestKey,
        targets: Vec<String>,
        timed_out: bool,
        all: bool,
        mode: crate::chat::agent::WaitMode,
        timeout_ms: u64,
        auto_continue: bool,
        reply: tokio::sync::oneshot::Sender<
            Result<crate::chat::agent::SubagentOutcome, crate::chat::agent_loop::HostError>,
        >,
    },
    /// 会话运行实例被回收后其进程的终态快照；停止在后台执行，终态必须回投落库。
    ProcessesReaped {
        workspace: PathBuf,
        epoch: String,
        snapshots: Vec<crate::chat::process::ProcessSnapshot>,
    },
    /// `/compact` 的后台执行结果（摘要请求 + 检查点事务）。
    CompactFinished {
        pane: PaneId,
        session_id: String,
        /// 会话 DB 工作区键（回执重载只认它）。
        workspace: PathBuf,
        /// 发起时的 operation id：迟到回执不得覆盖更新的一次执行。
        operation_id: String,
        outcome: chat::compact::CompactOutcome,
    },
    /// compact 撤销的后台执行结果（只切检查点状态与指针）。
    CompactReverted {
        pane: PaneId,
        session_id: String,
        /// 发起时冻结的会话 DB 工作区键；回执不得按当前窗格重新解析。
        workspace: PathBuf,
        /// 发起时的 operation id：迟到回执不得覆盖更新的一次执行。
        operation_id: String,
        outcome: Result<(), String>,
    },
    /// 最新轮次撤销的后台执行结果（文件恢复 + 最终事务）。
    RewindFinished {
        pane: PaneId,
        session_id: String,
        /// 发起时冻结的会话 DB 工作区键（回执重载只认它）。
        workspace: std::path::PathBuf,
        /// 发起时的 operation id：迟到回执不得覆盖更新的一次执行。
        operation_id: String,
        outcome: chat::RewindOutcome,
    },
    /// 本地命令 spawn 成功：登记进程 ID，按修订号决定是否清空草稿。
    UserShellSpawned {
        pane: PaneId,
        generation: u64,
        message_id: String,
        process_id: u64,
    },
    /// 本地命令 spawn 失败：记录失败原因，保留草稿可重试。
    UserShellSpawnFailed {
        pane: PaneId,
        generation: u64,
        message_id: String,
        code: String,
    },
    /// `lx` 会话自动标题或 Prompt 模板块 `/title` 后台生成完成。
    TitleGenerated(chat::TitleGeneratedEvent),
    /// 会话回顾（recap）后台生成完成。
    RecapGenerated(chat::recap::RecapGeneratedEvent),
    /// `/connect` 快捷连接的后台结果（凭证保存、OAuth 回调）。
    Connect(chat::connect::ConnectEvent),
    /// AI Web 后台会话事件（会话绑定、历史列表、历史加载与错误提示）。
    AiWeb(chat::web::AiWebEvent),
    /// OpenClaw Gateway 后台客户端事件（携带来源主机 ID）。
    OpenClaw(crate::openclaw::GatewayOpenClawEvent),
    /// OpenClaw 本机配置探测结果回投。
    OpenClawAutoDetected {
        pane: PaneId,
        detection: Option<crate::config::openclaw::LocalOpenClawDetection>,
    },
    /// OpenClaw 后台异步操作产生的窗格内反馈 Toast（如超限附件路径降级）。
    OpenClawToast {
        pane: PaneId,
        kind: crate::app::toast::ToastKind,
        message: String,
    },
    /// 远程 OpenClaw 附件打包失败拦截：不发送消息、回滚乐观轮次、恢复草稿并弹窗格错误 Toast。
    OpenClawRemoteAttachmentRejected {
        pane: PaneId,
        draft: String,
        reason: String,
    },
    /// 远程 OpenClaw 附件自动压缩或文件夹打包完成后的窗格内提示 Toast。
    OpenClawRemoteAttachmentNote {
        pane: PaneId,
        message: String,
    },
    /// Hybrid 外部 ACP Agent 异步事件（流式更新、等待就绪、轮次完成、启动/恢复就绪）。
    HybridAcp(chat::hybrid::HybridAcpEvent),
    /// 侧栏 Agents `Bind session` 弹窗历史会话异步列表回投。
    AgentSessionsListed {
        request_id: u64,
        pane: PaneId,
        kind: crate::detect::AgentKind,
        sessions: Vec<crate::agent_session::AgentSessionSummary>,
    },
    /// 运行中 Agent 切会话后台追踪结果回投。
    AgentSessionSynced {
        generation: u64,
        updates: Vec<crate::agent_session::matcher::SessionBindingUpdate>,
        last_seen_ts: HashMap<(String, crate::detect::AgentKind), i64>,
    },
    /// 后台从 CLI 会话元数据补采的 Agent 工作目录回投。
    AgentWorktreeCwdsSynced {
        generation: u64,
        updates: Vec<agent_worktree::SessionCwdUpdate>,
    },
    /// 运行时 Hook 开始执行（驱动 `chat_bar` 与 300ms 呼吸态防闪烁）。
    HookStarted {
        pane: PaneId,
        session_id: String,
        summary: crate::chat::hooks::HookRunSummary,
    },
    /// 运行时 Hook 执行完成（更新实时卡片并按需落库 `agent_hook_event`）。
    HookCompleted {
        pane: PaneId,
        workspace: PathBuf,
        session_id: String,
        summary: crate::chat::hooks::HookRunSummary,
        contexts: Vec<crate::chat::hooks::HookContextPayload>,
        persist: bool,
    },
    /// 后台 SSH 远程终端建连成功回投。
    RemoteConnected {
        pane: PaneId,
        connect_id: u64,
        host_id: String,
        display_target: String,
        addr: crate::config::remote::ParsedRemoteAddr,
        learned_fingerprint: Option<String>,
        session: crate::remote::RemoteSshSession,
    },
    /// 后台 SSH 远程终端建连失败回投。
    RemoteConnectFailed {
        pane: PaneId,
        connect_id: u64,
        display_target: String,
        error: crate::remote::RemoteConnectError,
    },
    /// 本地共享 Daemon SSE 实时同步与水合快照事件。
    Daemon(crate::daemon::DaemonClientEvent),
    /// `/move` 双 Tab 候选后台加载完成回投。
    MoveCandidatesLoaded {
        pane: PaneId,
        switched: Vec<crate::app::state::MoveCandidate>,
        workspaces: Vec<crate::app::state::MoveCandidate>,
    },
    /// `/cd` 面板后台工作树与嵌套仓库探测完成回投。
    CdWorktreesDiscovered {
        pane: PaneId,
        session_id: Option<String>,
        startup_cwd: PathBuf,
        generation: u64,
        outcome: crate::app::state::lx::slash::CdDiscoveryOutcome,
    },
    /// `/move` 目标目录存在性与 git 归属准备完成（进入信任判定或直接提交）。
    MoveSessionPrepared {
        pane: PaneId,
        session_id: String,
        target_path: PathBuf,
        repo_key: PathBuf,
        outcome: Result<(), String>,
    },
    /// `/move` 提交前的 git 元数据与联动路径就绪（进入 DB 原子事务）。
    MoveSessionCommitReady {
        pane: PaneId,
        session_id: String,
        target_path: PathBuf,
        repo_key: PathBuf,
        resolved_git: Option<crate::app::state::WorkspaceGit>,
        open_workspace_osc: Option<PathBuf>,
        outcome: Result<(), String>,
    },
    /// 外层 `lx-tui` 收到 `OSC 777;lx-open-workspace` 后的后台 git 元数据解析完成回投。
    BackgroundWorkspaceReady {
        path: PathBuf,
        git: Option<crate::app::state::WorkspaceGit>,
    },
}
