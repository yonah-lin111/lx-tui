//! lx 输入框的辅助面板操作：markdown 块命令面板、`@` 提及面板与路径粘贴参照面板。

use crate::app::markdown::{
    BlockPanel, MentionEntry, TrackedSpanKind, at_mention_paste_boundary, block_commands,
    block_insertion, block_trigger,
};
use crate::app::paste::{PasteAction, PasteCandidate, PastePanel};

use super::mention::SubagentRunMentionEntry;
use super::{Lx, LxInputMode, LxMention, LxMentionView, LxPaste};

impl Lx {
    /// 编辑后的收尾：解除提及压制并重算块命令与 `@` 提及面板（二者互斥，提及命中时压制块面板）。
    ///
    /// 同时清除输入框文本选区；按当前文本与根重新评估。
    pub fn refresh_panel(&mut self) {
        self.refresh_panels(true);
    }

    /// 纯光标移动/点击后的收尾：只收敛已打开的提及会话，不解除压制、不新开面板。
    pub fn refresh_panel_moved(&mut self) {
        self.refresh_panels(false);
    }

    /// 面板收尾；`edited` 区分文本编辑与纯移动。
    fn refresh_panels(&mut self, edited: bool) {
        self.text_selection = None;
        self.preview_selection = None;
        self.preview_drag = None;
        // Agents 追问：只保留 `@` 与 `/`，其余编辑浮层全部关闭，避免与子 agent 文本输入抢按键。
        if !self.allow_panels {
            self.panel = None;
            if !self.slash_enabled {
                self.slash = None;
            }
            self.paste = None;
            self.text_paste = None;
            self.refer = None;
            if self.slash.is_some() {
                self.mention.suppress();
            } else if self.mention_minimal {
                let masked = crate::app::paste::mask_pasted_text(&self.input).into_owned();
                if edited {
                    self.mention.unsuppress();
                    self.mention.refresh(&masked, self.cursor);
                } else {
                    self.mention.refresh_if_active(&masked, self.cursor);
                }
            } else {
                self.mention.suppress();
            }
            self.scroll_cursor_into_view();
            return;
        }
        // Shell 正文按原始脚本编辑：不弹 Markdown / 提及 / 斜杠 / 路径参照 / 快捷引用面板。
        if self.input_mode == LxInputMode::Shell {
            self.panel = None;
            self.slash = None;
            self.paste = None;
            self.text_paste = None;
            self.refer = None;
            self.mention.suppress();
            self.scroll_cursor_into_view();
            return;
        }
        // 任意 `/` 面板打开期间输入框全文作为过滤词/候选菜单，压制 `@` 提及、
        // Markdown 块与快捷引用面板，防止输入 `@` 唤醒隐藏面板抢走按键与鼠标。
        if self.slash.is_some() {
            self.panel = None;
            self.refer = None;
            self.mention.suppress();
            self.scroll_cursor_into_view();
            return;
        }
        self.sync_mention_subagent_runs();
        self.sync_mention_external_runs();
        let masked = crate::app::paste::mask_pasted_text(&self.input).into_owned();
        if edited {
            self.mention.unsuppress();
            self.mention.refresh(&masked, self.cursor);
        } else {
            self.mention.refresh_if_active(&masked, self.cursor);
        }
        if self.mention.is_open() || self.mention_visible() {
            self.panel = None;
            self.refer = None;
        } else if self.slash.is_some() || self.paste.is_some() || self.text_paste.is_some() {
            self.refer = None;
        } else {
            self.refresh_refer_panel();
            if self.refer.is_some() {
                self.panel = None;
            } else {
                self.panel = block_trigger(&masked, self.cursor).map(|trigger| {
                    let items = block_commands(trigger.kind);
                    BlockPanel::new(trigger, items, 0)
                });
            }
        }
        self.scroll_cursor_into_view();
    }

    /// 面板高亮项循环移动。
    pub fn panel_move(&mut self, delta: isize) {
        if let Some(panel) = self.panel.as_mut() {
            panel.move_active(delta);
        }
    }

    /// 鼠标悬停设置 Markdown 面板高亮项（不动锚点）；返回是否变化。
    pub fn panel_set_active(&mut self, index: usize) -> bool {
        let Some(panel) = self.panel.as_mut() else {
            return false;
        };
        let before = panel.active();
        panel.set_active(index);
        panel.active() != before
    }

