//! 应用层效应出箱：纯数据描述需要受控服务执行的外部操作（DB 读写与剪贴板）。
//!
//! `app` 层只登记效应、不执行 IO；事件循环内的持久化服务按序执行并向状态层回报。

use std::path::PathBuf;

mod requests;
pub use requests::*;

use super::trust::TrustTrigger;

/// 会话加载意图：区分显式打开（重置窗格并跟底）与后台静默对账（保留阅读位置与在途输入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadChatIntent {
    /// 用户显式打开（`/resume`、`/fork`、延迟恢复首次加载等）：重置视图并跟随底部。
    Open,
    /// 后台静默对账（Daemon 结算或断线重连补偿）：校验绑定/代次/修订后仅合并持久化内容。
    Reconcile {
        /// 入队时窗格的本地代次（用于识别期间用户 `/new`、切会话或开启新轮）。
        expected_generation: u64,
        /// 已知最低修订号（`None` 表示未知，如重连补偿；`Some(rev)` 表示不接受更旧快照）。
        min_revision: Option<u64>,
    },
}

/// 用户 shell 停止范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserShellStopScope {
    /// 双 Esc / 会话清理：pending shell 与整个聊天排队队列都清空。
    All,
    /// 停止面板：只停 shell，保留普通聊天排队项。
    ShellsOnly,
}

/// 临时提示词升格为正式条目时携带的一页（名称、正文与可选 Todo 绑定）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptPageDraft {
    pub name: String,
    pub content: String,
    pub todo_binding: Option<crate::db::PromptTodoBinding>,
}

