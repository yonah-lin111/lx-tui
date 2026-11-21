//! SQLite 各版本建表与重建 DDL 文本常量。

mod legacy;
mod recent;
mod v38_todo_workspace;

pub(super) use legacy::*;
pub(super) use recent::*;
#[allow(unused_imports)] // Will be wired in v38 migration commit immediately after
pub(super) use v38_todo_workspace::SCHEMA_V38_TODO_WORKSPACE_INDEXES;
