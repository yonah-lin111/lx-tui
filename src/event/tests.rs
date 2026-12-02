use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;
use std::collections::HashMap;
use std::path::PathBuf;

use crate::app::overlay::Overlay;
use crate::app::prompt::{PasteCandidateKind, PromptMode, PromptRowKind};
use crate::app::state::{PaneView, RightTab};
use crate::app::toast::{Toast, ToastKind};
use crate::config::Config;
use crate::tiling;
use crate::ui::right_panel::prompt::geometry;

use super::*;

pub(crate) mod test_support;

mod agent_menu;
mod cleanup;
mod compact;
mod docs;
mod focus_and_paste;
mod git_worktrees;
mod layout_persistence;
mod lx_ask_task;
mod lx_cwd_switch;
mod lx_toast;
mod lx_tool_summary;
mod lx_view;
mod mouse_click;
mod mouse_drag;
mod move_todo;
mod overlay;
mod paste_menu;
mod prompt_editor;
mod prompt_menu;
mod prompt_pages;
mod prompt_recent;
mod prompt_todo;
mod prompt_tree;
mod right_web;
mod session_launch;
mod terminal;
mod todo;
mod todo_scope;
mod workspace_history;