/// 一次待执行的副作用。
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// 信任检查：路径或所属仓库根已信任则执行续作，否则弹出信任浮层。
    ///
    /// `root` 为已解析的仓库主 checkout（worktree 对话框）；None 表示仓库归属未知，
    /// 服务未命中快速判定时由事件层后台解析后回投。
    CheckTrust {
        path: PathBuf,
        root: Option<PathBuf>,
        trigger: TrustTrigger,
    },
    /// 记录工作区信任（写库）。
    GrantTrust { path: PathBuf, name: String },
    /// 新建文件夹（根层或子层）。
    CreateFolder {
        workspace: PathBuf,
        parent_id: Option<i64>,
        name: String,
    },
    /// 新建提示词（建立单一空 `Page 1`）；`folder_id` 为 None 时挂根层。
    CreatePrompt {
        workspace: PathBuf,
        folder_id: Option<i64>,
        name: String,
    },
    /// 保存临时草稿为正式条目（连页写入指定文件夹）；成功后移除临时对象。
    SaveDraft {
        workspace: PathBuf,
        folder_id: Option<i64>,
        name: String,
        /// 临时提示词的全部页（名称、正文）。
        pages: Vec<PromptPageDraft>,
        /// 保存后应显示的页索引（临时对象当前页）。
        active: usize,
    },
    /// 重命名文件夹。
    RenameFolder {
        workspace: PathBuf,
        id: i64,
        name: String,
    },
    /// 删除文件夹（级联子文件夹与条目）。
    DeleteFolder { workspace: PathBuf, id: i64 },
    /// 移动提示词到另一个容器；`folder_id` 为 None 时回根层。
    MovePrompt {
        workspace: PathBuf,
        id: i64,
        folder_id: Option<i64>,
    },
    /// 移动文件夹到另一个容器；`parent_id` 为 None 时回根层。
    MoveFolder {
        workspace: PathBuf,
        id: i64,
        parent_id: Option<i64>,
    },
    /// 重命名提示词。
    RenamePrompt {
        workspace: PathBuf,
        id: i64,
        name: String,
    },
    /// 删除提示词。
    DeletePrompt { workspace: PathBuf, id: i64 },
    /// 保存提示词页正文；回执携带页 id 与修订号，成功后只确认对应页。
    SavePromptContent {
        workspace: PathBuf,
        id: i64,
        /// 数据库页 id。
        page_id: i64,
        content: String,
        /// 发起保存时的 prompt 编辑器标识与内容修订号。
        prompt: crate::tiling::PaneId,
        revision: u64,
    },
    /// 追加一页到末尾并设为当前页（新页立即进入命名编辑）。
    CreatePage {
        workspace: PathBuf,
        id: i64,
        name: String,
        /// 新页初始正文（普通新建为空串，Fork 为克隆正文）。
        content: String,
        /// 新页初始 Todo 绑定（普通新建与 Fork 均为 None；保留字段供建页通路）。
        todo_binding: Option<crate::db::PromptTodoBinding>,
    },
    /// 更新已保存提示词页的 Todo 绑定关系（传 None 解绑）。
    SetPromptPageTodoBinding {
        workspace: PathBuf,
        prompt_id: i64,
        page_id: i64,
        binding: Option<crate::db::PromptTodoBinding>,
    },
    /// 批量清除所有匹配 Todo 目标的 Prompt 页绑定（跨工作区，含未打开/未载入工作区）。
    ///
    /// 触发源：Todo 面板 `Unbind prompt`，以及 Temp 页抢占已保存页绑定时的 DB 排他清理。
    UnbindAllPromptTodoPages {
        targets: Vec<crate::db::PromptTodoBinding>,
    },
    /// 删除一页（最后一页不可删除由应用层阻止）。
    DeletePage {
        workspace: PathBuf,
        id: i64,
        page_id: i64,
    },
    /// 记录提示词的当前页（跨面板同步“上次打开的页”）。
    SetActivePage {
        workspace: PathBuf,
        id: i64,
        page_id: i64,
    },
    /// 添加引用文件夹记录（路径已由后台校验与规范化）。
    ///
    /// `anchor` 为来源菜单锚点；写成功后据此重开菜单并把新增项滚入可见范围。
    AddReferencedFolder {
        workspace: PathBuf,
        path: String,
        anchor: (u16, u16),
    },
    /// 删除引用文件夹记录（仅移除记录，不动磁盘内容）。
    DeleteReferencedFolder { workspace: PathBuf, id: i64 },
    /// 全局 Docs 持久化效应（文件夹与文档条目 CRUD、移动与内容保存）。
    Docs(crate::app::docs::DocsEffect),
    /// 复制文本到系统剪贴板并弹出反馈 toast。
    ///
    /// `anchor` 决定 toast 位置：`None` 走屏幕顶部居中；`Some(pane)` 落在该窗格
    /// （main content）顶部居中——复制动作发生在哪儿，反馈就出现在哪儿。
    CopyToClipboard {
        text: String,
        anchor: Option<crate::tiling::PaneId>,
    },
    // ===== lx 聊天 =====
    /// 开启一轮聊天：DB 写入 session(首轮)+user+streaming assistant。
    ///
    /// 成功回投 `ChatTurnCommitted`；失败回投 `ChatTurnFailed`（草稿保留可重试）。
    BeginChatTurn {
        pane: crate::tiling::PaneId,
        generation: u64,
        workspace: PathBuf,
        session_id: Option<String>,
        draft: String,
        attachments: Vec<crate::db::chat::MessageAttachmentInput>,
        model: crate::db::chat::ModelSnapshot,
        /// 是否为真实独立用户提示词（仅 `true` 时参与模型净变化基线判定与锚定更新生成）。
        is_prompt_turn: bool,
    },
    /// 启动网络流：按冻结模型快照与装配上下文执行，结果按 key 回投。
    StartChatStream {
        key: crate::app::state::lx::RequestKey,
        assistant_id: String,
        /// 本轮是否新建了会话行：仅 `true` 时允许把默认 `build` 初始行持久化为窗格选中的 `Plan`。
        is_new_session: bool,
    },
    /// 启动 AI Web 网页对话流（通过本机 ego-browser 驱动网页端并以行协议回投）。
    StartAiWebStream {
        key: crate::app::state::lx::RequestKey,
        site: crate::app::state::lx::AiWebSite,
        /// 当前站点选中的模型名称（如 `"3.8 Flash"` / `"4 Argon"` / `"DeepSeek"`）。
        model: String,
        /// 当前站点选中的思考等级（如 `"low"` / `"medium"` / `"high"` / `"deepthink"` / `"off"`）。
        thinking: String,
        prompt: String,
        /// 待通过 CDP `DOM.setFileInputFiles` 注入网页 `<input type="file">` 的本地文件绝对路径列表。
        files: Vec<String>,
        /// 原地编辑（`/rewind`）时需在网页编辑框内保留的已有云端附件文件名列表。
        keep_files: Vec<String>,
        /// 若本轮紧随 `/rewind` 之后发送，指示网页端应原地编辑第几条用户消息（0 基）。
        edit_user_index: Option<usize>,
    },
    /// 重置 AI Web 网页端会话（`/new` 时触发网页开启新对话）。
    ResetAiWebSession {
        site: crate::app::state::lx::AiWebSite,
    },
    /// 将单个 AI Web 站点的提示词注入开关写回 `config/web.json`（持锁 RMW，保留正文与其它站点）。
    SaveAiWebPromptEnabled {
        site: crate::app::state::lx::AiWebSite,
        enabled: bool,
    },
    /// AI Web `/report`：用本地 API 模型对纯内存对话转写执行一次性报告总结。
    GenerateWebReport {
        pane: crate::tiling::PaneId,
        operation_id: String,
        site: crate::app::state::lx::AiWebSite,
        session_title: Option<String>,
        note: String,
        transcript: crate::chat::compact::WebReportTranscript,
    },
    /// 右侧 Web `/report` 总结完成：写一次性 handoff 文件并在目标工作区新建终端 Tab 启动独立 `lx`。
    LaunchWebReportTab {
        pane: crate::tiling::PaneId,
        workspace: usize,
        target_entry: crate::app::state::LxEntry,
        source: String,
        body: String,
    },
    /// `/new` 时从磁盘全量重读最新配置（对齐 Codex `prepare_fresh_session`：
    /// `ai.json` / `connect.json` / `subagents.json` / `sandbox.json` / `settings.json` /
    /// `skills.json` / `mcp.json`），让跨进程修改的设置在新建会话立即生效。
    ReloadDiskConfig { pane: crate::tiling::PaneId },
    /// 在系统文件管理器中定位并选中指定文件（macOS Finder `open -R` / Windows Explorer `/select,` / Linux 打开父目录）。
    RevealInFileManager { path: PathBuf },
    /// 下载 AI Web（Gemini / Grok）生成图片的原图到配置目录（默认 `~/Desktop`）。
    DownloadAiWebOriginalImage {
        pane: crate::tiling::PaneId,
        session_id: String,
        attachment_id: String,
        site: crate::app::state::lx::AiWebSite,
        original_url: String,
        fallback_url: String,
        file_stem: String,
    },
    /// 取消在途网络流（流取消后仍走 Finishing 收尾保存 partial）。
    CancelChatStream {
        key: crate::app::state::lx::RequestKey,
    },
    /// 受保护的 Daemon 定向取消（仅未答快速撤回使用；按 generation + assistant_message_id 校验）。
    CancelDaemonTurnForTakeBack {
        pane: crate::tiling::PaneId,
        session_id: String,
        expected_generation: u64,
        expected_assistant_message_id: String,
    },
    /// 执行受保护的未答末轮快速撤回事务并恢复发起端草稿（不回滚文件、不写 Rewind notice）。
    TakeBackUnansweredTurn {
        pane: crate::tiling::PaneId,
        session_id: String,
        user_message_id: String,
        assistant_message_id: String,
        expected_revision: u64,
        frozen_draft: String,
        frozen_spans: crate::app::markdown::TrackedSpans,
    },
    /// 提交一次 `ask` 作答；事件层据此唤醒 agent loop。
    ///
    /// `call_id` 是防串台的唯一凭据：UI 面板可能已被新提问替换，旧面板的迟到提交
    /// 必须与当前挂起项比对后丢弃。
    AnswerAsk {
        key: crate::app::state::lx::RequestKey,
        call_id: String,
        submission: crate::chat::tools::AskSubmission,
    },
    /// 持久化会话沙箱模式覆盖（`None` = 跟随全局默认）；已有消息且模式变化时记录切换时间线。
    PersistSandboxMode {
        workspace: PathBuf,
        session_id: String,
        mode: Option<crate::config::sandbox::SandboxMode>,
        switch_commit: Option<crate::db::chat::PermissionSwitchCommit>,
    },
    /// 持久化会话工作模式（Build / Plan）切换并同步同会话多窗格。
    PersistWorkMode {
        pane: crate::tiling::PaneId,
        session_id: String,
        mode: crate::chat::work_mode::WorkMode,
        bound_docs: Option<Vec<String>>,
        record_switch: bool,
    },
    /// 提交用户在独立 Build Approval 面板中的类型化裁决（批准 / 要求修订 / 退回）。
    ResolveBuildReview {
        pane: crate::tiling::PaneId,
        session_id: String,
        request_id: String,
        epoch: u64,
        content_version: String,
        operation_id: String,
        decision: crate::chat::work_mode::BuildReviewDecision,
    },
    /// 已有会话手动打开 Build 面板时由事件层读取权威 DB 资格并按 `open_id` 校验后回填。
    OpenBuildReviewPanel {
        pane: crate::tiling::PaneId,
        session_id: String,
        expected_epoch: u64,
        open_id: u64,
    },
    /// 受条件保护的“按当前讨论上下文直接切 Build 并实施”事务（与压缩后路径共享最终 DB 检查）。
    BuildFromPlanContext {
        pane: crate::tiling::PaneId,
        session_id: String,
        epoch: u64,
        bound_docs: Vec<String>,
        custom_message: Option<String>,
        post_consume_revision: Option<u64>,
    },
    /// 受条件保护的“仅切回 Build（不发新轮、保留草稿）”事务。
    SwitchToBuildOnly {
        pane: crate::tiling::PaneId,
        session_id: String,
        epoch: u64,
        expected_pending_request_id: Option<String>,
    },
    /// 无正式 `request_build` 提案时（多轮 Plan Q&A），先在 Plan 模式下跑 `/compact`，
    /// 压缩完成后由事件层自动切回 Build 并派发实施轮次。
    CompactAndBuildFromPlanContext {
        pane: crate::tiling::PaneId,
        session_id: String,
        epoch: u64,
        bound_docs: Vec<String>,
        custom_message: Option<String>,
    },
    /// 通知守护进程从 DB 重新广播会话工作模式与待审状态，使同会话多客户端实时同步。
    NotifyDaemonWorkModeSync { session_id: String },
    /// 手动 `/cd` 切换会话工作目录（由事件层在后台解析目录并同步落库/状态/Toast）。
    ChangeSessionCwd {
        pane: crate::tiling::PaneId,
        session_id: Option<String>,
        workspace: Option<PathBuf>,
        startup_cwd: Option<PathBuf>,
        current_cwd: PathBuf,
        raw_path: String,
        /// 发起时的输入框修订号：只有回投时仍匹配才允许清空草稿。
        draft_revision: u64,
    },
    /// 打开 `/cd` 面板时在后台探测同仓可用工作树与嵌套独立仓库（一次打开仅查询一次）。
    DiscoverCdWorktrees {
        pane: crate::tiling::PaneId,
        session_id: Option<String>,
        startup_cwd: PathBuf,
        history_paths: Vec<PathBuf>,
        generation: u64,
    },
    /// 提交一次沙箱审批裁决；事件层据此唤醒 agent loop。
    AnswerApproval {
        key: crate::app::state::lx::RequestKey,
        call_id: String,
        decision: crate::chat::sandbox::SandboxApprovalDecision,
    },
    /// 提交一次外部 ACP 原生权限裁决：`option_id` 原样回传，`kind` 供事件层记账
    /// （`allow_always` 写入会话白名单）。
    AnswerExternalApproval {
        key: crate::app::state::lx::RequestKey,
        call_id: String,
        option_id: String,
        kind: String,
    },
    /// 提交一次外部 ACP `mode: "url"` 确认结果。
    AnswerExternalUrl {
        key: crate::app::state::lx::RequestKey,
        call_id: String,
        decision: crate::app::state::lx::ExternalUrlDecision,
    },
    /// 外部实例的提问：只取消该外部 elicitation 并弹出下一条；不打断主 Agent 轮次。
    CancelExternalAsk {
        key: crate::app::state::lx::RequestKey,
        call_id: String,
    },
    /// 提交一条异步提问答案；事件层负责注入后续上下文（忙: step 边界 / 闲: 新 turn）。
    AnswerAsyncAsk {
        pane: crate::tiling::PaneId,
        call_id: String,
        questions: Vec<crate::chat::tools::ask::AskQuestion>,
        submission: crate::chat::tools::AskSubmission,
    },
    /// 显式取消一条异步提问（标记 dismissed，不打断主 Agent 轮次）。
    ///
    /// 可选携带 `session_id`，避免删空会话重置窗格 `session_id` 后 Daemon 桥丢弃取消同步。
    DismissAsyncAsk {
        pane: crate::tiling::PaneId,
        session_id: Option<String>,
        call_id: String,
    },
    /// `/rewind` 撤销 `◆ Async answer` 后，通知 Daemon 将对应异步提问重新登记回待答队列。
    RequeueAsyncAsk {
        pane: crate::tiling::PaneId,
        session_id: String,
        call_id: String,
        questions: Vec<crate::chat::tools::ask::AskQuestion>,
    },
    /// Committing 阶段取消：等 DB ack 后直接落 interrupted、不发 HTTP。
    CancelChatCommit {
        pane: crate::tiling::PaneId,
        generation: u64,
    },
    /// 终态写入：最后 parts、outcome、消息 usage 与整轮 billing 同事务落库。
    FinishChatTurn {
        key: crate::app::state::lx::RequestKey,
        assistant_id: String,
        parts: Vec<crate::db::chat::ChatPart>,
        outcome: crate::db::chat::TurnOutcome,
        /// 最后一次模型响应：写入消息行（上下文/统计）。
        usage: crate::db::chat::Usage,
        /// 整轮累计：写入会话账单。
        billing: crate::db::chat::Usage,
        /// 整轮吞吐与墙钟：写入消息行供重启后复算 tok/s。
        stats: crate::db::chat::TurnStats,
        /// 中断细分原因（如 `user_cancelled` / `hook_stopped` / `token_budget` / `step_limit`）。
        interrupt_reason: Option<String>,
        /// 该助手消息最后有效步的结构化输入估算（无对应估算或无有效用量时为 None）。
        context_input_estimate: Option<crate::db::chat::ContextInputEstimate>,
    },
    /// 流中 checkpoint：完整 parts 快照幂等覆盖 streaming 行（≤500ms/4KiB 合并）。
    CheckpointChatTurn {
        workspace: PathBuf,
        assistant_id: String,
        parts: Vec<crate::db::chat::ChatPart>,
    },
    /// 读取当前工作区会话列表（`/resume` 首页）。
    ListChatSessions { pane: crate::tiling::PaneId },
    /// 列出本会话仍在运行的后台进程（后台任务页的进程 tab）。
    ///
    /// 进程句柄不进 `AppState`（`app/` 不持有进程），因此与 `/resume` 同一模式：
    /// 这里只发请求，由事件层从运行实例取快照后回投。
    ListSessionProcesses { pane: crate::tiling::PaneId },
    /// 停止指定会话进程（后台任务页按 `^d`）。
    StopSessionProcess {
        pane: crate::tiling::PaneId,
        /// 模型见过的进程会话 ID。
        process_session_id: u64,
    },
    /// 列出父会话的 subagent 元数据（打开 Agents 页签 / 刷新）。
    ListSubagents {
        pane: crate::tiling::PaneId,
        parent_session: String,
    },
    /// 懒加载某个 subagent 的完整消息流。
    LoadSubagentSession {
        pane: crate::tiling::PaneId,
        agent_id: String,
        child_session: String,
    },
    /// 取消该会话下的子 turn：`agent_id` 为 Some 时只停选中的那一个，
    /// None 时停全部（会话删除共用）。
    CancelSubagents {
        session_id: String,
        agent_id: Option<String>,
    },
    /// 用户主动停止 subagent（Agents `^d` / 停止面板）：标记 `stopped_by_user`、
    /// 取消目标子树排队输入，且不生成报告；主 agent 不得自行恢复。
    StopSubagentsByUser {
        session_id: String,
        agent_id: Option<String>,
    },
    /// 停止当前会话全部受管后台进程（停止面板的 `Stop all shells`）。
    StopAllSessionProcesses { pane: crate::tiling::PaneId },
    /// 加载父会话的外部 ACP Agent 记录（打开 `TaskTab::External` / 会话恢复）。
    LoadExternalAgents {
        pane: crate::tiling::PaneId,
        session_id: String,
    },
    /// 用户主动停止外部 ACP Agent（停止面板 / `TaskTab::External` 按 `^d`）。
    /// `agent_id` 为 `None` 时停止该会话全部运行中外部实例。
    StopExternalAgents {
        pane: crate::tiling::PaneId,
        session_id: String,
        agent_id: Option<String>,
    },
    /// 会话/窗格生命周期清理：取消并终止外部 ACP Agent 进程组（`/new`、关窗格、切入口、删会话）。
    CancelExternalAgents {
        pane: Option<crate::tiling::PaneId>,
        session_id: String,
        agent_id: Option<String>,
    },
    /// 窗格/标签/工作区关闭后，统一释放后台任务、子代理树、用户命令与内存缓存。
    ReleasePanes(Vec<ReleasedPane>),
    /// 工作区关闭后，按当前仍打开的项目根列表回收孤立 MCP 子进程。
    ReconcileMcpRoots { active_roots: Vec<PathBuf> },
    /// 模型选择器：切换指定外部实例的 ACP 会话模型（`session/set_config_option`）。
    SetExternalAgentModel {
        pane: crate::tiling::PaneId,
        session_id: String,
        agent_id: String,
        model: String,
    },
    /// 模型选择器：更新并持久化指定外部 provider 在 lx 侧的默认模型（`config/hybrid.json`）。
    SetExternalDefaultModel {
        pane: crate::tiling::PaneId,
        provider: String,
        model: String,
    },
    /// 父轮次结束后尝试把未投递报告合并成自动轮；用户输入优先。
    DrainSubagentReports { pane: crate::tiling::PaneId },
    /// 用户按下 `Ctrl+B`：将指定 lx 窗格内正在前台等待的 Agent `exec_command` 移至后台（不杀进程）。
    BackgroundRunningShell { pane: crate::tiling::PaneId },
    /// Daemon 模式下把流中用户 steer 经 `POST /api/sessions/:id/steer` 转发给共享 Daemon。
    SubmitDaemonSteer {
        pane: crate::tiling::PaneId,
        session_id: String,
        steer_id: String,
        text: String,
    },
    /// Daemon 模式下 `Esc` 撤回已提交的 steer（`DELETE /api/sessions/:id/steer/:steer_id`）。
    CancelDaemonSteer {
        pane: crate::tiling::PaneId,
        session_id: String,
        steer_id: String,
        recalled_text: String,
    },
    /// Agents 面板 `/report`：对空闲子 agent 做一次独立总结（不落消息），正文填入主输入框。
    SendSubagentReport {
        pane: crate::tiling::PaneId,
        session_id: String,
        agent_id: String,
        note: String,
    },
    /// 在 `Agents` 面板向指定子 agent 直接发送内联追问（若已结束则自动先 `resume` 再触发新轮次）。
    SendSubagentUserInput {
        pane: crate::tiling::PaneId,
        session_id: String,
        agent_id: String,
        text: String,
        /// true 时本轮完成后向主 agent 投递报告；false 为人类私聊。
        notify_parent: bool,
    },
    /// 向正在运行的子 agent 注入轮内 steer（下一步采样前生效，不新起一轮）。
    SteerSubagent {
        pane: crate::tiling::PaneId,
        agent_id: String,
        text: String,
        /// 目标轮次已结束时回退为普通追问；沿用当前面板模式。
        notify_parent: bool,
    },
    /// 加载单个会话及有序消息（显式恢复或后台静默对账）。
    LoadChatSession {
        pane: crate::tiling::PaneId,
        session_id: String,
        intent: LoadChatIntent,
    },
    /// 仅按会话 ID 从本地 DB 读取会话族按来源拆分的费用快照并刷新所有已绑定窗格（不重载聊天历史）。
    RefreshSessionCost { session_id: String },
    /// 从当前会话的指定用户消息之前分叉出新会话并切换过去。
    ///
    /// `before = None` 表示 `Full session`（复制全部已结算消息、不回填输入框）；
    /// `Some` 为边界消息 id（该消息不复制，正文回填到输入框）。
    ForkChatSession {
        pane: crate::tiling::PaneId,
        workspace: PathBuf,
        session_id: String,
        before: Option<String>,
    },
    /// 重命名会话。
    RenameChatSession {
        workspace: PathBuf,
        session_id: String,
        title: String,
    },
    /// 删除会话（先取消在途、等最终写入，再事务级级联删除）。
    DeleteChatSession {
        workspace: PathBuf,
        session_id: String,
    },
    /// 更新已保存会话的当前模型选择三列，并在会话已有消息时记录切换时间线。
    SetChatSessionModel {
        workspace: PathBuf,
        session_id: String,
        model: crate::db::chat::ModelSnapshot,
        commit: Option<crate::db::chat::ModelSwitchCommit>,
    },
    /// 写回 `config/ai.json` 的模型偏好（`defaultModel` / `recentModels` / `favoriteModels`；
    /// `None` 表示保持磁盘现值）。
    SaveModelChoice {
        default_model: Option<crate::config::ai::ModelSelection>,
        recent: Option<Vec<crate::config::ai::ModelSelection>>,
        favorites: Option<Vec<crate::config::ai::ModelSelection>>,
    },
    // ===== `/connect` 快捷连接 =====
    /// 保存预设供应商的 API Key 或 OAuth 凭证到 `connect.json`。
    SavePresetConnection {
        pane: crate::tiling::PaneId,
        provider_id: String,
        api_key: Option<String>,
        oauth: Option<crate::config::ai::connect::OAuthCredential>,
        form_answers: std::collections::BTreeMap<String, String>,
    },
    /// 从 `connect.json` 移除预设供应商记录（断开连接）。
    DisconnectPreset {
        pane: crate::tiling::PaneId,
        provider_id: String,
    },
    /// 启动预设供应商的 OAuth 授权流。
    StartPresetOAuth {
        pane: crate::tiling::PaneId,
        provider_id: String,
        method_id: String,
        form_answers: std::collections::BTreeMap<String, String>,
    },
    /// 取消进行中的 OAuth 授权流。
    CancelPresetOAuth { attempt_id: String },
    /// 手动提交 OAuth 授权码（仅授权码模式）。
    SubmitPresetOAuthCode { attempt_id: String, code: String },
    /// 启动独立的后台只读代码评审子代理（`/review`）。
    LaunchReview {
        pane: crate::tiling::PaneId,
        target: crate::chat::agent::ReviewTarget,
    },
    /// 刷新云端模型目录与已连接供应商的实时模型列表。
    ///
    /// `pane` 为 None 时是启动静默同步（不弹 Toast）；指定供应商时只刷新该供应商。
    RefreshModelsCatalog {
        pane: Option<crate::tiling::PaneId>,
        provider_id: Option<String>,
    },
    /// 打开浏览器（OAuth 授权链接）。
    OpenBrowser { url: String },
    // ===== `/mcp` 窗格级 MCP 管理 =====
    /// 刷新指定窗格所属工作区的 MCP 目录快照并同步已打开的 `/mcp` 面板。
    RefreshMcpCatalog { pane: crate::tiling::PaneId },
    /// 重启指定窗格所属工作区下的单个 MCP server 连接。
    RestartMcpServer {
        pane: crate::tiling::PaneId,
        server: String,
    },
    /// 持久化一条已发送/保留的 prompt 到全局历史表（仅相邻去重、裁剪到上限）。
    ///
    /// 内存历史已同步更新；本效应只负责落库，失败仅记录日志，不影响当前聊天。
    RecordPromptHistory {
        entry: crate::app::state::PromptHistoryEntry,
    },
    /// 读取最新轮次的文件快照可用性（只读，事件层同步执行）。
    PrepareRewind {
        pane: crate::tiling::PaneId,
        session_id: String,
        user_message_id: String,
    },
    /// 执行一次最新轮次撤销（唯一 operation id；事件层后台执行）。
    ExecuteRewind(RewindRequest),
    /// 详情 composer 的 `/rewind` 预检（只读，事件层同步执行）。
    PrepareDetailRewind {
        pane: crate::tiling::PaneId,
        target: crate::app::state::DetailTarget,
        input_at_open: String,
    },
    /// 详情 composer 的 `/rewind` 执行（与主 `/rewind` 共用 `execute_rewind`）。
    ExecuteDetailRewind(DetailRewindRequest),
    /// 详情会话（子 agent / BTW）的手动压缩。
    CompactDetail {
        pane: crate::tiling::PaneId,
        target: crate::app::state::DetailTarget,
    },
    /// 执行一次上下文压缩：独立摘要请求 → 事务写检查点 → 重载视图。
    ///
    /// 事件层负责整条链路（网络请求不经过持久化泵），成功/失败都回投
    /// `AppEvent::CompactFinished`。
    ExecuteCompact(CompactRequest),
    /// 撤销一次 compact 检查点（只切状态与指针，不触碰文件）。
    RevertCompact(CompactRevertRequest),
    /// 撤销一次模型切换（会话模型回滚 + 删除时间线条目）。
    RevertModelSwitch(ModelSwitchRevertRequest),
    /// 删除一条消息 recap（只删回顾，不动消息与文件）。
    DeleteRecap(RecapDeleteRequest),
    /// 聚合当前会话树用量并生成/刷新内联 `/usage` 卡片。
    RequestUsageSnapshot(UsageSnapshotRequest),
    /// 删除一条 `/usage` 卡片（只删卡片，不动消息与文件）。
    DeleteUsageCard(UsageDeleteRequest),
    /// 删除一条 `You run command` 记录（只删命令记录，不回滚文件）。
    DeleteUserShell(UserShellDeleteRequest),
    /// 后台生成新对话标题（首轮提交后并行触发，不阻塞主对话流）。
    GenerateSessionTitle {
        workspace: PathBuf,
        session_id: String,
        /// 首轮入库时的初始兜底标题：回写前核对，若已被用户手动改名则放弃覆盖。
        initial_title: String,
        prompt: String,
        model: crate::app::state::FrozenModel,
    },
    /// 后台生成会话回顾（自动失焦触发或手动 `/recap`）。
    GenerateRecap {
        pane: crate::tiling::PaneId,
        workspace: PathBuf,
        session_id: String,
        /// 挂接的最后一条 assistant 消息 id。
        message_id: String,
        /// 请求代次；迟到回执按它丢弃。
        generation: u64,
        manual: bool,
        end_turn: i64,
        end_sequence: i64,
        prompt: String,
        model: crate::app::state::FrozenModel,
        model_label: String,
    },
    /// 后台生成 Prompt 模板块（`&&&` / `+++`）标题。
    GeneratePromptBlockTitle {
        request_id: u64,
        workspace_index: usize,
        editing: crate::app::prompt::PromptEditing,
        page_id: crate::app::prompt::PromptPageId,
        block_start_line: usize,
        original_title: Option<String>,
        prompt: String,
        model: crate::app::state::FrozenModel,
    },
    /// 切换或设置本地会话的收藏状态（经 Daemon 写库并 SSE 广播，Daemon 未就绪时回落本地 DB）。
    ToggleChatSessionFavorite {
        pane: crate::tiling::PaneId,
        session_id: String,
        target: Option<bool>,
    },
    /// 向 Daemon 请求指定会话的实时在途快照（用于 `/resume` 切入运行中会话或 SSE 重连水合）。
    RequestDaemonSessionSnapshot {
        pane: Option<crate::tiling::PaneId>,
        session_id: String,
    },
    /// 提交一条本地命令：事件层先落库预登记，成功后才 spawn。
    ///
    /// 不占用模型 `RequestState`；`workspace` 是会话 DB 键，`cwd` 是冻结的执行目录。
    BeginUserShell {
        pane: crate::tiling::PaneId,
        generation: u64,
        workspace: PathBuf,
        cwd: PathBuf,
        session_id: Option<String>,
        /// 去模式前缀后的原始脚本（未 trim，保留换行/引号）。
        command: String,
        /// 实际使用的登录 shell。
        shell: String,
        /// 提交时的输入修订号：只有仍匹配才允许清空草稿。
        draft_revision: u64,
    },
    /// 停止该窗格当前在途/运行中的本地命令。
    ///
    /// `scope = All` 保留旧双 Esc 语义（同时清空普通聊天排队项）；
    /// `ShellsOnly` 只清 shell 相关项，停止面板使用。
    CancelUserShells {
        pane: crate::tiling::PaneId,
        scope: UserShellStopScope,
    },
    // ===== todo（多作用域日程列表）=====
    /// 写入一条（UPSERT：不存在则按 `position` 插入并顺移，存在则只改文本/状态）。
    SaveTodo { record: crate::db::todo::TodoRecord },
    /// 删除一条 todo。
    DeleteTodo { id: String },
    /// 恢复一批被删 todo（撤销）。
    RestoreTodos {
        records: Vec<crate::db::todo::TodoRecord>,
    },
    /// 按指定 ID 顺序重排某作用域与日期下的 todo（`[sort]`）。
    ReorderTodos {
        workspace_key: String,
        entry_date: String,
        ordered_ids: Vec<String>,
    },
    /// 将指定作用域下的历史未完成 todo 顺延移动到目标日期。
    RolloverTodos {
        workspace_key: String,
        ids: Vec<String>,
        target_date: String,
    },
    /// 单事务同步指定作用域与日期下全部 todo 的顺序、聚合组归属、状态与优先级。
    SyncDateTodos {
        workspace_key: String,
        entry_date: String,
        records: Vec<crate::db::todo::TodoRecord>,
    },
    /// 将一条或一组 todo 跨作用域移动到目标作用域（保留原日期，追加到目标日期末尾）。
    MoveTodosToScope {
        ids: Vec<String>,
        target_workspace_key: String,
        detach_group: bool,
    },
    /// 清空指定作用域下全部已完成（`done`）todo。
    ClearScopeCompleted { workspace_key: String },
    /// 清空指定作用域下全部 todo。
    ClearScopeAll { workspace_key: String },
    /// 将指定工作区作用域下的全部 todo 按原日期追加移入 Global。
    MoveAllScopeTodosToGlobal { source_workspace_key: String },
    // ===== 工作区历史列表 =====
    /// 记录工作区显式创建/打开并刷新历史列表（若数据库已有自定义名称则同步回活跃工作区）。
    RecordWorkspace { path: PathBuf, name: String },
    /// 持久化工作区重命名并刷新历史列表。
    RenameWorkspace { path: PathBuf, name: String },
    /// 删除路径已失效的工作区历史记录（级联清理关联数据）并刷新历史列表。
    DeleteWorkspaceHistory { path: PathBuf },
    /// 查询待删工作区路径集合下的会话/提示词/待办统计，用于填充删除确认弹窗。
    LoadWorkspaceDeletePreview { paths: Vec<PathBuf> },
    /// 持久化工作区全局展示顺序（活跃列表与历史列表共用；含尚未入库的 worktree）。
    SaveWorkspaceOrder { entries: Vec<(PathBuf, String)> },
    /// 从数据库重新加载工作区历史列表。
    LoadWorkspaceHistory,
    /// 保存指定工作区的完整标签、窗格与 Agent 记录快照（如关闭工作区前抢救落盘）。
    SaveWorkspaceLayoutSnapshot {
        path: PathBuf,
        layout: crate::db::workspace_layout::PersistedWorkspaceLayout,
    },
    /// 新开工作区后从数据库恢复该路径上次保存的标签、窗格与 Agent 记录（不主动读消息）。
    RestoreWorkspaceLayout { path: PathBuf },
    /// 在指定路径对应工作区追加一个终端标签（排在 `RestoreWorkspaceLayout` 之后执行，避免打断恢复）。
    CreateTerminalInWorkspace { path: PathBuf },
    /// 杀掉并重建指定终端窗格的底层 PTY 进程（用于侧栏 Agent 右键重启）。
    RestartPanePty { pane: crate::tiling::PaneId },
    /// 在指定终端窗格内后台连接配置好的远程 SSH 主机；成功后再替换本地 PTY。
    ConnectRemoteHost {
        pane: crate::tiling::PaneId,
        host_id: String,
    },
    /// 断开（或取消在途）指定窗格的远程 SSH 连接并恢复本地 shell。
    DisconnectRemoteHost { pane: crate::tiling::PaneId },
    /// 异步列举指定窗格 Agent 在对应工作区的本地历史会话列表（供 `Bind session` 弹窗使用）。
    ListAgentSessions {
        request_id: u64,
        workspace: usize,
        pane: crate::tiling::PaneId,
        kind: crate::detect::AgentKind,
        cwd: PathBuf,
    },
    /// 旁路问答（`/btw`）：加载 QA 列表/线程、提交问题与停止在途回答。
    Btw(BtwEffect),
    // ===== OpenClaw / Automation =====
    /// 向 OpenClaw Gateway 发送对话消息（含多模态附件与 Steer/Interrupt queueMode）。
    OpenClawSend {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        session_key: String,
        agent_id: String,
        message: String,
        attachment_paths: Vec<PathBuf>,
        queue_mode: Option<String>,
        idempotency_key: String,
    },
    /// 在 OpenClaw Gateway 创建新会话（`/new` 或空白页首轮发送前）。
    OpenClawCreateSession {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        agent_id: String,
        /// 创建尝试序号：仅匹配窗格最新 `pending_create_attempt_id` 的回执才生效。
        attempt_id: u64,
    },
    /// 中止 OpenClaw 会话当前运行（`/stop` 或切换入口/Agent）。
    OpenClawAbort {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        session_key: String,
        run_id: Option<String>,
    },
    /// 拉取 OpenClaw 会话列表（`/resume`）。
    OpenClawListSessions {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        agent_id: Option<String>,
    },
    /// 拉取 OpenClaw 会话历史（含 `inFlightRun` 恢复）。
    ///
    /// `silent = true` 时仅后台回填 Gateway `entry_id` 与用量元数据，不闪烁 loading 态也不重置消息视图。
    OpenClawLoadHistory {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        session_key: String,
        agent_id: Option<String>,
        silent: bool,
        fallback_new_session_on_missing: bool,
    },
    /// 修补 OpenClaw 会话元数据（重命名 `label` 或切换 `model`）。
    OpenClawPatchSession {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        session_key: String,
        label: Option<String>,
        model: Option<String>,
    },
    /// 删除 OpenClaw 非主会话。
    OpenClawDeleteSession {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        session_key: String,
    },
    /// 原地重置 OpenClaw 会话（`/reset`）。
    OpenClawResetSession {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        session_key: String,
        agent_id: Option<String>,
    },
    /// 压缩 OpenClaw 会话上下文（`/compact`）。
    OpenClawCompactSession {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        session_key: String,
    },
    /// 回退 OpenClaw 会话到指定节点（`/rewind`）并将消息原文回填输入框。
    OpenClawRewindSession {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        session_key: String,
        agent_id: Option<String>,
        entry_id: String,
        refill_text: String,
    },
    /// 从 OpenClaw 会话分叉出新会话（`/fork`）。
    OpenClawForkSession {
        gateway_id: String,
        pane: crate::tiling::PaneId,
        session_key: String,
        agent_id: Option<String>,
        entry_id: Option<String>,
        refill_text: Option<String>,
    },
    /// 刷新指定 Agent 的 OpenClaw `@` 引用目录（Skills 与 MCP 服务）。
    OpenClawRefreshMentionCatalog {
        gateway_id: String,
        agent_id: Option<String>,
    },
    /// 刷新全局后台任务与 Cron 定时列表。
    OpenClawRefreshTasksAndCron { gateway_id: String },
    /// 加载指定 Cron 任务的近期执行历史（`cron.runs`）。
    OpenClawLoadCronRuns { gateway_id: String, job_id: String },
    /// 取消运行中的 OpenClaw 后台任务。
    OpenClawCancelTask { gateway_id: String, task_id: String },
    /// 重试失败的 OpenClaw 后台任务。
    OpenClawRetryTask { gateway_id: String, task_id: String },
    /// 清除已完成/失败的 OpenClaw 后台任务记录。
    OpenClawDismissTask { gateway_id: String, task_id: String },
    /// 立即触发一次 Cron 任务。
    OpenClawRunCronNow { gateway_id: String, job_id: String },
    /// 启用或暂停 Cron 任务。
    OpenClawToggleCron {
        gateway_id: String,
        job_id: String,
        enabled: bool,
    },
    /// 删除 Cron 任务。
    OpenClawRemoveCron { gateway_id: String, job_id: String },
    /// 回投 OpenClaw 工具执行审批裁决（`exec.approval.resolve`）。
    OpenClawResolveApproval {
        gateway_id: String,
        id: String,
        decision: String,
    },
    /// 回投 OpenClaw 交互提问答案（`question.resolve`）。
    OpenClawResolveQuestion {
        gateway_id: String,
        id: String,
        answers: serde_json::Value,
    },
    /// 从本机 `~/.openclaw/openclaw.json` 自动探测并热重载连接。
    OpenClawAutoDetect {
        gateway_id: String,
        pane: crate::tiling::PaneId,
    },
    // ===== 运行时 Hook 管理 =====
    /// 刷新指定窗格工作区的 Hook 目录快照并同步 `/hooks` 面板与审查计数。
    RefreshHooksCatalog { pane: crate::tiling::PaneId },
    /// 切换单条 Hook 的启用/禁用并原子写盘 `hooks_state.json`。
    ToggleHookEnabled {
        pane: crate::tiling::PaneId,
        key: String,
        enabled: bool,
    },
    /// 批准或撤销单条仓库 Hook 的哈希信任并原子写盘 `hooks_state.json`。
    SetHookTrust {
        pane: crate::tiling::PaneId,
        key: String,
        trusted_hash: Option<String>,
    },
    /// 批量批准某仓库下当前待审查的全部 `.lx/hooks.json` 条目。
    TrustAllRepoHooks {
        pane: crate::tiling::PaneId,
        items: Vec<(String, String)>,
    },
    /// Web 设置页修改 Hook 配置/状态后触发全量仓库 Hook 热重载。
    ReloadAllHooks,
    /// 触发 OpenClaw WS 立即重连。
    OpenClawReconnect { gateway_id: String },
    /// 持久化 Gateway 颁发的 `device_token` 回对应主机配置。
    PersistOpenClawDeviceToken {
        gateway_id: String,
        device_token: String,
    },
    /// 在浏览器打开设置页 `OpenClaw` 标签（`#/settings?tab=openclaw`）。
    OpenOpenClawSettings,
    /// 应用失焦时发送 OS 原生桌面通知。
    SendDesktopNotification { title: String, body: String },
    // ===== `/move` 会话迁移与外层工作区联动 =====
    /// 后台加载 `/move` 双 Tab 候选（`Switched` + `Workspaces`）。
    LoadMoveCandidates { pane: crate::tiling::PaneId },
    /// 校验目标目录存在性与工作区信任状态；未信任挂起 `Overlay::TrustWorkspace`，已信任直接提交。
    PrepareMoveSessionWorkspace {
        pane: crate::tiling::PaneId,
        session_id: String,
        target_path: PathBuf,
        repo_key: PathBuf,
    },
    /// 提交会话迁移（DB 原子更新、Daemon `LiveState` 同步、内存态/清单刷新与 OSC 发送）。
    CommitMoveSessionWorkspace {
        pane: crate::tiling::PaneId,
        session_id: String,
        target_path: PathBuf,
        repo_key: PathBuf,
    },
    /// 外层 `lx-tui` 收到 `OSC 777;lx-open-workspace` 后在左侧后台打开目标工作区（不切激活工作区与焦点）。
    OpenWorkspaceInBackground { path: PathBuf },
}