    /// 滚轮滚动 Markdown 面板视口（不动高亮与锚点）；返回是否变化。
    pub fn panel_scroll(&mut self, delta: isize, base: usize) -> bool {
        let Some(panel) = self.panel.as_mut() else {
            return false;
        };
        panel.scroll_viewport(delta, base)
    }

    /// 采纳面板高亮项：替换触发区间并落下光标（收起面板不再重弹）；无面板返回 false。
    pub fn panel_accept(&mut self) -> bool {
        let Some(panel) = self.panel.take() else {
            return false;
        };
        let Some(id) = panel.items().get(panel.active()).copied() else {
            return false;
        };
        let trigger = panel.trigger();
        let insertion = block_insertion(id);
        self.snapshot();
        self.splice_input(trigger.from..trigger.to, &insertion.text);
        self.cursor = trigger.from + insertion.cursor;
        self.refer = None;
        self.mention.suppress();
        self.scroll_cursor_into_view();
        true
    }

    /// 关闭面板。
    pub fn panel_close(&mut self) {
        self.panel = None;
    }

    /// `@` 提及面板状态。
    pub fn mention(&self) -> &LxMention {
        &self.mention
    }

    /// 当前 skill 候选快照；分割窗格时复制给新窗格。
    pub fn mention_skills(&self) -> Vec<crate::skills::SkillEntry> {
        self.mention.skills().to_vec()
    }

    /// 写入 skill 候选；由事件层在 skill 目录扫描完成后调用。
    pub fn set_mention_skills(&mut self, skills: Vec<crate::skills::SkillEntry>) {
        let text = self.input.clone();
        let cursor = self.cursor;
        self.mention.set_skills(skills, &text, cursor);
    }

    /// 当前 MCP server 候选快照；分割窗格时复制给新窗格。
    pub fn mention_mcp_servers(&self) -> Vec<crate::app::prompt::McpMentionEntry> {
        self.mention.mcp_servers().to_vec()
    }

    /// 写入 MCP server 候选；由事件层在 MCP 配置初始化/刷新后调用。
    pub fn set_mention_mcp_servers(&mut self, servers: Vec<crate::app::prompt::McpMentionEntry>) {
        let text = self.input.clone();
        let cursor = self.cursor;
        self.mention.set_mcp_servers(servers, &text, cursor);
    }

    /// 当前 subagent 角色候选快照；分割窗格时复制给新窗格。
    pub fn mention_subagent_roles(&self) -> Vec<crate::config::subagents::ResolvedRoleSpec> {
        self.mention.subagent_roles().to_vec()
    }

    /// 写入 subagent 角色候选；由事件层在角色配置初始化/刷新后调用。
    pub fn set_mention_subagent_roles(
        &mut self,
        roles: Vec<crate::config::subagents::ResolvedRoleSpec>,
    ) {
        let masked = crate::app::paste::mask_pasted_text(&self.input).into_owned();
        self.mention.set_subagent_roles(roles, &masked, self.cursor);
    }

    /// 当前外部 ACP Agent 目录快照；分割窗格时复制给新窗格。
    pub fn mention_external_catalog(&self) -> Vec<crate::chat::hybrid::ExternalAgentCatalogEntry> {
        self.mention.external_catalog().to_vec()
    }

    /// 写入外部 ACP Agent 目录快照；由事件层调用以保持 `app/` 无 IO。
    pub fn set_mention_external_catalog(
        &mut self,
        catalog: Vec<crate::chat::hybrid::ExternalAgentCatalogEntry>,
    ) {
        let masked = crate::app::paste::mask_pasted_text(&self.input).into_owned();
        self.mention
            .set_external_catalog(catalog, &masked, self.cursor);
    }

    /// 切换 `@` 面板是否使用 OpenClaw 隔离目录（`Automation` 入口专用）。
    pub fn set_openclaw_mention_active(&mut self, active: bool) {
        let masked = crate::app::paste::mask_pasted_text(&self.input).into_owned();
        self.mention
            .set_openclaw_active(active, &masked, self.cursor);
    }

