//! prompt 命令面板生命周期：块命令与斜杠命令面板的导航、确认、关闭与重算。

use std::path::PathBuf;

use super::super::markdown::{
    self, BlockPanel, MentionPanel, SlashPanel, WorktreeBinding, WorktreeCandidate,
};
use super::EditKind;
use super::Prompt;
use super::mention::{McpMentionEntry, MentionTab};

impl Prompt {
    /// 压制补全面板直到下一次文本编辑（粘贴不是“正在输入”，移动也不解除）。
    ///
    /// 粘贴普通文本后调用：清掉当次插入触发的候选面板并作废在途扫描，
    /// 否则紧跟的 Enter 会把粘贴文本尾部当触发词替换成候选原文。
    pub fn suppress_completion_panels(&mut self) {
        self.panel = None;
        self.slash = None;
        self.refer = None;
        self.mention.clear();
        self.panel_suppressed = true;
    }

    /// 关闭全部二级补全面板并回滚待确认的粘贴提案；
    /// 同时作废在途的提及扫描结果，避免失焦后异步结果把面板重新弹出。
    pub fn clear_panel(&mut self) {
        // 失焦/收起编辑器等同“外部点击”：未确认的粘贴提案先回滚，
        // 占位文本不得留在缓冲里被自动保存落库。
        self.paste_cancel();
        self.text_paste_cancel();
        self.clear_preview_selection();
        self.panel = None;
        self.slash = None;
        self.mention.clear();
        self.mention.unsuppress();
        self.refer = None;
        self.pending_todo_action = None;
        self.panel_suppressed = false;
    }

    /// 关闭 `#`、`/`、`@` 与快捷引用补全面板，但不回滚待确认的粘贴提案（供编辑区右键菜单使用）。
    pub fn dismiss_completion_panels(&mut self) {
        self.panel = None;
        self.slash = None;
        self.mention.clear();
        self.refer = None;
    }

    /// 当前文件提及面板；未打开时为 None。
    pub fn mention(&self) -> Option<&MentionPanel> {
        self.mention.panel()
    }

    /// 标记 `@` 文件缓存过期（工具写盘/重新聚焦）。
    pub fn mark_mention_cache_dirty(&mut self) {
        self.mention.mark_cache_dirty();
    }

    /// 取根选择器高亮索引；选择器未显示时为 None。
    pub fn mention_chooser(&self) -> Option<usize> {
        self.mention.chooser()
    }

    /// 提及面板（选择器或文件候选）是否可见。
    pub fn mention_active(&self) -> bool {
        self.mention.view_open()
    }

    /// 提及文件扫描是否在途中。
    pub fn mention_loading(&self) -> bool {
        self.mention.is_loading()
    }

    /// 提及面板当前活跃 Tab。
    pub fn mention_tab(&self) -> MentionTab {
        self.mention.tab()
    }