// AI Web 效应唯一分类方法 `Effect::is_ai_web(&self, state)` 紧邻会话定义，位于 `src/app/state/lx/web.rs`。
impl Effect {
    /// 是否属于 OpenClaw / Automation 网络与通知效应（由事件层分流执行，绝不入 SQLite 泵）。
    pub fn is_openclaw(&self) -> bool {
        matches!(
            self,
            Self::OpenClawSend { .. }
                | Self::OpenClawCreateSession { .. }
                | Self::OpenClawAbort { .. }
                | Self::OpenClawListSessions { .. }
                | Self::OpenClawLoadHistory { .. }
                | Self::OpenClawPatchSession { .. }
                | Self::OpenClawDeleteSession { .. }
                | Self::OpenClawResetSession { .. }
                | Self::OpenClawCompactSession { .. }
                | Self::OpenClawRewindSession { .. }
                | Self::OpenClawForkSession { .. }
                | Self::OpenClawRefreshMentionCatalog { .. }
                | Self::OpenClawRefreshTasksAndCron { .. }
                | Self::OpenClawLoadCronRuns { .. }
                | Self::OpenClawCancelTask { .. }
                | Self::OpenClawRetryTask { .. }
                | Self::OpenClawDismissTask { .. }
                | Self::OpenClawRunCronNow { .. }
                | Self::OpenClawToggleCron { .. }
                | Self::OpenClawRemoveCron { .. }
                | Self::OpenClawResolveApproval { .. }
                | Self::OpenClawResolveQuestion { .. }
                | Self::OpenClawAutoDetect { .. }
                | Self::OpenClawReconnect { .. }
                | Self::PersistOpenClawDeviceToken { .. }
                | Self::OpenOpenClawSettings
                | Self::SendDesktopNotification { .. }
        )
    }
}

