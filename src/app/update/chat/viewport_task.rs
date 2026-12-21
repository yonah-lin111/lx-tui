//! 后台任务面板（Processes / Agents / BTW / External）与 `ask` 列表的逐帧视口几何同步。
//!
//! 从 `viewport.rs` 拆出（单文件行数上限）；由事件循环在绘制前调用，保持渲染只读。

use crate::app::state::AppState;
use crate::tiling::PaneId;

/// 每轮把后台任务面板的**输出可见行数**落状态（绘制前写）。
///
/// 面板打开时输入框被控制面板替换，输出容器高度由窗格几何决定；键盘翻页与滚动条
/// 几何需要它，而 `app/` 拿不到窗格几何，故与 `resolve_lx_history` 同一套做法
/// 放在事件循环里。
///
/// 只算 `task_output_rows`（一次 `layout`），**不**顺带算历史行数：面板打开时历史区
/// 根本没画，历史行数无人消费，而 `history_rows` 内部会对整段会话正文跑一遍
/// markdown 排版，白烧每帧 CPU。
pub fn resolve_task_output_visible(
    state: &mut AppState,
    rects: &[(PaneId, ratatui::layout::Rect)],
) -> bool {
    let mut changed = false;
    for (pane, rect) in rects {
        let inner = state.pane_inner(*rect);
        let Some(output_visible) = state
            .pane_anywhere(*pane)
            .filter(|target| target.view == crate::app::state::PaneView::Lx)
            .filter(|target| target.lx.task.is_some())
            .and_then(|target| crate::ui::main_content::lx::task_output_rows(inner, &target.lx))
        else {
            continue;
        };
        let Some(page) = state
            .pane_mut_anywhere(*pane)
            .and_then(|target| target.lx.task.as_mut())
        else {
            continue;
        };
        if page.output_visible != output_visible {
            // 只做「保持阅读位置」的钳制；原本贴尾才继续跟随最新。
            page.resize_output_viewport(output_visible);
            changed = true;
        }
    }
    changed
}

