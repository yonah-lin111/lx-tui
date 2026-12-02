//! SQLite 各版本建表与重建 DDL 文本常量。

mod legacy;
mod recent;
mod v38_todo_workspace;
mod v39_hybrid_external;
mod v47_worktree_and_usage;
mod v48_docs;

pub(super) use legacy::*;
pub(super) use recent::*;
pub(super) use v38_todo_workspace::SCHEMA_V38_TODO_WORKSPACE_INDEXES;
pub(super) use v39_hybrid_external::SCHEMA_V39_HYBRID_EXTERNAL;
pub(super) use v47_worktree_and_usage::{
    SCHEMA_V47_MESSAGE_USAGE, SCHEMA_V47_WORKSPACE_AGENT_COLUMNS,
};
pub(super) use v48_docs::SCHEMA_V48_DOCS;