/// 旁路问答的一次受控操作（IO 只由事件层执行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BtwEffect {
    /// 读取当前主会话的正式 QA 列表。
    LoadQaList {
        pane: crate::tiling::PaneId,
        parent_session_id: String,
    },
    /// 读取某个主 QA 的 BTW 线程（不存在时只返回 QA 信息）。
    LoadThread {
        pane: crate::tiling::PaneId,
        parent_session_id: String,
        qa_id: String,
    },
    /// 提交一条旁路问题。
    Submit(Box<BtwSubmission>),
    /// 面板 `/report`：对线程会话做一次独立总结（不落 user/assistant 消息）。
    Report {
        pane: crate::tiling::PaneId,
        parent_session_id: String,
        thread_id: String,
        note: String,
    },
    /// 删除某 QA 的旁路线程（`/new`）：DB 级联清理线程与 child session。
    DeleteThread {
        pane: crate::tiling::PaneId,
        parent_session_id: String,
        qa_id: String,
        thread_id: String,
    },
    /// 停止某线程的活动与排队回答；不影响原 agent 任务。
    Stop {
        pane: crate::tiling::PaneId,
        parent_session_id: String,
        qa_id: String,
        thread_id: Option<String>,
    },
    /// 主会话被删除：停止其全部旁路线程（数据库级联随后清理记录）。
    CancelOwner { parent_session_id: String },
}