/// 每轮把 External 详情总行数与动画帧落状态（绘制前写）。
pub(crate) fn resolve_task_external_visible(
    state: &mut AppState,
    rects: &[(PaneId, ratatui::layout::Rect)],
    cache: &mut crate::ui::RenderCache,
) -> bool {
    let mut changed = false;
    for (pane, rect) in rects {
        let inner = state.pane_inner(*rect);
        let frame = state
            .pane_anywhere(*pane)
            .map_or(0, |target| target.lx.chat.loading_frame);
        if let Some(target) = state.pane_mut_anywhere(*pane)
            && let Some(page) = target.lx.task.as_ref()
            && let Some(index) = page.detail_external_index(&target.lx.external_agents)
            && let Some(run) = target.lx.external_agents.runs.get_mut(index)
            && run.is_running()
        {
            run.chat.loading_frame = frame;
        }
        let Some((output, anchor)) = state
            .pane_anywhere(*pane)
            .filter(|target| target.view == crate::app::state::PaneView::Lx)
            .filter(|target| target.lx.is_external_tab())
            .and_then(|target| {
                let page = target.lx.task.as_ref()?;
                let output = crate::ui::main_content::lx::task_output_inner(inner, &target.lx)?;
                let needs_anchor = !page.external_follow
                    && (page.external_rows_dirty || page.external_total_rows == 0);
                let anchor = if needs_anchor {
                    crate::ui::main_content::lx::task::external::anchor_before(
                        output,
                        &target.lx,
                        cache.pane(*pane),
                        page.external_scroll,
                    )
                } else {
                    None
                };
                Some((output, anchor))
            })
        else {
            continue;
        };
        let Some((visible, total, suppressed, anchor_row)) =
            state.pane_anywhere(*pane).map(|target| {
                let (visible, total) = crate::ui::main_content::lx::task::external::detail_rows(
                    output,
                    &target.lx,
                    cache.pane(*pane),
                );
                let anchor_row = anchor.as_ref().and_then(|anchor| {
                    crate::ui::main_content::lx::task::external::anchor_row(
                        output,
                        &target.lx,
                        cache.pane(*pane),
                        anchor,
                    )
                });
                let suppressed = crate::ui::main_content::lx::task::external::ready_view(
                    output,
                    &target.lx,
                    cache.pane(*pane),
                )
                .and_then(|v| v.suppressed);
                (visible, total, suppressed, anchor_row)
            })
        else {
            continue;
        };
        let Some(target) = state.pane_mut_anywhere(*pane) else {
            continue;
        };
        if let Some(page) = target.lx.task.as_ref()
            && let Some(index) = page.detail_external_index(&target.lx.external_agents)
            && let Some(run) = target.lx.external_agents.runs.get_mut(index)
            && run.chat.suppressed_prompt_header != suppressed
        {
            run.chat.suppressed_prompt_header = suppressed;
            changed = true;
        }
        let Some(page) = target.lx.task.as_mut() else {
            continue;
        };
        let prev_follow = page.external_follow;
        let prev_scroll = page.external_scroll;
        let max = total.saturating_sub(visible);
        let should_follow = page.external_follow || total <= visible.saturating_add(1);
        let mut next_scroll = if should_follow {
            max
        } else {
            page.external_scroll
        };
        if !should_follow {
            if let Some(anchor) = anchor.as_ref()
                && let Some(new_row) = anchor_row
            {
                let delta = new_row as isize - anchor.row as isize;
                next_scroll = (next_scroll as isize + delta).clamp(0, max as isize) as usize;
            } else {
                next_scroll = next_scroll.min(max);
            }
        }
        if page.external_visible != visible
            || page.external_total_rows != total
            || page.external_rows_dirty
            || page.external_follow != should_follow
            || page.external_scroll != next_scroll
        {
            page.external_visible = visible;
            page.external_total_rows = total;
            page.external_rows_dirty = false;
            page.external_follow = should_follow;
            page.external_scroll = next_scroll;
            changed = true;
        }
        // 锚点补偿或跟随态变化后可能改变置顶层数：用最新 scroll/follow 重算一次 ready_view，
        // 避免 visible 与 suppressed_prompt_header 滞留在补偿前的旧值（对齐 Agents / Btw）。
        if prev_follow != should_follow || prev_scroll != next_scroll {
            let final_ready = state.pane_anywhere(*pane).and_then(|target| {
                crate::ui::main_content::lx::task::external::ready_view(
                    output,
                    &target.lx,
                    cache.pane(*pane),
                )
            });
            if let Some(view) = final_ready
                && let Some(target) = state.pane_mut_anywhere(*pane)
            {
                let final_visible = usize::from(view.body.height);
                let suppressed_changed = target
                    .lx
                    .task
                    .as_ref()
                    .and_then(|page| page.detail_external_index(&target.lx.external_agents))
                    .and_then(|index| target.lx.external_agents.runs.get_mut(index))
                    .is_some_and(|run| {
                        if run.chat.suppressed_prompt_header != view.suppressed {
                            run.chat.suppressed_prompt_header = view.suppressed;
                            true
                        } else {
                            false
                        }
                    });
                if let Some(page) = target.lx.task.as_mut() {
                    let final_max = page.external_total_rows.saturating_sub(final_visible);
                    let final_scroll = if page.external_follow {
                        final_max
                    } else {
                        page.external_scroll.min(final_max)
                    };
                    if page.external_visible != final_visible
                        || page.external_scroll != final_scroll
                        || suppressed_changed
                    {
                        page.external_visible = final_visible;
                        page.external_scroll = final_scroll;
                        changed = true;
                    }
                }
            }
        }
    }
    changed
}