    /// 提及面板允许展示的 Tab 列表（Prompt 含 Remote，Docs 不含）。
    pub fn mention_tabs(&self) -> &'static [MentionTab] {
        self.mention.tabs()
    }

    /// 提及面板切换 Tab：左右切换；未打开返回 false。
    pub fn mention_switch_tab(&mut self, delta: isize) -> bool {
        self.mention.switch_tab(delta)
    }

    /// 提及面板直接设置 Tab。
    pub fn mention_set_tab(&mut self, tab: MentionTab) -> bool {
        self.mention.set_tab(tab)
    }

    /// 同步引用文件夹快照。
    pub fn sync_referenced_folders(
        &mut self,
        folders: &[crate::app::referenced::ReferencedFolder],
    ) {
        self.mention.sync_referenced_folders(folders);
    }

    /// 同步 `@` 面板的 skill 列表快照。
    pub fn set_mention_skills(&mut self, skills: Vec<crate::skills::SkillEntry>) {
        self.mention.set_skills(skills);
        self.mention.refresh_if_active(&self.text, self.cursor);
    }

    /// 同步 `@` 面板的 MCP server 列表快照。
    pub fn set_mention_mcp_servers(&mut self, servers: Vec<McpMentionEntry>) {
        self.mention.set_mcp_servers(servers);
        self.mention.refresh_if_active(&self.text, self.cursor);
    }

    /// 同步 `@` 面板的静态远程主机列表快照。
    pub fn set_mention_remote_hosts(&mut self, hosts: Vec<super::RemoteMentionEntry>) {
        if self.mention.set_remote_hosts(hosts) {
            self.mention.refresh_if_active(&self.text, self.cursor);
        }
    }

    /// 获取过滤后的已启用 skill 列表。
    pub fn mention_filtered_skills(&self) -> Vec<&crate::skills::SkillEntry> {
        self.mention.filtered_skills()
    }

    /// 获取过滤后的 MCP server 列表。
    pub fn mention_filtered_mcp_servers(&self) -> Vec<&McpMentionEntry> {
        self.mention.filtered_mcp_servers()
    }

    /// 获取过滤后的静态远程主机列表。
    pub fn mention_filtered_remote_hosts(&self) -> Vec<&super::RemoteMentionEntry> {
        self.mention.filtered_remote_hosts()
    }

    /// refDir 高亮索引。
    pub fn mention_ref_active(&self) -> usize {
        self.mention.ref_active()
    }

    /// refDir 窗口锚点。
    pub fn mention_ref_anchor(&self) -> usize {
        self.mention.ref_anchor()
    }

    /// refDir 显式视口。
    pub fn mention_ref_viewport(&self) -> Option<usize> {
        self.mention.ref_viewport()
    }

    /// 过滤后的引用文件夹列表。
    pub fn mention_filtered_ref_folders(&self) -> Vec<&crate::app::referenced::ReferencedFolder> {
        self.mention.filtered_ref_folders()
    }

    /// 当前提及触发信息。
    pub fn mention_trigger(&self) -> Option<&markdown::MentionTrigger> {
        self.mention.trigger()
    }

    /// 提及面板标题后缀：绑定 linked worktree 且已选定取根时为 `main` / `wt`。
    pub fn mention_root_label(&self) -> Option<&'static str> {
        self.mention.root_label(&self.text, self.cursor)
    }

    /// 当前块命令面板；未打开时为 None。
    pub fn panel(&self) -> Option<&BlockPanel> {
        self.panel.as_ref()
    }

    /// 面板打开时按偏移循环移动高亮；返回是否消费该按键。
    pub fn panel_move(&mut self, delta: isize) -> bool {
        match self.panel.as_mut() {
            Some(panel) => {
                panel.move_active(delta);
                true
            }
            None => false,
        }
    }

    /// 块命令面板悬停高亮：设置高亮索引、窗口锚点不动；越界或未变化返回 false。
    pub fn panel_set_active(&mut self, index: usize) -> bool {
        let Some(panel) = self.panel.as_mut() else {
            return false;
        };
        if index >= panel.items().len() || panel.active() == index {
            return false;
        }
        panel.set_active(index);
        true
    }

    /// 滚轮在块命令面板上滚动可见窗口：视口从 `base` 起偏移、越界钳制不循环；
    /// 高亮不动；未打开或视口未移动返回 false。
    pub fn panel_scroll(&mut self, delta: isize, base: usize) -> bool {
        let Some(panel) = self.panel.as_mut() else {
            return false;
        };
        panel.scroll_viewport(delta, base)
    }

    /// 块命令面板点选：设置高亮并确认插入；返回是否消费。
    pub fn panel_confirm_at(&mut self, index: usize) -> bool {
        self.panel_set_active(index);
        self.panel_confirm()
    }

    /// 面板打开时确认高亮命令：替换触发区间并压制重弹；返回是否消费该按键。
    pub fn panel_confirm(&mut self) -> bool {
        let Some(panel) = self.panel.as_ref() else {
            return false;
        };
        let trigger = panel.trigger();
        if trigger.from > trigger.to || trigger.to > self.text.len() {
            return false;
        }
        let Some(id) = panel.items().get(panel.active()).copied() else {
            return false;
        };
        let insertion = markdown::block_insertion(id);
        self.panel = None;
        self.break_group();
        self.record(EditKind::Other);
        self.splice_text(trigger.from, trigger.to, &insertion.text);
        self.cursor = trigger.from + insertion.cursor;
        self.panel_suppressed = true;
        self.scroll_cursor_into_view();
        true
    }

    /// 面板打开时关闭且不改文本；返回是否消费该按键。
    pub fn panel_escape(&mut self) -> bool {
        if self.panel.is_none() {
            return false;
        }
        self.panel = None;
        self.panel_suppressed = true;
        true
    }

    /// 当前斜杠命令面板；未打开时为 None。
    pub fn slash_panel(&self) -> Option<&SlashPanel> {
        self.slash.as_ref()
    }

    /// 斜杠面板是否处于 `/addTodo` 二级选择器模式。
    pub fn todo_chooser_open(&self) -> bool {
        matches!(
            self.slash.as_ref().map(super::markdown::SlashPanel::kind),
            Some(super::markdown::SlashPanelKind::TodoChooser { .. })
        )
    }

    /// 当前 `/addTodo` 二级选择器的活跃 Tab；未打开时返回 None。
    pub fn todo_chooser_tab(&self) -> Option<markdown::TodoChooserTab> {
        self.slash.as_ref().and_then(SlashPanel::todo_chooser_tab)
    }

    /// 切换 `/addTodo` 二级选择器到指定 Tab（已处于目标 Tab 或未打开返回 false）。
    pub fn todo_chooser_set_tab(&mut self, tab: markdown::TodoChooserTab) -> bool {
        let Some(current) = self.todo_chooser_tab() else {
            return false;
        };
        if current == tab {
            return false;
        }
        self.pending_todo_action = Some(super::PromptTodoAction::SwitchTab(tab));
        true
    }

    /// 在 `Workspace` 与 `Global` Tab 之间翻转 `/addTodo` 二级选择器；未打开返回 false。
    pub fn todo_chooser_toggle_tab(&mut self) -> bool {
        let Some(current) = self.todo_chooser_tab() else {
            return false;
        };
        self.todo_chooser_set_tab(current.toggle())
    }

    /// 同步 `/addTodo` 二级选择器的 Tab、工作区空态标记与候选列表（由 `update` 层计算后写入）。
    pub fn set_todo_chooser_state(
        &mut self,
        tab: markdown::TodoChooserTab,
        workspace_empty: bool,
        items: Vec<markdown::SlashItem>,
    ) {
        if let Some(panel) = self.slash.as_mut() {
            panel.set_todo_chooser_state(tab, workspace_empty, items);
        }
    }

    /// 同步当前编辑页是否已绑定 Todo；变化且正在展示普通 `/` 候选时重算列表。
    pub fn set_page_todo_bound(&mut self, bound: bool) {
        if self.page_todo_bound == bound {
            return;
        }
        self.page_todo_bound = bound;
        if matches!(
            self.slash.as_ref().map(super::markdown::SlashPanel::kind),
            Some(super::markdown::SlashPanelKind::Commands)
        ) {
            self.refresh_slash_panel();
        }
    }

    /// 填充 `/todo` 二级选择器候选列表（由 `update` 层根据 `TodoPanel` 计算后写入）。
    pub fn set_todo_chooser_entries(&mut self, items: Vec<markdown::SlashItem>) {
        if let Some(panel) = self.slash.as_mut() {
            panel.update_todo_chooser_items(items);
        }
    }

    /// 斜杠命令面板打开时按偏移移动高亮；选择器跳过占位行；返回是否消费该按键。
    pub fn slash_move(&mut self, delta: isize) -> bool {
        let Some(panel) = self.slash.as_mut() else {
            return false;
        };
        panel.move_active_selectable(delta);
        true
    }

    /// 斜杠面板条目总数。
    pub fn slash_entry_count(&self) -> usize {
        self.slash.as_ref().map_or(0, SlashPanel::entry_count)
    }

    /// 选择器条目是否可选中（占位行不可）。
    pub fn slash_entry_selectable(&self, index: usize) -> bool {
        self.slash
            .as_ref()
            .and_then(|panel| panel.items().get(index))
            .is_some_and(|item| item.selectable)
    }

    /// 重建选择器条目：worktree 列表变化时调用；保持当前高亮位置近似稳定。
    pub(crate) fn rebuild_worktree_entries(&mut self) {
        let Some(panel) = self.slash.as_ref() else {
            return;
        };
        let markdown::SlashPanelKind::WorktreeChooser {
            block_end_line,
            line,
        } = panel.kind()
        else {
            return;
        };
        let block_end_line = *block_end_line;
        let line = line.clone();
        let trigger = panel.trigger().clone();
        let entries = self.worktree_entries();
        let candidates = self.worktree_candidates();
        let bound = markdown::block_worktree_branch_at_line(&self.text, block_end_line);
        let previous = self.slash.as_ref().map_or(0, SlashPanel::active);
        // 结果到达时高亮当前绑定项；否则回退旧高亮（占位时钳到 0）。
        let active = candidates
            .and_then(|entries| {
                bound.as_ref().and_then(|(_, branch)| {
                    entries
                        .iter()
                        .position(|candidate| candidate.branch == *branch)
                })
            })
            .unwrap_or(previous)
            .min(entries.len().saturating_sub(1));
        self.slash = Some(SlashPanel::with_kind(
            trigger,
            markdown::SlashPanelKind::WorktreeChooser {
                block_end_line,
                line,
            },
            entries,
            active,
        ));
    }

    /// 从 worktree 状态派生选择器条目；加载中或空列表给一个不可选占位行。
    fn worktree_entries(&self) -> Vec<markdown::SlashItem> {
        if self.mention.worktree_loading() {
            return vec![markdown::SlashItem::placeholder("loading…")];
        }
        let Some(candidates) = self.worktree_candidates() else {
            return vec![markdown::SlashItem::placeholder("loading…")];
        };
        if candidates.is_empty() {
            return vec![markdown::SlashItem::placeholder("no worktrees found")];
        }
        candidates
            .iter()
            .map(markdown::SlashItem::worktree_entry)
            .collect()
    }

    /// 斜杠命令面板悬停高亮：设置高亮索引；未打开、越界或未变化返回 false。
    pub fn slash_set_active(&mut self, index: usize) -> bool {
        let Some(panel) = self.slash.as_mut() else {
            return false;
        };
        if index >= panel.items().len() || panel.active() == index {
            return false;
        }
        panel.set_active(index);
        true
    }

    /// 滚轮在斜杠命令面板上滚动可见窗口：视口从 `base` 起偏移、越界钳制不循环；
    /// 高亮不动；未打开或视口未移动返回 false。
    pub fn slash_scroll(&mut self, delta: isize, base: usize) -> bool {
        let Some(panel) = self.slash.as_mut() else {
            return false;
        };
        panel.scroll_viewport(delta, base)
    }

    /// 斜杠命令面板点选：设置高亮并确认插入；返回是否消费。
    pub fn slash_confirm_at(&mut self, index: usize) -> bool {
        self.slash_set_active(index);
        self.slash_confirm()
    }

    /// 斜杠命令面板确认：普通命令整行替换；`+++` 补充块按落点插入；`/gitWorkTree`
    /// 打开二级选择器，选择器确认把分支写回块结束行上方的 `{wt:}` 行；返回是否消费。
    pub fn slash_confirm(&mut self) -> bool {
        let Some(panel) = self.slash.as_ref() else {
            return false;
        };
        let trigger = panel.trigger().clone();
        if trigger.line_start > trigger.line_end || trigger.line_end > self.text.len() {
            return false;
        }
        let Some(item) = panel.items().get(panel.active()).cloned() else {
            return false;
        };
        match item.insertion {
            markdown::SlashInsertion::WorktreeChooser => {
                if self.open_worktree_chooser(trigger) {
                    self.panel_suppressed = true;
                    return true;
                }
                false
            }
            markdown::SlashInsertion::WorktreeBinding { branch, is_main } => {
                self.confirm_worktree_binding(&branch, is_main)
            }
            markdown::SlashInsertion::TodoChooser => {
                if self.open_todo_chooser(trigger) {
                    self.panel_suppressed = true;
                    return true;
                }
                false
            }
            markdown::SlashInsertion::TodoBind(entry) => {
                self.confirm_todo_binding(trigger, Some(entry.binding))
            }
            markdown::SlashInsertion::RemoveTodo => self.confirm_remove_todo(trigger),
            markdown::SlashInsertion::GenerateBlockTitle => {
                self.slash = None;
                self.confirm_generate_block_title(&trigger)
            }
            markdown::SlashInsertion::Placeholder => false,
            _ => {
                let Some((content, cursor)) = markdown::slash_insertion(&item) else {
                    return false;
                };
                let (content, cursor) = match &item.insertion {
                    markdown::SlashInsertion::Raw(_) => {
                        let sanitized = super::text::sanitize(&content);
                        let end = sanitized.len();
                        (sanitized, end)
                    }
                    _ => {
                        let split = cursor.min(content.len());
                        if content.is_char_boundary(split) {
                            let head = super::text::sanitize(&content[..split]);
                            let tail = super::text::sanitize(&content[split..]);
                            let next_cursor = head.len();
                            (format!("{head}{tail}"), next_cursor)
                        } else {
                            let sanitized = super::text::sanitize(&content);
                            let end = sanitized.len();
                            (sanitized, end)
                        }
                    }
                };
                self.slash = None;
                self.break_group();
                self.record(EditKind::Other);
                if matches!(item.insertion, markdown::SlashInsertion::SuppleBlock { .. }) {
                    self.insert_supple_block(&trigger, &content, cursor);
                } else {
                    self.splice_text(trigger.line_start, trigger.line_end, &content);
                    self.cursor = trigger.line_start + cursor;
                    self.scroll_cursor_into_view();
                }
                self.panel_suppressed = true;
                true
            }
        }
    }

    /// 选择器确认：把选中分支写到块底部（结束行上一行）的 `{wt:}` 绑定行并
    /// 消耗 `/gitWorkTree` 命令，作为一步撤销；命令所在行保留（不删行），
    /// 恰位于绑定位置时该行直接转为绑定行。选择主 checkout 表示解除绑定：
    /// 移除 `{wt:}` 绑定行（保留其上方空行：块底部留白）。
    fn confirm_worktree_binding(&mut self, branch: &str, is_main: bool) -> bool {
        let Some(panel) = self.slash.as_ref() else {
            return false;
        };
        let block_end_line = match panel.kind() {
            markdown::SlashPanelKind::WorktreeChooser { block_end_line, .. } => *block_end_line,
            _ => return false,
        };
        let trigger = panel.trigger().clone();
        let valid_trigger =
            trigger.line_start < trigger.line_end && trigger.line_end <= self.text.len();
        let mut edits = Vec::new();
        let mut replaces_trigger = false;
        if is_main {
            // 主 checkout 即默认工作区：不写绑定，已有绑定行移除（保留底部空行）。
            if let Some(clear) = markdown::clear_line_worktree(&self.text, block_end_line) {
                replaces_trigger = !clear.0.is_empty() && clear.0.start == trigger.line_start;
                edits.push(clear);
            }
        } else {
            // 命令行所在行号：恰占绑定位置（结束行上一行）时绑定直接占用该行。
            let trigger_line = self.text[..trigger.line_start.min(self.text.len())]
                .matches('\n')
                .count();
            let occupy = valid_trigger.then_some(trigger_line);
            let Some((marker_range, marker_text)) =
                markdown::set_line_worktree(&self.text, block_end_line, branch, occupy)
            else {
                return false;
            };
            // 绑定编辑从命令行行首起替换即为占用，无需再清空该行。
            replaces_trigger = !marker_range.is_empty() && marker_range.start == trigger.line_start;
            edits.push((marker_range, marker_text));
        }
        if valid_trigger && !replaces_trigger {
            // 清空命令行内容、保留该行与换行（对齐 lx-agent `/gitn` 清空命令行的语义）。
            edits.push((trigger.line_start..trigger.line_end, String::new()));
        }
        self.slash = None;
        self.break_group();
        if edits
            .iter()
            .any(|(range, text)| !range.is_empty() || !text.is_empty())
        {
            self.record(EditKind::Other);
            self.apply_worktree_edits(edits);
        }
        self.panel_suppressed = true;
        self.scroll_cursor_into_view();
        true
    }

    /// 同一步撤销内应用多段替换：从后往前执行，偏移互不影响；光标按编辑位置
    /// 平移（区间前累计位移，区间内落到替换文本末），避免插入/删除后落到下一行。
    fn apply_worktree_edits(&mut self, mut edits: Vec<(std::ops::Range<usize>, String)>) {
        edits.sort_by_key(|(range, _)| range.start);
        let mut cursor = self.cursor;
        for (range, replacement) in edits.into_iter().rev() {
            if range.start > range.end || range.end > self.text.len() {
                continue;
            }
            self.splice_text(range.start, range.end, &replacement);
            if cursor >= range.end {
                cursor = cursor - (range.end - range.start) + replacement.len();
            } else if cursor > range.start {
                cursor = range.start + replacement.len();
            }
        }
        self.cursor = cursor.min(self.text.len());
    }

    /// `/title` 确认：清空命令行文本但保留该空行，提取当前所在块（优先 `+++` 补充块，
    /// 其次 `&&&` 模板块）正文，非空时写入 `{title: Generating title...}` 并登记生成请求。
    fn confirm_generate_block_title(&mut self, trigger: &markdown::SlashTrigger) -> bool {
        let masked = crate::app::paste::mask_pasted_text(&self.text);
        let target_block = if let Some((start, _, _)) =
            markdown::find_enclosing_supple_block(&masked, self.cursor)
        {
            Some((start, markdown::BlockKind::Supple))
        } else {
            markdown::template_block_start_at(&masked, self.cursor)
                .map(|start| (start, markdown::BlockKind::Template))
        };
        let Some((start_line, kind)) = target_block else {
            return false;
        };

        self.break_group();
        self.record(EditKind::Other);
        // 清空斜杠命令行文字，保留行尾换行符（不删空行），光标停在该空行行首。
        self.splice_text(trigger.line_start, trigger.line_end, "");
        self.cursor = trigger.line_start;

        let cleaned = match kind {
            markdown::BlockKind::Supple => self.supple_body_at_start(start_line).map(|own| {
                let outer = self.enclosing_template_body(start_line);
                markdown::supple_title_source(outer.as_deref(), &own)
            }),
            markdown::BlockKind::Template => self
                .template_block_body(start_line)
                .map(|body| markdown::template_title_source(&body)),
        }
        .unwrap_or_default();

        if cleaned.is_empty() {
            self.pending_title_action = Some(super::PromptTitleAction::EmptyBlock);
            self.panel_suppressed = true;
            self.settle();
            return true;
        }

        let original_title = markdown::block_title_value_at_line(&self.text, start_line);
        self.set_block_title(start_line, Some(crate::ui::text::PROMPT_TITLE_GENERATING));
        self.pending_title_action = Some(super::PromptTitleAction::Generate {
            block_start_line: start_line,
            original_title,
            content: cleaned,
        });
        self.panel_suppressed = true;
        self.settle();
        true
    }

    /// 打开二级 worktree 选择器：光标处必须有模板块（绑定目标即该块结束行）。
    ///
    /// 先把命令行整行回显为规范命令文本（`/gitWorkTree `）再打开选择器并锚定该行
    /// （对齐 lx-agent：选择型命令先回显命令、再开二级面板）。回显作为独立一步撤销，
    /// 撤销后回到用户输入中的命令行。选择器条目由 UI 直接读取 worktree 状态；
    /// 列表刷新由事件层调度。
    fn open_worktree_chooser(&mut self, trigger: markdown::SlashTrigger) -> bool {
        let Some(block_end_line) = markdown::block_end_line_at(&self.text, self.cursor) else {
            return false;
        };
        self.break_group();
        self.record(EditKind::Other);
        let line = markdown::WORKTREE_COMMAND_LINE.to_string();
        self.splice_text(trigger.line_start, trigger.line_end, &line);
        self.cursor = trigger.line_start + line.len();
        self.scroll_cursor_into_view();
        let echo = markdown::SlashTrigger {
            line_start: trigger.line_start,
            line_end: self.cursor,
            cursor: self.cursor,
            // 选择器候选来自 worktree 状态，不按 query 过滤；占位即可。
            query: String::new(),
        };
        self.mention.request_worktree_list();
        self.slash = Some(SlashPanel::with_kind(
            echo,
            markdown::SlashPanelKind::WorktreeChooser {
                block_end_line,
                line,
            },
            Vec::new(),
            0,
        ));
        true
    }

    /// 打开 `/addTodo` 二级选择器：把当前命令行规范回显为 `/addTodo `，方便继续输入关键词过滤。
    fn open_todo_chooser(&mut self, trigger: markdown::SlashTrigger) -> bool {
        self.break_group();
        self.record(EditKind::Other);
        let line = markdown::TODO_COMMAND_LINE;
        self.splice_text(trigger.line_start, trigger.line_end, line);
        self.cursor = trigger.line_start + line.len();
        self.scroll_cursor_into_view();
        let echo = markdown::SlashTrigger {
            line_start: trigger.line_start,
            line_end: self.cursor,
            cursor: self.cursor,
            query: String::new(),
        };
        self.slash = Some(SlashPanel::with_kind(
            echo,
            markdown::SlashPanelKind::TodoChooser {
                tab: markdown::TodoChooserTab::Workspace,
                workspace_empty: false,
            },
            Vec::new(),
            0,
        ));
        self.pending_todo_action = Some(super::PromptTodoAction::OpenChooser);
        true
    }

    /// 确认 Todo 绑定或换绑：清空 `/todo ...` 命令行文本但保留当前空行（与 `/title`、`/gitWorkTree` 一致）。
    fn confirm_todo_binding(
        &mut self,
        trigger: markdown::SlashTrigger,
        binding: Option<crate::db::PromptTodoBinding>,
    ) -> bool {
        if !self.todo_chooser_open() {
            return false;
        }
        self.slash = None;
        self.panel_suppressed = true;
        self.break_group();
        self.record(EditKind::Other);
        if trigger.line_start <= trigger.line_end && trigger.line_end <= self.text.len() {
            self.splice_text(trigger.line_start, trigger.line_end, "");
            self.cursor = trigger.line_start;
        }
        self.pending_todo_action = Some(super::PromptTodoAction::SetBinding(binding));
        self.scroll_cursor_into_view();
        true
    }

    /// 确认 `/removeTodo`：清空命令行文本并保留当前空行，登记解绑动作。
    fn confirm_remove_todo(&mut self, trigger: markdown::SlashTrigger) -> bool {
        self.slash = None;
        self.panel_suppressed = true;
        self.break_group();
        self.record(EditKind::Other);
        if trigger.line_start <= trigger.line_end && trigger.line_end <= self.text.len() {
            self.splice_text(trigger.line_start, trigger.line_end, "");
            self.cursor = trigger.line_start;
        }
        self.pending_todo_action = Some(super::PromptTodoAction::SetBinding(None));
        self.scroll_cursor_into_view();
        true
    }

    /// 斜杠命令面板打开时关闭且不改文本；二级选择器同样只关闭、命令行保留
    /// （对齐 lx-agent 的 `Esc` 只收起面板）；返回是否消费该按键。
    pub fn slash_escape(&mut self) -> bool {
        if self.slash.is_none() {
            return false;
        }
        self.slash = None;
        self.pending_todo_action = None;
        self.panel_suppressed = true;
        true
    }

    /// 重算块命令面板：触发标记决定候选列表，同类同位置保留高亮。
    pub(super) fn refresh_panel(&mut self) {
        let masked = crate::app::paste::mask_pasted_text(&self.text);
        let Some(trigger) = markdown::block_trigger(&masked, self.cursor) else {
            self.panel = None;
            return;
        };
        let previous = self.panel.as_ref().filter(|panel| {
            panel.trigger().kind == trigger.kind && panel.trigger().to == trigger.to
        });
        let active = previous.map_or(0, BlockPanel::active);
        let items = markdown::block_commands(trigger.kind);
        let active = active.min(items.len().saturating_sub(1));
        self.panel = Some(BlockPanel::new(trigger, items, active));
    }

    /// 重算斜杠命令面板：整行 `/` 触发决定候选，同位置保留高亮。
    ///
    /// 二级 worktree 选择器不改算候选（由 worktree 结果与导航驱动），但按命令行锚定
    /// 同步：光标离开该行或该行文本变化即关闭（对齐 lx-agent 的二级面板同步），
    /// 关闭不改文本（`Esc` 同样只关闭）。
    pub(super) fn refresh_slash_panel(&mut self) {
        match self.features.slash {
            super::SlashMode::None => {
                self.slash = None;
                return;
            }
            super::SlashMode::Docs => {
                let masked = crate::app::paste::mask_pasted_text(&self.text);
                let Some(trigger) = markdown::slash_trigger(&masked, self.cursor) else {
                    self.slash = None;
                    return;
                };
                let items = markdown::docs_slash_filter(&self.custom, &trigger.query);
                self.apply_slash_items(trigger, items);
                return;
            }
            super::SlashMode::Prompt => {}
        }
        let masked = crate::app::paste::mask_pasted_text(&self.text);
        if self.worktree_chooser_open() {
            let anchored = self
                .slash
                .as_ref()
                .is_some_and(|panel| panel.worktree_anchored(&masked, self.cursor));
            if anchored {
                return;
            }
            self.slash = None;
        }
        if self.todo_chooser_open() {
            if let Some((trigger, query)) = self
                .slash
                .as_ref()
                .and_then(|panel| panel.todo_anchored_query(&masked, self.cursor))
            {
                let query_changed = self
                    .slash
                    .as_ref()
                    .is_some_and(|panel| panel.trigger().query != query);
                if let Some(panel) = self.slash.as_mut() {
                    panel.set_trigger(trigger);
                }
                if query_changed {
                    self.pending_todo_action = Some(super::PromptTodoAction::RefreshChooser(query));
                }
                return;
            }
            self.slash = None;
        }
        let Some(trigger) = markdown::slash_trigger(&masked, self.cursor) else {
            self.slash = None;
            return;
        };
        let scan = markdown::block_scan(&masked);
        let context = markdown::SlashContext {
            context: markdown::block_context(&masked, self.cursor),
            // 绑定行需要锚定已闭合的结束行：块未闭合时不提供 `/gitWorkTree`。
            worktree_available: self.worktree_available
                && markdown::block_end_line_at(&masked, self.cursor).is_some(),
            template_present: scan
                .spans
                .iter()
                .any(|span| span.kind == markdown::BlockKind::Template),
            // 未闭合块下隐藏 `/supplement`：新块会被吞进未闭合块内部。
            unclosed_block: scan.spans.iter().any(|span| !span.closed),
            page_todo_bound: self.page_todo_bound,
        };
        let items = markdown::slash_filter(&self.custom, context, &trigger.query);
        self.apply_slash_items(trigger, items);
    }

    fn apply_slash_items(
        &mut self,
        trigger: markdown::SlashTrigger,
        items: Vec<markdown::SlashItem>,
    ) {
        if items.is_empty() {
            self.slash = None;
            return;
        }
        let line_changed =
            self.slash.as_ref().map(|panel| panel.trigger().line_start) != Some(trigger.line_start);
        let query_changed = self
            .slash
            .as_ref()
            .map(|panel| panel.trigger().query.as_str())
            != Some(trigger.query.as_str());
        // 触发所在行或过滤词变化时，对齐 codex 重置高亮至首项 (0)；未变时保留原高亮。
        let active = if line_changed || query_changed {
            0
        } else {
            let previous = self
                .slash
                .as_ref()
                .filter(|panel| panel.trigger().line_start == trigger.line_start);
            previous.map_or(0, SlashPanel::active).min(items.len() - 1)
        };
        self.slash = Some(SlashPanel::new(trigger, items, active));
    }

    /// 光标所在块的 worktree 绑定；无块或无绑定返回 None。
    pub fn block_binding(&self) -> Option<WorktreeBinding> {
        self.mention.block_binding(&self.text, self.cursor)
    }

    /// 需要 worktree 列表时返回仓库根；仅事件循环调用。
    pub fn take_worktree_request(&mut self) -> Option<PathBuf> {
        self.mention.take_worktree_request(&self.text, self.cursor)
    }

    /// 选择器打开期间的强制刷新请求；仅事件循环调用。
    pub fn take_worktree_refresh(&mut self) -> Option<PathBuf> {
        self.mention.request_worktree_refresh()
    }

    /// 选择器是否正在等待 worktree 列表。
    pub fn worktree_loading(&self) -> bool {
        self.mention.worktree_loading()
    }

    /// worktree 查询是否在途（含已有缓存时的后台重试）。
    pub fn worktree_pending(&self) -> bool {
        self.mention.worktree_pending()
    }

    /// 斜杠面板是否处于 worktree 选择器模式。
    pub fn worktree_chooser_open(&self) -> bool {
        matches!(
            self.slash.as_ref().map(super::markdown::SlashPanel::kind),
            Some(super::markdown::SlashPanelKind::WorktreeChooser { .. })
        )
    }

    /// worktree 候选（已加载时）；选择器渲染用。
    pub fn worktree_candidates(&self) -> Option<&[WorktreeCandidate]> {
        self.mention.worktree_candidates()
    }

    /// 写入 worktree 列表结果并重算绑定；代号过期由 mention 状态自行判定。
    pub fn apply_worktree_entries(&mut self, candidates: Vec<WorktreeCandidate>) -> bool {
        let changed = self.mention.worktree_candidates() != Some(candidates.as_slice());
        self.mention
            .apply_worktree_entries(candidates, &self.text, self.cursor);
        changed
    }

    /// worktree 查询失败：清除在途标记并允许后续重试（无缓存时保持空态，已有缓存时保留旧候选）。
    pub fn worktree_failed(&mut self) {
        self.mention.worktree_failed(&self.text, self.cursor);
    }
}