/// 提交时冻结的旁路问答请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwSubmission {
    pub pane: crate::tiling::PaneId,
    pub parent_session_id: String,
    pub qa_id: String,
    /// 数据库工作区键（与聊天会话一致）。
    pub workspace: PathBuf,
    /// 工具执行的冻结工作目录。
    pub cwd: PathBuf,
    /// 提交时冻结的 `@` 引用根目录（用于 `mention_root != cwd` 时重定位 `@path`）。
    pub mention_root: Option<PathBuf>,
    pub submit_id: String,
    /// 草稿修订号：ACK 时只有相同修订号才清空输入。
    pub draft_revision: u64,
    pub text: String,
    /// 本次显式选择回答者；空表示沿用线程回答者集合。
    pub targets: Vec<BtwTargetChoice>,
    /// 默认助手冻结模型。
    pub default_model: crate::db::chat::ModelSnapshot,
    /// 默认助手的思考参数（来自模型 variants）。
    pub default_variant_params: Option<serde_json::Value>,
    pub idle_timeout_ms: u64,
}

/// 用户显式选择的回答者实例（稳定 ID；不因昵称改名而漂移）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwTargetChoice {
    pub agent_id: String,
    pub display_nickname: String,
    pub role_name: String,
    pub source_child_session_id: String,
}