/// 每轮把 BTW 对话可见行数与 composer 尺寸落状态（绘制前写）。
pub(crate) fn resolve_task_btw_visible(
    state: &mut AppState,
    rects: &[(PaneId, ratatui::layout::Rect)],
    cache: &mut crate::ui::RenderCache,
) -> bool {
    let mut changed = false;
    for (pane, rect) in rects {
        let inner = state.pane_inner(*rect);
        // 即使高度极矮导致 `task_output_inner` 为 None（5..=6 行），只要编辑态 composer 仍可见，
        // 也要同步软换行宽度与可视行数，避免缩窄/缩矮后光标与视口脱节。
        let composer = state
            .pane_anywhere(*pane)
            .filter(|target| {
                target.view == crate::app::state::PaneView::Lx && target.lx.is_btw_tab()
            })
            .and_then(|target| {
                crate::ui::main_content::lx::task_btw_composer_rect(inner, &target.lx)
            });
        if let Some(composer) = composer
            && let Some(target) = state.pane_mut_anywhere(*pane)
            && let Some(thread) = target.lx.btw.active_thread_mut()
        {
            let width = composer.width.saturating_sub(3).max(1);
            let rows = composer.height.saturating_sub(2).max(1);
            thread.composer.editor_mut().resize(width, rows);
        }
        let Some((needs_measure, visible, anchor)) = state
            .pane_anywhere(*pane)
            .filter(|target| target.view == crate::app::state::PaneView::Lx)
            .filter(|target| target.lx.is_btw_tab())
            .and_then(|target| {
                let thread = target.lx.btw.active_thread()?;
                let needs_measure = thread.rows_dirty || thread.total_rows == 0;
                let output = crate::ui::main_content::lx::task_output_inner(inner, &target.lx)?;
                let anchor = if !thread.follow && needs_measure {
                    crate::ui::main_content::lx::task_btw_anchor_before(
                        inner,
                        &target.lx,
                        cache.pane(*pane),
                        thread.scroll,
                    )
                } else {
                    None
                };
                Some((needs_measure, usize::from(output.height), anchor))
            })
        else {
            continue;
        };
        let measured = if needs_measure {
            state
                .pane_anywhere(*pane)
                .and_then(|target| {
                    crate::ui::main_content::lx::task_btw_rows(inner, &target.lx, cache.pane(*pane))
                })
                .map(|(_, total, fresh)| (total, fresh))
        } else {
            None
        };
        let anchor_row = anchor.as_ref().and_then(|anchor| {
            state.pane_anywhere(*pane).and_then(|target| {
                crate::ui::main_content::lx::task_btw_anchor_row(
                    inner,
                    &target.lx,
                    cache.pane(*pane),
                    anchor,
                )
            })
        });
        let ready = state.pane_anywhere(*pane).and_then(|target| {
            crate::ui::main_content::lx::task::btw_ready_view(inner, &target.lx, cache.pane(*pane))
        });
        let visible = ready
            .as_ref()
            .map_or(visible, |view| usize::from(view.body.height));
        let suppressed = ready.and_then(|view| view.suppressed);
        let Some(target) = state.pane_mut_anywhere(*pane) else {
            continue;
        };
        let Some(thread) = target.lx.btw.active_thread_mut() else {
            continue;
        };
        if thread.chat.suppressed_prompt_header != suppressed {
            thread.chat.suppressed_prompt_header = suppressed;
            changed = true;
        }
        let prev_follow = thread.follow;
        let prev_scroll = thread.scroll;
        let (measured_total, fresh) = measured.unwrap_or((thread.total_rows, true));
        let total = if fresh {
            measured_total
        } else {
            thread.total_rows
        };
        let max = total.saturating_sub(visible);
        let should_follow = thread.follow || total <= visible.saturating_add(1);
        let mut next_scroll = if should_follow { max } else { thread.scroll };
        if !should_follow {
            if let Some(anchor) = anchor.as_ref()
                && let Some(new_row) = anchor_row
            {
                let delta = new_row as isize - anchor.row as isize;
                next_scroll = (next_scroll as isize + delta).clamp(0, max as isize) as usize;
            } else {
                next_scroll = next_scroll.min(max);
            }
        }
        if thread.visible != visible
            || thread.total_rows != total
            || thread.rows_dirty
            || thread.follow != should_follow
            || thread.scroll != next_scroll
        {
            thread.visible = visible;
            if fresh {
                thread.total_rows = total;
                thread.rows_dirty = false;
            }
            thread.follow = should_follow;
            thread.scroll = next_scroll;
            changed = true;
        }
        // 锚点补偿或跟随态变化后可能改变置顶层数：用最新 scroll/follow 重算一次 ready_view，
        // 避免 visible 与 suppressed_prompt_header 滞留在补偿前的旧值。
        if prev_follow != should_follow || prev_scroll != next_scroll {
            let final_ready = state.pane_anywhere(*pane).and_then(|target| {
                crate::ui::main_content::lx::task::btw_ready_view(
                    inner,
                    &target.lx,
                    cache.pane(*pane),
                )
            });
            if let Some(view) = final_ready
                && let Some(target) = state.pane_mut_anywhere(*pane)
                && let Some(thread) = target.lx.btw.active_thread_mut()
            {
                let final_visible = usize::from(view.body.height);
                let final_max = thread.total_rows.saturating_sub(final_visible);
                let final_scroll = if thread.follow {
                    final_max
                } else {
                    thread.scroll.min(final_max)
                };
                if thread.visible != final_visible
                    || thread.scroll != final_scroll
                    || thread.chat.suppressed_prompt_header != view.suppressed
                {
                    thread.visible = final_visible;
                    thread.scroll = final_scroll;
                    thread.chat.suppressed_prompt_header = view.suppressed;
                    changed = true;
                }
            }
        }
    }
    changed
}

/// 窗格几何变化后让所有 Agents 详情重新量行。
///
/// `total_rows` 只在 `rows_dirty` 时重算；resize 不产生 delta，必须显式失效，
/// 否则滚动条总量、翻页与拖拽钳制会一直沿用旧宽度下的行数。
pub(crate) fn invalidate_task_agent_rows(state: &mut AppState) {
    for pane in state.all_lx_pane_ids() {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        if target.view != crate::app::state::PaneView::Lx {
            continue;
        }
        for run in &mut target.lx.agents.runs {
            run.rows_dirty = true;
        }
        target.lx.btw.mark_rows_dirty();
    }
}

