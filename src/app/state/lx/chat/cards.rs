//! lx 聊天历史可点击卡片的目标标识、折叠分区与本地命令槽位常量。

/// 可点击折叠/展开的聊天历史块。
///
/// 既回答「按下这里点的是哪一块」（松开时切换折叠），也回答「鼠标现在悬在哪一块」
/// （折叠内容提亮 / 思考块恢复品红）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardTarget {
    /// 工具卡片（按稳定 ID 定位，与展开状态同一口径）。
    Tool {
        message_id: String,
        call_id: String,
        section: CardSection,
    },
    /// 工具卡片结果续页（点击 `… N more lines` 仅追加下一批，绝不关闭卡片）。
    ToolMore {
        message_id: String,
        call_id: String,
        section: CardSection,
        expected_shown: usize,
    },
    /// 思考块（按时间线步骤下标定位，与 [`super::LxChat::reasoning_expanded`] 同口径）。
    Thinking {
        message_index: usize,
        step_index: usize,
    },
    /// 本地命令卡片（按稳定消息 ID 定位；折叠状态存 detail_expanded 的 `shell` 槽）。
    Shell {
        message_id: String,
        section: CardSection,
    },
    /// compact 检查点条目（按检查点 ID 定位；默认折叠）。
    Compact { checkpoint_id: String },
    /// 模型切换提示条目（按切换记录 ID 定位；默认折叠）。
    ModelSwitch { switch_id: String },
    /// 沙箱权限切换提示条目（按切换记录 ID 定位；默认折叠）。
    PermissionSwitch { switch_id: String },
    /// 工作目录切换提示条目（按切换记录 ID 定位；默认折叠）。
    CwdSwitch { switch_id: String },
    /// 运行时 Hook 事件卡片（按持久化 ID 定位；默认折叠前 1 行）。
    HookEvent { event_id: String },
    /// 工具卡片标题行挂载 Hook 徽标（独立切换工具底部 Hook 子树展开/折叠）。
    ToolHooks { call_id: String },
    /// 消息末尾的预览图片附件文件名（点击在系统文件管理器中定位该文件）。
    Attachment { path: String },
    /// 助手生成图片右侧的原图下载按钮（点击下载原图到配置目录，已下载则定位原图）。
    DownloadOriginalImage { attachment_id: String },
    /// 消息尾部 recap 系统事件卡（按消息 ID 定位）。
    Recap { message_id: String },
    /// 消息尾部 `/usage` 系统事件卡（按消息 ID 定位）。
    Usage { message_id: String },
    /// 用户消息上方的提示词注入汇总卡（按用户消息 ID 定位；默认折叠）。
    ContextInjection { message_id: String },
    /// Plan 批准切 Build 的系统注入卡片（按消息 ID 定位；默认折叠注入提示词）。
    BuildApproved { message_id: String },
    /// 子 agent 汇报块（按消息 ID + agent ID 定位；槽位 `report:<agent_id>`）。
    Report {
        message_id: String,
        agent_id: String,
        /// 点击的是 `… N more lines`：追加固定一批正文；false 时折叠整块。
        more: bool,
    },
    /// 子 agent 卡片里的 agent 链接：打开 Agents 面板并定位。
    OpenAgent { agent_id: String },
    /// 外部 ACP Agent 卡片里的链接：打开 External 面板并定位。
    OpenExternalAgent { agent_id: String },
    /// 用户消息正文折叠/展开（按稳定消息 ID 定位）。
    UserMessage { message_id: String },
    /// 用户消息内的折叠粘贴芯片展开/折叠（按消息 ID + 粘贴块哈希 + 出现序号定位）。
    UserPaste {
        message_id: String,
        paste_id: u64,
        occurrence: usize,
    },
    /// 用户消息正文单击操作热区（无拖动单击后在锚点弹出 `Message Actions` 菜单）。
    UserAction {
        message_id: String,
        anchor: (u16, u16),
    },
    /// Markdown 超链接（`Ctrl + 点击` 在系统默认浏览器中打开该 URL）。
    OpenUrl { url: String },
    /// 工具折叠摘要组头（按消息 ID + 组内首个可折叠工具锚点键定位）。
    ToolSummary {
        message_id: String,
        anchor_call_id: String,
    },
}

/// 卡片内可独立折叠的区域：命令卡片拆分为参数区与输出区，其余卡片只有 [`Self::Body`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardSection {
    /// 卡片主体（文件差异 / 普通工具详情 / 命令参数）。
    Body,
    /// 命令卡片的输出区。
    Output,
}

/// 置顶头点击归属视图（主聊天 / Subagent 详情 / BTW 面板 / External 详情）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickyTargetSurface {
    MainChat,
    TaskAgents,
    TaskBtw,
    TaskExternal,
}

/// 本地命令卡片在 [`super::LxChat::detail_expanded`] 里的槽位（它没有 call_id）。
pub const SHELL_SLOT: &str = "shell";