    /// 写入 OpenClaw 隔离的 `@` 提及目录（Skills / MCP），不触碰原生槽位。
    pub fn set_openclaw_mention_catalog(
        &mut self,
        skills: Vec<crate::skills::SkillEntry>,
        mcp_servers: Vec<crate::app::prompt::McpMentionEntry>,
    ) {
        let masked = crate::app::paste::mask_pasted_text(&self.input).into_owned();
        self.mention
            .set_openclaw_catalog(skills, mcp_servers, &masked, self.cursor);
    }

    /// 从 `self.agents.runs` 提取当前会话存活（`running` / `idle` / `blocked`）的 subagent，
    /// 同步至 `@` 提及面板；内容变化时自动重算面板。
    pub fn sync_mention_subagent_runs(&mut self) -> bool {
        // Agents 追问与 Automation 不读取原生 subagent 运行实例集合。
        if self.mention_minimal || self.entry == super::LxEntry::Automation {
            return false;
        }
        // 旁路 composer 没有自己的 `agents`，实例列表由主编辑器经
        // `sync_btw_composer_context` 注入；这里若按空列表重算会把注入项清掉。
        if self.mention_runs_external {
            return false;
        }
        let active_runs: Vec<SubagentRunMentionEntry> = self
            .agents
            .filtered_indices(super::task::AgentFilter::Active)
            .into_iter()
            .filter_map(|index| self.agents.runs.get(index))
            .map(|run| SubagentRunMentionEntry {
                agent_id: run.agent_id.clone(),
                nickname: run.nickname.clone(),
                role: run.role.as_str().to_string(),
                status: crate::chat::agent::AgentStatus::parse(&run.status)
                    .map(|status| status.as_str().to_string())
                    .unwrap_or_else(|| run.status.clone()),
                title: run.display_title().to_string(),
            })
            .collect();
        let masked = crate::app::paste::mask_pasted_text(&self.input).into_owned();
        self.mention
            .sync_subagent_runs(active_runs, &masked, self.cursor)
    }

    /// 从 `self.external_agents.runs` 提取当前会话活跃（`running` / `idle`）的外部 Agent，
    /// 同步至 `@` 提及面板；内容变化时自动重算面板。
    pub fn sync_mention_external_runs(&mut self) -> bool {
        if self.mention_minimal || !self.entry.is_hybrid() || self.mention_runs_external {
            return false;
        }
        // 目录条目的模型缓存来自本会话所有运行（含已结束）；候选列表仍只展示活跃实例。
        let runs: Vec<_> = self
            .external_agents
            .runs
            .iter()
            .map(crate::app::state::ExternalAgentRunView::to_mention_entry)
            .collect();
        let masked = crate::app::paste::mask_pasted_text(&self.input).into_owned();
        self.mention.sync_external_runs(runs, &masked, self.cursor)
    }

    /// 同步 `@` 提及扫描根；根变化时作废旧候选并重算面板；返回根是否变化。
    pub fn set_mention_root(&mut self, root: Option<std::path::PathBuf>) -> bool {
        self.mention.set_root(root, &self.input, self.cursor)
    }

    /// 把主编辑器的扫描根、项目根、`@` 候选上下文与**全部** subagent 实例（含已结束）同步给 BTW composer。
    ///
    /// 旁路问卷允许 `@` 已结束实例，因此这里不做 `Active` 过滤；没有活动线程时返回 false。
    pub fn sync_btw_composer_context(
        &mut self,
        root: Option<std::path::PathBuf>,
        project: Option<std::path::PathBuf>,
    ) -> bool {
        let folders = self.mention.referenced_folders().to_vec();
        let skills = self.mention_skills();
        let mcp = self.mention_mcp_servers();
        let disabled_mcp = self.disabled_mcp_servers().clone();
        let roles = self.mention_subagent_roles();
        let Some(composer) = self.btw.active_composer_mut() else {
            return false;
        };
        let root_changed = composer.set_mention_root(root);
        let project_changed = composer.set_project_root(project);
        let folders_changed = composer.sync_referenced_folders(&folders);
        let skills_changed = composer.mention.skills() != skills.as_slice();
        let mcp_changed = composer.mention.mcp_servers() != mcp.as_slice();
        let disabled_changed = composer.mention.disabled_mcp_servers() != &disabled_mcp;
        let roles_changed = composer.mention.subagent_roles() != roles.as_slice();
        let remote_hosts = self.mention.remote_hosts().to_vec();
        let remote_changed = composer.set_mention_remote_hosts(remote_hosts);
        composer.set_mention_skills(skills);
        composer.set_mention_mcp_servers(mcp);
        composer
            .mention
            .set_disabled_mcp_servers(disabled_mcp, &composer.input, composer.cursor);
        if roles_changed {
            composer.set_mention_subagent_roles(roles);
        }
        let runs_changed = self.sync_btw_composer_agents();
        root_changed
            || project_changed
            || folders_changed
            || skills_changed
            || mcp_changed
            || disabled_changed
            || roles_changed
            || remote_changed
            || runs_changed
    }