/// 每轮把 Agents 详情区的可见行数与总行数落状态（翻页/滚动条几何用）。
///
/// 只在消息流变化后重量一次：历史正文的 markdown 排版是这里最贵的一步，
/// 每帧重算会白白吃掉整帧预算。
pub(crate) fn resolve_task_agents_visible(
    state: &mut AppState,
    rects: &[(PaneId, ratatui::layout::Rect)],
    cache: &mut crate::ui::RenderCache,
) -> bool {
    let mut changed = false;
    for (pane, rect) in rects {
        let inner = state.pane_inner(*rect);
        // Agents composer 与 BTW 同源：即使极矮时 `task_output_inner` 为 None，只要 composer 可见
        // 也要同步软换行宽度与行数，否则 `Lx` 会一直停在旧宽度/旧行数。
        let composer = state
            .pane_anywhere(*pane)
            .filter(|target| target.view == crate::app::state::PaneView::Lx)
            .filter(|target| {
                target
                    .lx
                    .task
                    .as_ref()
                    .is_some_and(|page| page.tab == crate::app::state::TaskTab::Agents)
            })
            .and_then(|target| {
                crate::ui::main_content::lx::task_agent_composer_rect(inner, &target.lx)
            });
        if let Some(composer) = composer
            && let Some(target) = state.pane_mut_anywhere(*pane)
            && let Some(agent_id) = target.lx.agent_edit_id().map(str::to_string)
            && let Some(composer_state) = target.lx.agents.composer_mut(&agent_id)
        {
            let width = composer.width.saturating_sub(3).max(1);
            let rows = composer.height.saturating_sub(2).max(1);
            composer_state.editor_mut().resize(width, rows);
        }
        let Some((needs_measure, visible, anchor)) = state
            .pane_anywhere(*pane)
            .filter(|target| target.view == crate::app::state::PaneView::Lx)
            .and_then(|target| {
                let page = target.lx.task.as_ref()?;
                if page.tab != crate::app::state::TaskTab::Agents {
                    return None;
                }
                let run = page
                    .detail_agent_index(&target.lx.agents)
                    .and_then(|index| target.lx.agents.runs.get(index))?;
                let needs_measure = run.rows_dirty || run.total_rows == 0;
                let output = crate::ui::main_content::lx::task_output_inner(inner, &target.lx)?;
                // 变化前锚点：必须在 `task_agents_rows` 重建快照之前读旧几何。
                let anchor = if !run.follow && needs_measure {
                    crate::ui::main_content::lx::task_agents_anchor_before(
                        inner,
                        &target.lx,
                        cache.pane(*pane),
                        run.scroll,
                    )
                } else {
                    None
                };
                Some((needs_measure, usize::from(output.height), anchor))
            })
        else {
            continue;
        };
        let measured = if needs_measure {
            state
                .pane_anywhere(*pane)
                .and_then(|target| {
                    crate::ui::main_content::lx::task_agents_rows(
                        inner,
                        &target.lx,
                        cache.pane(*pane),
                    )
                })
                .map(|(_, total, fresh)| (total, fresh))
        } else {
            None
        };
        // 新快照里的锚点行：与旧锚点行相减即为阅读位置需要补偿的位移。
        let anchor_row = anchor.as_ref().and_then(|anchor| {
            state.pane_anywhere(*pane).and_then(|target| {
                crate::ui::main_content::lx::task_agents_anchor_row(
                    inner,
                    &target.lx,
                    cache.pane(*pane),
                    anchor,
                )
            })
        });
        let ready = state.pane_anywhere(*pane).and_then(|target| {
            crate::ui::main_content::lx::task::agents_ready_view(
                inner,
                &target.lx,
                cache.pane(*pane),
            )
        });
        let visible = ready
            .as_ref()
            .map_or(visible, |view| usize::from(view.body.height));
        let suppressed = ready.and_then(|view| view.suppressed);
        let Some(target) = state.pane_mut_anywhere(*pane) else {
            continue;
        };
        let Some(page) = target.lx.task.as_mut() else {
            continue;
        };
        let Some(active) = page.detail_agent_index(&target.lx.agents) else {
            continue;
        };
        let Some(run) = target.lx.agents.runs.get_mut(active) else {
            continue;
        };
        if run.chat.suppressed_prompt_header != suppressed {
            run.chat.suppressed_prompt_header = suppressed;
            changed = true;
        }
        let prev_follow = run.follow;
        let prev_scroll = run.scroll;
        let (measured_total, fresh) = measured.unwrap_or((run.total_rows, true));
        // 旧快照的 total 不能覆盖已经落状态的值；只用它参与本帧的保守钳制。
        let total = if fresh {
            measured_total
        } else {
            run.total_rows
        };
        let max = total.saturating_sub(visible);
        // 只由显式状态决定是否跟随：用户滚到底/点击回到底部会写 `run.follow = true`。
        // 不能用「scroll 已到旧 max」短路——宽度变化或内容收缩后旧 max 变小，会把
        // 正在阅读的用户重新吸附到底部；补偿也不应主动恢复跟随。
        let should_follow = run.follow || total <= visible.saturating_add(1);
        let mut next_scroll = if should_follow { max } else { run.scroll };
        // 阅读态且内容在上方变高/变矮：按锚点行差补偿，不把用户顶走。
        if !should_follow {
            if let Some(anchor) = anchor.as_ref()
                && let Some(new_row) = anchor_row
            {
                let delta = new_row as isize - anchor.row as isize;
                next_scroll = (next_scroll as isize + delta).clamp(0, max as isize) as usize;
            } else {
                // 锚点缺失（首帧/宽度变化）也要把越界状态钳回，避免留一帧不一致。
                next_scroll = next_scroll.min(max);
            }
        }
        if run.visible != visible
            || run.total_rows != total
            || run.rows_dirty
            || run.follow != should_follow
            || run.scroll != next_scroll
        {
            run.visible = visible;
            if fresh {
                run.total_rows = total;
                run.rows_dirty = false;
            }
            run.follow = should_follow;
            run.scroll = next_scroll;
            changed = true;
        }
        // 锚点补偿或跟随态变化后可能改变置顶层数：用最新 scroll/follow 重算一次 ready_view，
        // 避免 visible 与 suppressed_prompt_header 滞留在补偿前的旧值。
        if prev_follow != should_follow || prev_scroll != next_scroll {
            let final_ready = state.pane_anywhere(*pane).and_then(|target| {
                crate::ui::main_content::lx::task::agents_ready_view(
                    inner,
                    &target.lx,
                    cache.pane(*pane),
                )
            });
            if let Some(view) = final_ready
                && let Some(target) = state.pane_mut_anywhere(*pane)
                && let Some(page) = target.lx.task.as_ref()
                && let Some(active) = page.detail_agent_index(&target.lx.agents)
                && let Some(run) = target.lx.agents.runs.get_mut(active)
            {
                let final_visible = usize::from(view.body.height);
                let final_max = run.total_rows.saturating_sub(final_visible);
                let final_scroll = if run.follow {
                    final_max
                } else {
                    run.scroll.min(final_max)
                };
                if run.visible != final_visible
                    || run.scroll != final_scroll
                    || run.chat.suppressed_prompt_header != view.suppressed
                {
                    run.visible = final_visible;
                    run.scroll = final_scroll;
                    run.chat.suppressed_prompt_header = view.suppressed;
                    changed = true;
                }
            }
        }
    }
    changed
}

/// 每轮把 `ask` 统一列表的 `(滚动起点, 总行数, 可视行数)` 落状态。
///
/// 与 [`resolve_task_output_visible`] 同款：渲染层只读，几何由事件循环在绘制前写入。
/// `PageUp`/`PageDown` 在 `app/` 层拿不到窗格矩形，只能消费这里落下的上一帧窗口。
pub fn resolve_ask_list_window(
    state: &mut AppState,
    rects: &[(PaneId, ratatui::layout::Rect)],
) -> bool {
    let mut changed = false;
    for (pane, rect) in rects {
        let inner = state.pane_inner(*rect);
        let Some((scroll, total, visible, editor_width)) = state
            .pane_anywhere(*pane)
            .filter(|target| target.view == crate::app::state::PaneView::Lx)
            .and_then(|target| {
                let (scroll, total, visible) =
                    crate::ui::main_content::lx::ask_list_window(inner, &target.lx)?;
                let editor_width =
                    crate::ui::main_content::lx::ask_editor_content_width(inner, &target.lx);
                Some((scroll, total, visible, editor_width))
            })
        else {
            continue;
        };
        if let Some(ask) = state
            .pane_mut_anywhere(*pane)
            .and_then(|target| target.lx.ask.as_mut())
        {
            changed |= ask.sync_list_window(scroll, total, visible);
            if let Some(width) = editor_width {
                changed |= ask.sync_editor_width(width);
            }
        }
    }
    changed
}