    /// 只把主编辑器的 subagent 实例集合抄给 BTW composer（`ListSubagents` 回投后调用）。
    pub fn sync_btw_composer_agents(&mut self) -> bool {
        let entries: Vec<super::mention::SubagentRunMentionEntry> = self
            .agents
            .runs
            .iter()
            .map(|run| super::mention::SubagentRunMentionEntry {
                agent_id: run.agent_id.clone(),
                nickname: run.nickname.clone(),
                role: run.role.as_str().to_string(),
                status: crate::chat::agent::AgentStatus::parse(&run.status)
                    .map(|status| status.as_str().to_string())
                    .unwrap_or_else(|| run.status.clone()),
                title: run.display_title().to_string(),
            })
            .collect();
        let Some(composer) = self.btw.active_composer_mut() else {
            return false;
        };
        let masked = crate::app::paste::mask_pasted_text(&composer.input).into_owned();
        composer
            .mention
            .sync_subagent_runs(entries, &masked, composer.cursor)
    }

    /// 把主编辑器的项目根与 `@` 候选数据复制给当前 Agents 追问 composer。
    ///
    /// 进入编辑态与工作区/根刷新后调用；没有正在编辑的 composer 时返回 false。
    pub fn sync_agent_composer_context(&mut self) -> bool {
        let Some(agent_id) = self.agent_edit_id().map(str::to_string) else {
            return false;
        };
        let root = self.mention.root().map(std::path::Path::to_path_buf);
        let project = self.chat.project_root.clone();
        let folders = self.mention.referenced_folders().to_vec();
        let skills = self.mention_skills();
        let mcp = self.mention_mcp_servers();
        let remote_hosts = self.mention_remote_hosts();
        let disabled_mcp = self.disabled_mcp_servers().clone();
        let Some(composer) = self.agents.composer_mut(&agent_id) else {
            return false;
        };
        let composer = composer.editor_mut();
        let root_changed = composer.set_mention_root(root);
        let project_changed = composer.set_project_root(project);
        let folders_changed = composer.sync_referenced_folders(&folders);
        let remote_changed = composer.set_mention_remote_hosts(remote_hosts);
        composer.set_mention_skills(skills);
        composer.set_mention_mcp_servers(mcp);
        composer
            .mention
            .set_disabled_mcp_servers(disabled_mcp, &composer.input, composer.cursor);
        root_changed || project_changed || folders_changed || remote_changed
    }

    /// 同步当前项目根目录（主会话与子 agent 详情区共用），将工具卡片内的当前项目路径收短为相对路径。
    pub fn set_project_root(&mut self, root: Option<std::path::PathBuf>) -> bool {
        let mut changed = self.chat.set_project_root(root.clone());
        for run in &mut self.agents.runs {
            if run.chat.set_project_root(root.clone()) {
                run.rows_dirty = true;
                changed = true;
            }
        }
        changed
    }

    /// 需要新扫描时返回（代号，扫描根）；仅事件层调用。
    pub fn take_mention_scan_request(&mut self) -> Option<(u64, std::path::PathBuf)> {
        self.mention.take_scan_request()
    }

    /// 扫描结果因归属切换被丢弃时清掉在途标记；仅事件层调用。
    pub fn abandon_mention_scan(&mut self, generation: u64, root: &std::path::Path) {
        self.mention.abandon_scan(generation, root);
    }

    /// 写入扫描结果；代号或根过期时丢弃；返回是否采纳。
    pub fn apply_mention_entries(
        &mut self,
        generation: u64,
        root: &std::path::Path,
        entries: Vec<MentionEntry>,
    ) -> bool {
        let accepted =
            self.mention
                .apply_entries(generation, root, entries, &self.input, self.cursor);
        if accepted && self.mention.is_open() {
            self.panel = None;
        }
        accepted
    }

    /// 提及面板高亮循环移动；返回是否消费。
    pub fn mention_move(&mut self, delta: isize) -> bool {
        self.mention.move_active(delta)
    }

    /// 提及面板悬停高亮；返回是否变化。
    pub fn mention_set_active(&mut self, index: usize) -> bool {
        self.mention.set_active(index)
    }

    /// 滚轮滚动提及面板视口；返回是否移动。
    pub fn mention_scroll(&mut self, delta: isize, base: usize) -> bool {
        self.mention.scroll_viewport(delta, base)
    }

    /// 确认高亮提及条目：替换触发区间、落下光标并结束面板；返回是否消费。
    ///
    /// 在 `AI Web` 模式下不允许发送文件夹，确认目录条目时自动转为进入该目录挑选文件。
    pub fn mention_confirm(&mut self) -> bool {
        if self.mention.external_models_open() {
            let Some((range, insertion, switch)) =
                self.mention.confirm_external_model(self.input.len())
            else {
                return true;
            };
            self.snapshot();
            self.splice_input(range.clone(), &insertion);
            self.cursor = range.start + insertion.len();
            self.spans
                .register_inserted_mention(range.start, &insertion, &self.input);
            self.pending_external_model = switch;
            self.panel = None;
            self.scroll_cursor_into_view();
            return true;
        }
        if self.entry == super::LxEntry::AiWeb && self.mention.active_is_directory() {
            return self.mention_enter_folder();
        }
        if let Some(hint) = self.mention.selected_unavailable_external_hint() {
            self.toast = Some(crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Warning,
                hint,
                None,
                std::time::Instant::now(),
            ));
            return false;
        }
        let plain = self.mention_minimal;
        let opened_models = !self.mention.external_models_open();
        let Some((range, insertion)) = self.mention.confirm(self.input.len(), plain) else {
            return opened_models && self.mention.external_models_open();
        };
        self.snapshot();
        self.splice_input(range.clone(), &insertion);
        self.cursor = range.start + insertion.len();
        self.spans
            .register_inserted_mention(range.start, &insertion, &self.input);
        self.panel = None;
        self.scroll_cursor_into_view();
        true
    }

    /// 进入高亮目录：写回 `@目录/`（一步可撤销），保持面板并按新范围过滤；返回是否消费。
    pub fn mention_enter_folder(&mut self) -> bool {
        let Some((range, insertion)) = self.mention.enter_folder(self.input.len()) else {
            return false;
        };
        self.snapshot();
        self.splice_input(range.clone(), &insertion);
        self.cursor = range.start + insertion.len();
        self.mention.refresh(&self.input, self.cursor);
        self.panel = None;
        self.scroll_cursor_into_view();
        true
    }

    /// 关闭提及面板且保留 `@` 文本并压制重开；返回是否消费。
    pub fn mention_escape(&mut self) -> bool {
        self.mention.escape()
    }

    /// 提及面板是否可交互（有候选）。
    pub fn mention_open(&self) -> bool {
        self.mention.is_open()
    }

    /// 提及面板当前是否可见（含扫描中/无匹配状态行）；决定 Shift+Enter 是否吞键。
    pub fn mention_visible(&self) -> bool {
        self.mention.view(&self.input, self.cursor) != LxMentionView::Hidden
    }

    /// 提及面板当前活跃 Tab。
    /// `@` External 二级模型面板：追加过滤字符；返回是否消费。
    pub fn mention_model_insert_char(&mut self, ch: char) -> bool {
        self.mention.external_model_insert_char(ch)
    }

    /// `@` External Tab 按 `Shift+Enter` 主动打开二级模型面板（未安装条目弹告警）。
    pub fn mention_open_external_models(&mut self) -> bool {
        if self.mention.external_models_open() {
            return true;
        }
        if let Some(hint) = self.mention.selected_unavailable_external_hint() {
            self.toast = Some(crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Warning,
                hint,
                None,
                std::time::Instant::now(),
            ));
            return false;
        }
        self.mention.open_external_models()
    }

    /// `@` External 二级模型面板：删除过滤词末尾字符；返回是否消费。
    pub fn mention_model_backspace(&mut self) -> bool {
        self.mention.external_model_backspace()
    }

    /// `@` External 二级模型面板：删除光标后字符；返回是否消费。
    pub fn mention_model_delete(&mut self) -> bool {
        self.mention.external_model_delete()
    }

    /// `@` External 二级模型面板：清空过滤词（`Ctrl+U`）；返回是否消费。
    pub fn mention_model_clear_filter(&mut self) -> bool {
        self.mention.external_model_clear_filter()
    }

    /// `@` External 二级模型面板：向前删词（`Ctrl+W`）；返回是否消费。
    pub fn mention_model_delete_word_backward(&mut self) -> bool {
        self.mention.external_model_delete_word_backward()
    }

    /// `@` External 二级模型面板：直接编辑过滤输入框（光标移动/删除等）。
    pub fn mention_model_edit_filter(
        &mut self,
        f: impl FnOnce(&mut crate::app::overlay::TextInput),
    ) -> bool {
        self.mention.external_model_edit_filter(f)
    }

    pub fn mention_tab(&self) -> crate::app::prompt::MentionTab {
        self.mention.tab()
    }

    /// `@` 面板可用 Tab 集合：AI Web 仅 Files；Automation 4 项（无 Remote）；Agents 追问 5 项；Native 6 项；Hybrid 7 项。
    pub fn mention_tabs(&self) -> &'static [crate::app::prompt::MentionTab] {
        use crate::app::prompt::MentionTab;
        if self.entry == super::LxEntry::AiWeb {
            &[MentionTab::Files]
        } else if self.entry == super::LxEntry::Automation {
            &MentionTab::OPENCLAW_ALL
        } else if self.mention_minimal {
            &MentionTab::PROMPT_ALL
        } else if self.entry.is_hybrid() {
            &MentionTab::HYBRID_ALL
        } else {
            &MentionTab::ALL
        }
    }

    /// 提及面板切换 Tab：在可用集合内循环；面板不可见返回 false。
    pub fn mention_switch_tab(&mut self, delta: isize) -> bool {
        self.sync_mention_subagent_runs();
        self.sync_mention_external_runs();
        let tabs = self.mention_tabs();
        self.mention
            .switch_tab(delta, &self.input, self.cursor, tabs)
    }

    /// 提及面板直接设置 Tab；不在可用集合内返回 false。
    pub fn mention_set_tab(&mut self, tab: crate::app::prompt::MentionTab) -> bool {
        self.sync_mention_subagent_runs();
        self.sync_mention_external_runs();
        let tabs = self.mention_tabs();
        self.mention.set_tab(tab, &self.input, self.cursor, tabs)
    }

    /// 无视可见性守卫，强制将提及面板 Tab 归位。
    pub fn mention_force_tab(&mut self, tab: crate::app::prompt::MentionTab) {
        self.sync_mention_subagent_runs();
        self.sync_mention_external_runs();
        self.mention.force_tab(tab);
    }

    /// 同步引用文件夹快照；内容变化时返回 true。
    pub fn sync_referenced_folders(
        &mut self,
        folders: &[crate::app::referenced::ReferencedFolder],
    ) -> bool {
        self.mention
            .sync_referenced_folders(folders, &self.input, self.cursor)
    }

    /// 当前引用文件夹快照；新建窗格/标签时复制给新窗格。
    pub fn referenced_folders(&self) -> &[crate::app::referenced::ReferencedFolder] {
        self.mention.referenced_folders()
    }

    /// 写入引用文件夹快照；有打开的 `@` 面板时立即重算候选。
    pub fn set_referenced_folders(
        &mut self,
        folders: Vec<crate::app::referenced::ReferencedFolder>,
    ) {
        self.mention
            .sync_referenced_folders(&folders, &self.input, self.cursor);
    }

    /// 同步静态远程主机快照；变化时立即重算 `@` 候选。
    pub fn set_mention_remote_hosts(
        &mut self,
        hosts: Vec<crate::app::prompt::RemoteMentionEntry>,
    ) -> bool {
        self.mention
            .set_remote_hosts(hosts, &self.input, self.cursor)
    }

    /// 获取过滤后的静态远程主机列表。
    pub fn mention_filtered_remote_hosts(&self) -> Vec<&crate::app::prompt::RemoteMentionEntry> {
        self.mention.filtered_remote_hosts()
    }

    /// 当前静态远程主机快照；分割窗格或同步追问输入框时复用。
    pub fn mention_remote_hosts(&self) -> Vec<crate::app::prompt::RemoteMentionEntry> {
        self.mention.remote_hosts().to_vec()
    }

    /// 鼠标悬停粘贴面板操作项：仅接受可用项；返回是否变化。
    pub fn paste_set_active(&mut self, index: usize) -> bool {
        self.paste
            .as_mut()
            .is_some_and(|paste| paste.panel.set_active(index))
    }

    /// 当前路径粘贴参照面板。
    pub fn paste_panel(&self) -> Option<&PastePanel> {
        self.paste.as_ref().map(|paste| &paste.panel)
    }

    /// 打开路径粘贴参照面板：在光标处插入纯路径占位文本并把高亮落在首个可用项。
    ///
    /// 占位插入与后续引用改写同属一步撤销；打开时关闭 md 块面板（互斥）。
    /// 候选为空、`plain` 或 Shell 模式下返回 false 且不改动缓冲区。
    pub fn paste_open(&mut self, candidates: Vec<PasteCandidate>) -> bool {
        if candidates.is_empty() || self.plain || self.input_mode == LxInputMode::Shell {
            return false;
        }
        let plain: Vec<String> = candidates
            .iter()
            .map(|candidate| candidate.path.to_string_lossy().into_owned())
            .collect();
        let allow_reference = self.entry != super::LxEntry::AiWeb
            || candidates
                .iter()
                .all(|c| c.kind != crate::app::paste::PasteCandidateKind::Folder);
        let (start, end) = match self.text_selection_range() {
            Some((s, e)) => {
                let snapped = crate::app::paste::snap_pasted_range(&self.input, s..e);
                (snapped.start, snapped.end)
            }
            None => {
                let pos = crate::app::paste::clamp_cursor(&self.input, self.cursor);
                (pos, pos)
            }
        };
        let reference = allow_reference
            .then(|| {
                candidates
                    .iter()
                    .map(PasteCandidate::reference)
                    .collect::<Option<Vec<_>>>()
            })
            .flatten()
            .map(|references| self.paste_insertion_at(start, &references))
            .filter(|reference| !reference.is_empty());
        let insertion = self.paste_insertion_at(start, &plain);
        let redo = std::mem::take(&mut self.redo);
        self.snapshot();
        self.splice_input(start..end, &insertion);
        self.cursor = start + insertion.len();
        self.spans.register_pasted_segments(
            start,
            &insertion,
            &plain,
            TrackedSpanKind::PastedPath,
            &self.input,
        );
        self.text_paste = None;
        self.clear_preview_selection();
        self.panel = None;
        self.slash = None;
        self.refer = None;
        self.mention.suppress();
        self.paste = Some(LxPaste {
            panel: PastePanel::new(0, candidates, start..start + insertion.len(), reference),
            redo,
        });
        self.scroll_cursor_into_view();
        true
    }

    /// 键盘移动粘贴面板高亮；返回是否消费。
    pub fn paste_move(&mut self, delta: isize) -> bool {
        self.paste
            .as_mut()
            .is_some_and(|paste| paste.panel.move_active(delta))
    }

    /// 确认粘贴面板：引用改写占位文本，路径保持原样；两者都结束面板。
    pub fn paste_confirm(&mut self, action: PasteAction) -> bool {
        let Some(paste) = self.paste.as_ref() else {
            return false;
        };
        if !paste.panel.enabled(action) {
            return false;
        }
        if action == PasteAction::Reference {
            let Some(reference) = paste.panel.reference.clone() else {
                return false;
            };
            let range = paste.panel.inserted.clone();
            self.splice_input(range.clone(), &reference);
            self.cursor = range.start + reference.len();
            self.spans
                .register_pasted_references(range.start, &reference, &self.input);
        }
        self.paste = None;
        self.panel = None;
        self.scroll_cursor_into_view();
        true
    }

    /// 取消粘贴面板：回滚占位插入，不残留撤销步；返回是否消费。
    pub fn paste_cancel(&mut self) -> bool {
        let Some(paste) = self.paste.take() else {
            return false;
        };
        if let Some(snapshot) = self.undo.pop() {
            self.input = snapshot.text;
            self.cursor = snapshot.cursor;
            self.spans = snapshot.spans;
        }
        self.redo = paste.redo;
        self.panel = None;
        self.scroll_cursor_into_view();
        true
    }

    /// 粘贴跨系统/远端等纯路径形态文本：直接写入并登记 `PastedPath` 高亮区间（不弹参照面板）。
    pub fn paste_path_like(&mut self, paths: &[String]) -> bool {
        if paths.is_empty()
            || paths.iter().any(String::is_empty)
            || self.plain
            || self.input_mode == LxInputMode::Shell
        {
            return false;
        }
        let (start, end) = match self.text_selection_range() {
            Some((s, e)) => {
                let snapped = crate::app::paste::snap_pasted_range(&self.input, s..e);
                (snapped.start, snapped.end)
            }
            None => {
                let pos = crate::app::paste::clamp_cursor(&self.input, self.cursor);
                (pos, pos)
            }
        };
        let insertion = self.paste_insertion_at(start, paths);
        self.snapshot();
        self.splice_input(start..end, &insertion);
        self.cursor = start + insertion.len();
        self.spans.register_pasted_segments(
            start,
            &insertion,
            paths,
            TrackedSpanKind::PastedPath,
            &self.input,
        );
        self.text_paste = None;
        self.paste = None;
        self.clear_preview_selection();
        self.panel = None;
        self.slash = None;
        self.refer = None;
        self.mention.suppress();
        self.scroll_cursor_into_view();
        true
    }

    /// 原样粘贴单行未加引号的远程/不存在 Unix 路径：不改写反斜杠、不追加多余空白，
    /// 并登记 `TrackedSpanKind::PastedPath`（不含尾随空白，且不吞并前邻区间）。
    pub fn paste_verbatim_path(&mut self, raw_path: &str) -> bool {
        if raw_path.is_empty()
            || raw_path.contains('\n')
            || self.plain
            || self.input_mode == LxInputMode::Shell
        {
            return false;
        }
        let span_len = raw_path.trim_end_matches([' ', '\t']).len();
        if span_len == 0 {
            return false;
        }
        let (start, end) = match self.text_selection_range() {
            Some((s, e)) => {
                let snapped = crate::app::paste::snap_pasted_range(&self.input, s..e);
                (snapped.start, snapped.end)
            }
            None => {
                let pos = crate::app::paste::clamp_cursor(&self.input, self.cursor);
                (pos, pos)
            }
        };
        self.snapshot();
        self.splice_input_no_extend(start..end, raw_path);
        self.cursor = start + raw_path.len();
        self.spans.insert(
            start..start + span_len,
            TrackedSpanKind::PastedPath,
            &self.input,
        );
        self.text_paste = None;
        self.paste = None;
        self.clear_preview_selection();
        self.panel = None;
        self.slash = None;
        self.refer = None;
        self.mention.suppress();
        self.scroll_cursor_into_view();
        true
    }

    /// 光标紧跟有效 `@` 后粘贴路径：合并紧接 `@` 写入并登记整段 `FileMention`（不弹参照面板）。
    pub fn paste_path_after_at(&mut self, paths: &[String]) -> bool {
        if paths.is_empty()
            || paths.iter().any(String::is_empty)
            || self.plain
            || self.input_mode == LxInputMode::Shell
            || self.text_selection_range().is_some()
        {
            return false;
        }
        let Some(at) = at_mention_paste_boundary(&self.input, self.cursor) else {
            return false;
        };
        let insertion = format!("{} ", paths.join(" @"));
        let insert_at = self.cursor;
        self.snapshot();
        self.splice_input(insert_at..insert_at, &insertion);
        self.cursor = insert_at + insertion.len();
        let mut span_start = at;
        for path in paths {
            let span_end = span_start + 1 + path.len();
            if !path.is_empty() {
                self.spans.insert(
                    span_start..span_end,
                    TrackedSpanKind::FileMention,
                    &self.input,
                );
            }
            span_start = span_end + 1;
        }
        self.text_paste = None;
        self.paste = None;
        self.clear_preview_selection();
        self.panel = None;
        self.slash = None;
        self.refer = None;
        self.mention.suppress();
        self.scroll_cursor_into_view();
        true
    }

    /// 在指定偏移处构造粘贴插入文本：左邻非空白先补空格，末尾补空格。
    pub(super) fn paste_insertion_at(&self, at: usize, parts: &[String]) -> String {
        let mut insert = parts.join(" ");
        let left_blank = self.input[..at.min(self.input.len())]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        if !left_blank {
            insert.insert(0, ' ');
        }
        insert.push(' ');
        insert
    }
}
