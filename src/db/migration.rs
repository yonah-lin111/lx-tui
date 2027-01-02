//! Schema 迁移：v4 提示词分页、v5 去状态列、v7 聊天五表、v8 part 时刻、v9 工具时间线、v21 待办日程化。
//!
//! 迁移与 `PRAGMA user_version` 推进同事务完成：任一步失败整体回滚，旧数据与版本号
//! 保持不变，下次打开重试。历史迁移文本（v4/v5/v7/v8）不得改写，只能在尾部追加新版本；
//! 迁移期不执行任何文件操作。

mod schema;
mod v47_worktree_and_usage;
mod v48_docs;
mod v49_session_favorites;
mod v50_todo_workspace_fk;
mod v51_preview_and_global_btw;
mod v52_prompt_history_spans;
mod v53_remote_attachment;
mod v56_tool_call_provider_metadata;
mod v57_tool_call_context_cleared;
mod v58_usage_external_agents;
mod v59_context_feedback;
mod v60_plan_doc_review;
mod v61_cd_project_and_model_anchor;
mod v62_drop_turn_compact_cursor;

use rusqlite::{Connection, params};
use schema::*;

use super::{Database, DbError, FIRST_PAGE_NAME, Result, SCHEMA_VERSION};

impl Database {
    /// 迁移到当前 Schema：建表与版本推进在同一事务中完成，幂等。
    ///
    /// 开发期的资产/附件表已随截图粘贴功能移除，老库中遗留的这些表不再被读写；
    /// 已有数据（工作区、提示词）原样保留。版本高于程序支持值时返回错误。
    ///
    /// v4 迁移把每条旧提示词的正文原样复制为唯一 `Page 1` 并指向当前页；
    /// v5 迁移重建提示词表移除状态列（在关闭外键的独立事务中完成，不删页表数据）。
    /// 已升级库不再回填（版本号门控），空库得到同一结构。
    pub(crate) fn migrate(&mut self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(DbError::UnsupportedSchema(version));
        }
        if version < SCHEMA_VERSION {
            if version < 4 {
                let transaction = self.write_transaction()?;
                transaction.execute_batch(SCHEMA)?;
                transaction.execute_batch(SCHEMA_V4)?;
                // 老库的 workspace_prompt 由历史 SCHEMA 建立，缺 active_page_id 列。
                if !column_exists(&transaction, "workspace_prompt", "active_page_id")? {
                    transaction.execute_batch(
                        "ALTER TABLE workspace_prompt ADD COLUMN active_page_id INTEGER;",
                    )?;
                }
                // 旧正文逐字进入唯一 Page 1；已有页的提示词（重复迁移）不重复生成。
                transaction.execute(
                    r#"INSERT INTO workspace_prompt_page
                           (prompt_id, position, name, content, created_at, updated_at)
                       SELECT p.id, 0, ?1, p.content, datetime('now'), datetime('now')
                       FROM workspace_prompt p
                       WHERE NOT EXISTS (
                           SELECT 1 FROM workspace_prompt_page pg WHERE pg.prompt_id = p.id
                       )"#,
                    params![FIRST_PAGE_NAME],
                )?;
                transaction.execute(
                    r#"UPDATE workspace_prompt
                       SET active_page_id = (
                           SELECT pg.id FROM workspace_prompt_page pg
                           WHERE pg.prompt_id = workspace_prompt.id
                           ORDER BY pg.position LIMIT 1
                       )
                       WHERE active_page_id IS NULL"#,
                    [],
                )?;
                transaction.pragma_update(None, "user_version", 4)?;
                transaction.commit()?;
            }
            // 旧库（v1..v4）带状态列：整表重建去列，必须在事务外关闭外键，
            // 否则 `DROP TABLE workspace_prompt` 会级联删除页表数据。
            if column_exists(&self.conn, "workspace_prompt", "status")? {
                self.rebuild_prompt_without_status()?;
            }
            let transaction = self.write_transaction()?;
            transaction.execute_batch(SCHEMA)?;
            // v7：聊天会话五表；建表与索引成功后才推进 user_version。
            if version < 7 {
                transaction.execute_batch(SCHEMA_V7)?;
                // 打开外键时的完整性自检：v7 只增表，发现违规说明旧数据已坏。
                ensure_no_foreign_key_violation(&transaction)?;
            }
            // v8：消息 part 记录流中起止时刻（思考耗时展示）；老库补列（新库由 SCHEMA 建出）。
            if version < 8 && !column_exists(&transaction, "agent_message_part", "started_at_ms")? {
                transaction.execute_batch(
                    "ALTER TABLE agent_message_part ADD COLUMN started_at_ms INTEGER;
                     ALTER TABLE agent_message_part ADD COLUMN ended_at_ms INTEGER;",
                )?;
            }
            // v9：part 独立完成时刻 + 工具调用重建（position / interrupted）。
            if version < 9 {
                migrate_v9(&transaction)?;
            }
            // v10：全局 prompt 历史表（只增表，不触碰既有数据）。
            if version < 10 {
                transaction.execute_batch(SCHEMA_V10)?;
                ensure_no_foreign_key_violation(&transaction)?;
            }
            // v11：会话进程元数据表（只增表，不触碰既有数据）。
            if version < 11 {
                transaction.execute_batch(SCHEMA_V11)?;
                ensure_no_foreign_key_violation(&transaction)?;
            }
            // v12：最新轮次撤销的 journal、镜像、操作日志与独立提示。
            if version < 12 && !column_exists(&transaction, "agent_session", "revision")? {
                transaction.execute_batch(
                    "ALTER TABLE agent_session ADD COLUMN revision INTEGER NOT NULL DEFAULT 0
                     CHECK (revision >= 0);",
                )?;
            }
            // 合并前另一分支曾把 v12 指向另一套迁移（无这些表）。停在 12 的旧库不会走
            // `version < 12` 分支，后续启动恢复会因缺表整体失败；这里无条件补齐。
            // 语句全部是 `CREATE ... IF NOT EXISTS`，重复执行幂等。
            transaction.execute_batch(SCHEMA_V12)?;
            ensure_no_foreign_key_violation(&transaction)?;
            // 先推进到 v12：v13 重建会话表必须关闭外键，只能在独立连接态执行。
            // 若此处直接写 SCHEMA_VERSION 而随后 v13 失败，库会被标成 v13 却仍是 NOT NULL 旧表。
            if version < 12 {
                transaction.pragma_update(None, "user_version", 12)?;
            }
            transaction.commit()?;
        }
        // v12 发布前补列：已经停在 v12 的开发库也要拿到路径锚点列（不推进版本）。
        if !column_exists(&self.conn, "agent_file_mutation", "anchor_path")? {
            let transaction = self.write_transaction()?;
            transaction.execute_batch(
                "ALTER TABLE agent_file_mutation ADD COLUMN anchor_path TEXT;
                 ALTER TABLE agent_file_mutation ADD COLUMN anchor_canonical TEXT;",
            )?;
            transaction.commit()?;
        }
        if version < 13 {
            self.migrate_v13()?;
        }
        if version < 14 {
            // 只增表：不触碰既有消息与会话数据，失败整体回滚（版本保持 v13）。
            let transaction = self.write_transaction()?;
            transaction.execute_batch(SCHEMA_V14)?;
            ensure_no_foreign_key_violation(&transaction)?;
            // 只推进到本分支的版本：后续分支失败时不能把库标成更高版本，
            // 否则下次启动会跳过缺失的迁移（v15/v16 都依赖这一点）。
            transaction.pragma_update(None, "user_version", 14)?;
            transaction.commit()?;
        }
        if version < 15 {
            // 只增表：全局 todo 列表，不触碰既有数据，失败整体回滚（版本不推进）。
            let transaction = self.write_transaction()?;
            transaction.execute_batch(SCHEMA_V15_TODO)?;
            ensure_no_foreign_key_violation(&transaction)?;
            transaction.pragma_update(None, "user_version", 15)?;
            transaction.commit()?;
        }
        if version < 16 {
            // 只加列：subagent 报告与报告行标记。不重建任何表；`column_exists` 守卫
            // 让重复迁移幂等（旧库可能已被更早的二进制补过其中一列）。
            let transaction = self.write_transaction()?;
            for (table, column, ddl) in [
                (
                    "agent_subagent",
                    "report_json",
                    "ALTER TABLE agent_subagent ADD COLUMN report_json TEXT;",
                ),
                (
                    "agent_subagent",
                    "report_delivered",
                    "ALTER TABLE agent_subagent ADD COLUMN report_delivered INTEGER NOT NULL DEFAULT 0;",
                ),
                (
                    "agent_message",
                    "subagent_report_json",
                    "ALTER TABLE agent_message ADD COLUMN subagent_report_json TEXT;",
                ),
            ] {
                if !column_exists(&transaction, table, column)? {
                    transaction.execute_batch(ddl)?;
                }
            }
            ensure_no_foreign_key_violation(&transaction)?;
            // 只推进到本分支版本，v17 仍需执行（不能直接写 SCHEMA_VERSION）。
            transaction.pragma_update(None, "user_version", 16)?;
            transaction.commit()?;
        }
        if version < 17 {
            // 只加列：subagent 的短标题。旧记录留空，UI 不拿 task 首行冒充标题。
            let transaction = self.write_transaction()?;
            if !column_exists(&transaction, "agent_subagent", "title")? {
                transaction.execute_batch(
                    "ALTER TABLE agent_subagent ADD COLUMN title TEXT NOT NULL DEFAULT '';",
                )?;
            }
            ensure_no_foreign_key_violation(&transaction)?;
            transaction.pragma_update(None, "user_version", 17)?;
            transaction.commit()?;
        }
        if version < 18 {
            // 只增表：消息附件（可见引用元数据，图片本体存本地路径）。
            let transaction = self.write_transaction()?;
            transaction.execute_batch(SCHEMA_V18)?;
            ensure_no_foreign_key_violation(&transaction)?;
            transaction.pragma_update(None, "user_version", 18)?;
            transaction.commit()?;
        }
        // v18 开发库兼容：若已建含 `image_bytes` BLOB 列的旧版附件表，重建为仅存路径的当前结构。
        if column_exists(&self.conn, "agent_message_attachment", "image_bytes")? {
            self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
            let result = (|| -> Result<()> {
                let transaction = self.write_transaction()?;
                transaction.execute_batch("DROP TABLE IF EXISTS agent_message_attachment;")?;
                transaction.execute_batch(SCHEMA_V18)?;
                ensure_no_foreign_key_violation(&transaction)?;
                transaction.commit()?;
                Ok(())
            })();
            self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
            result?;
        }
        if version < 19 {
            // 只增表 + 旧单条报告数据迁移：不重建旧表。
            let transaction = self.write_transaction()?;
            transaction.execute_batch(SCHEMA_V19)?;
            let legacy_count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM agent_subagent WHERE report_json IS NOT NULL AND report_json <> ''",
                [],
                |row| row.get(0),
            )?;
            transaction.execute(
                r#"INSERT OR IGNORE INTO agent_subagent_report
                       (external_id, agent_id, child_user_message_id, status, report_json,
                        completed_at_ms, delivered_at_ms)
                   SELECT
                       'rep-legacy-' || a.external_id,
                       a.external_id,
                       (SELECT m.external_id FROM agent_message m
                        WHERE m.session_id = a.child_session_id AND m.role = 'user'
                        ORDER BY m.sequence DESC LIMIT 1),
                       CASE WHEN a.status = 'failed' THEN 'failed' ELSE 'completed' END,
                       a.report_json,
                       COALESCE(a.completed_at_ms, a.updated_at_ms, a.created_at_ms),
                       CASE WHEN a.report_delivered <> 0
                            THEN COALESCE(a.completed_at_ms, a.updated_at_ms, a.created_at_ms)
                            ELSE NULL
                       END
                   FROM agent_subagent a
                   WHERE a.report_json IS NOT NULL AND a.report_json <> ''"#,
                [],
            )?;
            let migrated_count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM agent_subagent_report WHERE external_id LIKE 'rep-legacy-%'",
                [],
                |row| row.get(0),
            )?;
            if migrated_count < legacy_count {
                return Err(DbError::ForeignKeyViolation);
            }
            ensure_no_foreign_key_violation(&transaction)?;
            // 只推进到 19：v20 整表重建失败时不能把库标成已升级。
            transaction.pragma_update(None, "user_version", 19)?;
            transaction.commit()?;
        }
        if version < 20 {
            self.rebuild_attachment_with_skill_kind()?;
        }
        if version < 21 {
            self.migrate_v21_todo_schedule()?;
        }
        if version < 22 {
            self.migrate_v22_model_switch()?;
        }
        if version < 23 {
            self.migrate_v23_workspace_position()?;
        }
        if version < 24 {
            self.migrate_v24_workspace_hidden()?;
        }
        if version < 25 {
            self.migrate_v25_recap()?;
        }
        if version < 26 {
            self.migrate_v26_usage_log()?;
        }
        if version < 27 {
            self.migrate_v27_todo_group()?;
        }
        if version < 28 {
            self.migrate_v28_btw()?;
        }
        if version < 29 {
            self.migrate_v29_private_followup()?;
        }
        if version < 30 {
            self.migrate_v30_report_checkpoint()?;
        }
        // dev 已占用 v30；沙箱相关迁移顺延为 v31/v32，合并分支再用 v33 幂等补全。
        if version < 31 {
            self.migrate_v31_sandbox()?;
        }
        if version < 32 {
            self.migrate_v32_permission_switch()?;
        }
        if version < 33 {
            self.migrate_v33_merge_gate()?;
        }
        if version < 34 {
            self.migrate_v34_turn_metrics()?;
        }
        if version < 35 {
            self.migrate_v35_workspace_layout()?;
        }
        if version < 36 {
            self.migrate_v36_prompt_page_todo()?;
        }
        if version < 37 {
            self.migrate_v37_active_ws_and_agent_exit()?;
        }
        if version < 38 {
            self.migrate_v38_todo_workspace()?;
        }
        if version < 39 {
            self.migrate_v39_hybrid_external()?;
        }
        if version < 40 {
            self.migrate_v40_session_entry_mode()?;
        }
        if version < 41 {
            self.rebuild_attachment_with_mention_kinds()?;
        }
        if version < 42 {
            self.migrate_v42_agent_session_binding()?;
        }
        if version < 43 {
            self.migrate_v43_cwd_switch()?;
        }
        if version < 44 {
            self.migrate_v44_hook_event()?;
        }
        if version < 45 {
            self.migrate_v45_hook_event_anchor()?;
        }
        if version < 46 {
            self.migrate_v46_hook_event_detail()?;
        }
        if version < 47 {
            self.migrate_v47_worktree_and_usage()?;
        }
        if version < 48 {
            self.migrate_v48_docs()?;
        }
        if version < 49 {
            self.migrate_v49_session_favorites()?;
        }
        if version < 50 {
            self.migrate_v50_todo_workspace_fk()?;
        }
        if version < 51 {
            self.migrate_v51_preview_and_global_btw()?;
        }
        if version < 52 {
            self.migrate_v52_prompt_history_spans()?;
        }
        if version < 53 {
            self.migrate_v53_remote_attachment()?;
        }
        if version < 54 {
            self.migrate_v54_context_injection()?;
        }
        if version < 55 {
            self.migrate_v55_work_mode_and_auto_compact()?;
        }
        if version < 56 {
            self.migrate_v56_tool_call_provider_metadata()?;
        }
        if version < 57 {
            self.migrate_v57_tool_call_context_cleared()?;
        }
        if version < 58 {
            self.migrate_v58_usage_external_agents()?;
        }
        if version < 59 {
            self.migrate_v59_context_feedback()?;
        }
        if version < 60 {
            self.migrate_v60_plan_doc_review()?;
        }
        if version < 61 {
            self.migrate_v61_cd_project_and_model_anchor()?;
        }
        if version < 62 {
            self.migrate_v62_drop_turn_compact_cursor()?;
        }
        self.ensure_cwd_switch_allows_move()?;
        self.ensure_preview_submit_message_column()?;
        self.ensure_context_injection_standalone_columns()?;
        Ok(())
    }

    /// 幂等修复早期 v54 库：若 `agent_context_injection` 缺少 `sequence` 列则重建为支持独立 `sequence` 的结构。
    fn ensure_context_injection_standalone_columns(&mut self) -> Result<()> {
        let needs_rebuild = {
            let transaction = self.write_transaction()?;
            !column_exists(&transaction, "agent_context_injection", "sequence")?
        };
        if !needs_rebuild {
            return Ok(());
        }
        let transaction = self.write_transaction()?;
        transaction.execute_batch(
            r#"CREATE TABLE agent_context_injection_new (
                   id            TEXT PRIMARY KEY,
                   session_id    TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
                   message_id    TEXT REFERENCES agent_message(external_id) ON DELETE CASCADE,
                   position      INTEGER CHECK (position IS NULL OR position >= 0),
                   sequence      INTEGER CHECK (sequence IS NULL OR sequence >= 0),
                   content       TEXT NOT NULL,
                   created_at_ms INTEGER NOT NULL,
                   UNIQUE(message_id, position)
               );
               INSERT INTO agent_context_injection_new (id, session_id, message_id, position, sequence, content, created_at_ms)
                   SELECT id, session_id, message_id, position, NULL, content, created_at_ms
                   FROM agent_context_injection;
               DROP TABLE agent_context_injection;
               ALTER TABLE agent_context_injection_new RENAME TO agent_context_injection;
               CREATE INDEX IF NOT EXISTS idx_agent_context_injection_session
                   ON agent_context_injection(session_id, message_id, position);
               CREATE INDEX IF NOT EXISTS idx_agent_context_injection_seq
                   ON agent_context_injection(session_id, sequence);"#,
        )?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.commit()?;
        Ok(())
    }

    /// v54：新增 `agent_context_injection` 轮中上下文注入表（只增表，幂等安全）。
    fn migrate_v54_context_injection(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(schema::SCHEMA_V54_CONTEXT_INJECTION)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 54)?;
        transaction.commit()?;
        Ok(())
    }

    /// v55：为 `agent_session` 增量增加工作模式三列，并新增工作模式历史、实施审批与轮内压缩游标表。
    fn migrate_v55_work_mode_and_auto_compact(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_session", "work_mode")? {
            transaction.execute_batch(
                "ALTER TABLE agent_session ADD COLUMN work_mode TEXT NOT NULL DEFAULT 'build' CHECK (work_mode IN ('build', 'plan'));",
            )?;
        }
        if !column_exists(&transaction, "agent_session", "work_mode_epoch")? {
            transaction.execute_batch(
                "ALTER TABLE agent_session ADD COLUMN work_mode_epoch INTEGER NOT NULL DEFAULT 0 CHECK (work_mode_epoch >= 0);",
            )?;
        }
        if !column_exists(&transaction, "agent_session", "plan_bound_docs_json")? {
            transaction
                .execute_batch("ALTER TABLE agent_session ADD COLUMN plan_bound_docs_json TEXT;")?;
        }
        transaction.execute_batch(schema::SCHEMA_V55_WORK_MODE_AND_AUTO_COMPACT)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 55)?;
        transaction.commit()?;
        Ok(())
    }

    /// v42：为 `workspace_agent` 增量增加 `terminal_session_id` 与 `terminal_session_title` 列（幂等安全）。
    fn migrate_v42_agent_session_binding(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "workspace_agent", "terminal_session_id")? {
            transaction.execute_batch(
                "ALTER TABLE workspace_agent ADD COLUMN terminal_session_id TEXT;",
            )?;
        }
        if !column_exists(&transaction, "workspace_agent", "terminal_session_title")? {
            transaction.execute_batch(
                "ALTER TABLE workspace_agent ADD COLUMN terminal_session_title TEXT;",
            )?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 42)?;
        transaction.commit()?;
        Ok(())
    }

    /// v43：新增 `agent_session.cwd`（会话生效目录覆盖，NULL = 跟随启动工作区）
    /// 与 `agent_cwd_switch` 目录切换时间线表。
    fn migrate_v43_cwd_switch(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_session", "cwd")? {
            transaction.execute_batch("ALTER TABLE agent_session ADD COLUMN cwd TEXT;")?;
        }
        transaction.execute_batch(SCHEMA_V43_CWD_SWITCH)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 43)?;
        transaction.commit()?;
        Ok(())
    }

    /// v44：增量建立 `agent_hook_event` 表与索引，支持 Hook 卡片持久化与上下文回放。
    fn migrate_v44_hook_event(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V44_HOOK_EVENT)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 44)?;
        transaction.commit()?;
        Ok(())
    }

    /// v45：为 `agent_hook_event` 增加 `message_id` 与 `step_position`，支持轮内 Hook 内联排序。
    fn migrate_v45_hook_event_anchor(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_hook_event", "message_id")? {
            transaction.execute_batch(SCHEMA_V45_HOOK_EVENT_ANCHOR)?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 45)?;
        transaction.commit()?;
        Ok(())
    }

    /// v46：为 `agent_hook_event` 增加 `detail_json`，保存卡片展示元数据与工具锚点。
    fn migrate_v46_hook_event_detail(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_hook_event", "detail_json")? {
            transaction.execute_batch(SCHEMA_V46_HOOK_EVENT_DETAIL)?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 46)?;
        transaction.commit()?;
        Ok(())
    }

    /// v41：重建消息附件表，加入 `mcp` / `subagent` / `external` kind。
    ///
    /// 关闭外键后重建（同 v20），行数与外键一致性在事务内校验，失败不推进版本。
    fn rebuild_attachment_with_mention_kinds(&mut self) -> Result<()> {
        self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let result = (|| -> Result<()> {
            let transaction = self.write_transaction()?;
            let before: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM agent_message_attachment",
                [],
                |row| row.get(0),
            )?;
            transaction.execute_batch(SCHEMA_V41_ATTACHMENT)?;
            let after: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM agent_message_attachment",
                [],
                |row| row.get(0),
            )?;
            if before != after {
                return Err(DbError::ForeignKeyViolation);
            }
            ensure_no_foreign_key_violation(&transaction)?;
            transaction.pragma_update(None, "user_version", 41)?;
            transaction.commit()?;
            Ok(())
        })();
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        result
    }

    /// v40：为 `agent_session` 增量增加 `entry_mode` 列（`native` / `hybrid`），
    /// 并把已有 `agent_external_run` 记录的旧会话自动回填为 `hybrid`（幂等安全）。
    fn migrate_v40_session_entry_mode(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_session", "entry_mode")? {
            transaction.execute_batch(
                "ALTER TABLE agent_session
                 ADD COLUMN entry_mode TEXT NOT NULL DEFAULT 'native'
                 CHECK (entry_mode IN ('native', 'hybrid'));",
            )?;
        }
        transaction.execute_batch(
            "UPDATE agent_session
             SET entry_mode = 'hybrid'
             WHERE source = 'native'
               AND external_id IN (SELECT DISTINCT parent_session_id FROM agent_external_run);",
        )?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 40)?;
        transaction.commit()?;
        Ok(())
    }

    /// v39：新增 Hybrid 外部 Agent 运行实例表 `agent_external_run`（只增表，幂等安全）。
    fn migrate_v39_hybrid_external(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V39_HYBRID_EXTERNAL)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 39)?;
        transaction.commit()?;
        Ok(())
    }

    /// v38：为 `todo` 表增量增加 `workspace_key` 列（默认空串即 Global）并重建作用域级索引。
    fn migrate_v38_todo_workspace(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "todo", "workspace_key")? {
            transaction.execute_batch(
                "ALTER TABLE todo ADD COLUMN workspace_key TEXT NOT NULL DEFAULT '';",
            )?;
        }
        transaction.execute_batch(SCHEMA_V38_TODO_WORKSPACE_INDEXES)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 38)?;
        transaction.commit()?;
        Ok(())
    }

    /// v37：活跃工作区打开列表/Git 分组状态表，以及 `workspace_agent.terminal_agent_exited` 退出保留列。
    fn migrate_v37_active_ws_and_agent_exit(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V37_ACTIVE_WS_AND_AGENT_EXIT)?;
        if !column_exists(&transaction, "workspace_agent", "terminal_agent_exited")? {
            transaction.execute_batch(
                "ALTER TABLE workspace_agent
                 ADD COLUMN terminal_agent_exited INTEGER NOT NULL DEFAULT 0
                 CHECK (terminal_agent_exited IN (0, 1));",
            )?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 37)?;
        transaction.commit()?;
        Ok(())
    }

    /// v36：为 `workspace_prompt_page` 增量增加 Todo 绑定二元列（只增列，幂等安全）。
    fn migrate_v36_prompt_page_todo(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V4)?;
        if !column_exists(&transaction, "workspace_prompt_page", "todo_binding_kind")? {
            transaction.execute_batch(
                "ALTER TABLE workspace_prompt_page
                 ADD COLUMN todo_binding_kind TEXT
                 CHECK (todo_binding_kind IS NULL OR todo_binding_kind IN ('item', 'group'));",
            )?;
        }
        if !column_exists(&transaction, "workspace_prompt_page", "todo_binding_id")? {
            transaction.execute_batch(
                "ALTER TABLE workspace_prompt_page ADD COLUMN todo_binding_id TEXT;",
            )?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 36)?;
        transaction.commit()?;
        Ok(())
    }

    /// v35：工作区标签、窗格平铺与侧栏 Agent 持久化四表（只增表，幂等安全）。
    fn migrate_v35_workspace_layout(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V35_WORKSPACE_LAYOUT)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 35)?;
        transaction.commit()?;
        Ok(())
    }

    /// v30：compact 检查点增加 `kind`，区分上下文压缩与面板 `/report` 总结。
    ///
    /// 两者共用检查点表（sequence、revision、`/rewind` 删除语义一致），但只有
    /// `compact` 参与上下文装配；旧行默认 `compact`。
    fn migrate_v30_report_checkpoint(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_compact_checkpoint", "kind")? {
            transaction.execute_batch(
                "ALTER TABLE agent_compact_checkpoint
                     ADD COLUMN kind TEXT NOT NULL DEFAULT 'compact'
                     CHECK (kind IN ('compact', 'report'));",
            )?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 30)?;
        transaction.commit()?;
        Ok(())
    }

    /// v29：子 agent 输入行新增 `notify_parent`，区分人类私聊与需要汇报主 agent 的追问。
    ///
    /// 旧库默认 1（沿用原来的自动汇报语义）；面板私聊写入 0，结算时不生成逐轮报告。
    fn migrate_v29_private_followup(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_subagent_input", "notify_parent")? {
            transaction.execute_batch(
                "ALTER TABLE agent_subagent_input ADD COLUMN notify_parent INTEGER NOT NULL DEFAULT 1
                 CHECK (notify_parent IN (0, 1));",
            )?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 29)?;
        transaction.commit()?;
        Ok(())
    }

    /// v31：会话沙箱模式覆盖 + 会话级审批规则（只增列/表）。
    fn migrate_v31_sandbox(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_session", "sandbox_mode")? {
            transaction.execute_batch("ALTER TABLE agent_session ADD COLUMN sandbox_mode TEXT;")?;
        }
        transaction.execute_batch(
            r#"CREATE TABLE IF NOT EXISTS agent_session_sandbox_rule (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
                   kind TEXT NOT NULL CHECK (kind IN ('exact', 'prefix')),
                   prefix_json TEXT NOT NULL,
                   created_at_ms INTEGER NOT NULL,
                   UNIQUE(session_id, kind, prefix_json)
               );
               CREATE INDEX IF NOT EXISTS idx_agent_session_sandbox_rule_session
                   ON agent_session_sandbox_rule(session_id);"#,
        )?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 31)?;
        transaction.commit()?;
        Ok(())
    }

    /// v32：会话中途沙箱权限切换记录表（只增表）。
    fn migrate_v32_permission_switch(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V32_PERMISSION_SWITCH)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 32)?;
        transaction.commit()?;
        Ok(())
    }

    /// v34：整轮吞吐统计与稳定上下文回放。
    ///
    /// - `agent_message` 增加整轮输出 token、纯生成耗时、墙钟耗时与用户轮上下文快照；
    /// - `agent_tool_call` 增加模型可见结果文本，保证同轮采样与历史回放逐字节一致。
    ///
    /// 全部为可空列（旧行保持 NULL），纯 `ALTER TABLE` 不重建表，旧库升级无数据搬迁。
    fn migrate_v34_turn_metrics(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        for (table, column, definition) in [
            (
                "agent_message",
                "turn_output_tokens",
                "INTEGER CHECK (turn_output_tokens >= 0)",
            ),
            (
                "agent_message",
                "decode_ms",
                "INTEGER CHECK (decode_ms >= 0)",
            ),
            (
                "agent_message",
                "turn_duration_ms",
                "INTEGER CHECK (turn_duration_ms >= 0)",
            ),
            ("agent_message", "turn_context", "TEXT"),
            ("agent_tool_call", "model_output", "TEXT"),
        ] {
            if !column_exists(&transaction, table, column)? {
                transaction.execute_batch(&format!(
                    "ALTER TABLE {table} ADD COLUMN {column} {definition};"
                ))?;
            }
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 34)?;
        transaction.commit()?;
        Ok(())
    }

    /// v33：合并兜底——补齐被独立分支标到 v31/v32、却缺少 dev v30 列的库。
    ///
    /// `v30` 与 `v31/v32` 曾分别在不同分支推进：先升到 v31/v32 的库会跳过
    /// `version < 30` 检查，导致 `agent_compact_checkpoint.kind` 永久缺失。
    /// 本迁移对三类结构全部做幂等检查，保证工作树库与 dev 库并轨后一致。
    fn migrate_v33_merge_gate(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_compact_checkpoint", "kind")? {
            transaction.execute_batch(
                "ALTER TABLE agent_compact_checkpoint
                     ADD COLUMN kind TEXT NOT NULL DEFAULT 'compact'
                     CHECK (kind IN ('compact', 'report'));",
            )?;
        }
        if !column_exists(&transaction, "agent_session", "sandbox_mode")? {
            transaction.execute_batch("ALTER TABLE agent_session ADD COLUMN sandbox_mode TEXT;")?;
        }
        transaction.execute_batch(
            r#"CREATE TABLE IF NOT EXISTS agent_session_sandbox_rule (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
                   kind TEXT NOT NULL CHECK (kind IN ('exact', 'prefix')),
                   prefix_json TEXT NOT NULL,
                   created_at_ms INTEGER NOT NULL,
                   UNIQUE(session_id, kind, prefix_json)
               );
               CREATE INDEX IF NOT EXISTS idx_agent_session_sandbox_rule_session
                   ON agent_session_sandbox_rule(session_id);"#,
        )?;
        transaction.execute_batch(SCHEMA_V32_PERMISSION_SWITCH)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 33)?;
        transaction.commit()?;
        Ok(())
    }

    /// v28：会话 `source` 增加 `btw`，并建立旁路问答的主 QA/批次/回答者关联表。
    ///
    /// `agent_session` 的 CHECK 只能靠整表重建修改，因此关闭外键后在独立事务内完成
    /// 复制、行数校验与索引恢复；任一步失败整体回滚，版本停在 27，下次打开重试。
    fn migrate_v28_btw(&mut self) -> Result<()> {
        self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let result = (|| -> Result<()> {
            let transaction = self.write_transaction()?;
            // 合成/回退的旧库可能停在 v14 但缺少 revision 列（v12 未执行）；先补齐再复制。
            if !column_exists(&transaction, "agent_session", "revision")? {
                transaction.execute_batch(
                    "ALTER TABLE agent_session ADD COLUMN revision INTEGER NOT NULL DEFAULT 0
                     CHECK (revision >= 0);",
                )?;
            }
            let before: i64 =
                transaction
                    .query_row("SELECT COUNT(*) FROM agent_session", [], |row| row.get(0))?;
            transaction.execute_batch(SCHEMA_V28_BTW)?;
            let after: i64 =
                transaction
                    .query_row("SELECT COUNT(*) FROM agent_session", [], |row| row.get(0))?;
            if before != after {
                return Err(DbError::ForeignKeyViolation);
            }
            ensure_no_foreign_key_violation(&transaction)?;
            transaction.pragma_update(None, "user_version", 28)?;
            transaction.commit()?;
            Ok(())
        })();
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        result
    }

    /// v27：`todo` 表新增可空列 `group_id`（同组待办共享稳定组 ID，独立待办为 NULL）及按日组索引。
    ///
    /// 兼容并行开发期曾将 v26 用于 `todo.group_id` 的旧工作区库：幂等确保 `usage_log` 表亦已补齐。
    fn migrate_v27_todo_group(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V26)?;
        if !column_exists(&transaction, "todo", "group_id")? {
            transaction.execute_batch("ALTER TABLE todo ADD COLUMN group_id TEXT;")?;
        }
        transaction.execute_batch(SCHEMA_V27_TODO_GROUP)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 27)?;
        transaction.commit()?;
        Ok(())
    }

    /// v26：新增模型调用统计流水表 `usage_log` 及历史 `agent_message` 幂等回填。
    fn migrate_v26_usage_log(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V26)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 26)?;
        transaction.commit()?;
        Ok(())
    }

    /// v25：每条 assistant 消息的回顾表（消息删除时级联清理），并清理旧版遗留的已撤销 compact 行。
    fn migrate_v25_recap(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V25_RECAP)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 25)?;
        transaction.commit()?;
        Ok(())
    }

    /// v24：持久化历史列表隐藏路径；旧库与新建库都幂等建表。
    fn migrate_v24_workspace_hidden(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V24)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 24)?;
        transaction.commit()?;
        Ok(())
    }

    /// v23：工作区全局展示顺序列 `position`。
    ///
    /// 旧库按当时的历史顺序（`updated_at DESC, id DESC`）回填，升级后列表不跳序；
    /// 新库由 `SCHEMA` 直接建出该列，回填 0 行。拖拽排序后续写回为 0..n 的连续值。
    fn migrate_v23_workspace_position(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "workspace", "position")? {
            transaction.execute_batch(
                "ALTER TABLE workspace ADD COLUMN position INTEGER NOT NULL DEFAULT 0;",
            )?;
            transaction.execute_batch(
                r#"UPDATE workspace SET position = (
                       SELECT COUNT(*) FROM workspace AS newer
                       WHERE newer.updated_at > workspace.updated_at
                          OR (newer.updated_at = workspace.updated_at AND newer.id > workspace.id)
                   );"#,
            )?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 23)?;
        transaction.commit()?;
        Ok(())
    }

    /// v22：创建会话中途模型切换时间线表 `agent_model_switch`。
    fn migrate_v22_model_switch(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V22_MODEL_SWITCH)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 22)?;
        transaction.commit()?;
        Ok(())
    }

    /// v21：todo 表扩展日期与优先级字段（`entry_date`, `priority`, `completed_date`），
    /// 并将唯一位置索引从全局 `(position)` 升级为按日 `(entry_date, position)`。
    fn migrate_v21_todo_schedule(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "todo", "entry_date")? {
            transaction.execute_batch(
                "ALTER TABLE todo ADD COLUMN entry_date TEXT NOT NULL DEFAULT '';",
            )?;
        }
        if !column_exists(&transaction, "todo", "priority")? {
            transaction.execute_batch(
                "ALTER TABLE todo ADD COLUMN priority TEXT NOT NULL DEFAULT 'P1';",
            )?;
        }
        if !column_exists(&transaction, "todo", "completed_date")? {
            transaction.execute_batch("ALTER TABLE todo ADD COLUMN completed_date TEXT;")?;
        }
        let today = super::todo::today_date();
        transaction.execute(
            "UPDATE todo SET entry_date = ?1 WHERE entry_date = ''",
            params![today.as_str()],
        )?;
        transaction.execute(
            "UPDATE todo SET completed_date = entry_date WHERE status = 'done' AND completed_date IS NULL",
            [],
        )?;
        transaction.execute_batch(SCHEMA_V21_TODO_INDEXES)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 21)?;
        transaction.commit()?;
        Ok(())
    }

    /// v20：重建消息附件表，加入 `skill` kind。
    ///
    /// 关闭外键后重建（`DROP TABLE` 在打开外键时会级联删除消息），
    /// 行数与索引在事务内校验，失败不推进版本。
    fn rebuild_attachment_with_skill_kind(&mut self) -> Result<()> {
        self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let result = (|| -> Result<()> {
            let transaction = self.write_transaction()?;
            let before: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM agent_message_attachment",
                [],
                |row| row.get(0),
            )?;
            transaction.execute_batch(SCHEMA_V20_ATTACHMENT)?;
            let after: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM agent_message_attachment",
                [],
                |row| row.get(0),
            )?;
            if before != after {
                return Err(DbError::ForeignKeyViolation);
            }
            ensure_no_foreign_key_violation(&transaction)?;
            transaction.pragma_update(None, "user_version", 20)?;
            transaction.commit()?;
            Ok(())
        })();
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        result
    }

    /// v13：会话模型三列可空 + 消息 kind/命令 JSON。
    ///
    /// 重建 `agent_session` 时关闭外键（否则 DROP 会级联清空消息、工具与进程），
    /// 完成后自检外键并在同一事务内把版本推到当前值；失败保持 v12 便于重试。
    fn migrate_v13(&mut self) -> Result<()> {
        self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let result = (|| -> Result<()> {
            let transaction = self.write_transaction()?;
            // 旧 shell v12 库没有 revision 列（该分支的 v12 早于 rewind 合并）。
            // 必须先补列：下面的整表重建会 `SELECT revision FROM agent_session`。
            if !column_exists(&transaction, "agent_session", "revision")? {
                transaction.execute_batch(
                    "ALTER TABLE agent_session ADD COLUMN revision INTEGER NOT NULL DEFAULT 0
                     CHECK (revision >= 0);",
                )?;
            }
            // 已升级到 v28 的库被测试/回退到低版本时，BTW 触发器仍指向 agent_session；
            // 重建前必须先移除，否则 `DROP TABLE agent_session` 会因触发器校验失败。
            transaction.execute_batch("DROP TRIGGER IF EXISTS trg_btw_thread_delete_child;")?;
            if session_model_not_null(&transaction)? {
                transaction.execute_batch(SCHEMA_V13_SESSION)?;
            }
            if !column_exists(&transaction, "agent_message", "kind")? {
                transaction.execute_batch(
                    "ALTER TABLE agent_message
                         ADD COLUMN kind TEXT NOT NULL DEFAULT 'chat'
                         CHECK (kind IN ('chat', 'user_shell'));",
                )?;
            }
            if !column_exists(&transaction, "agent_message", "user_shell_json")? {
                transaction
                    .execute_batch("ALTER TABLE agent_message ADD COLUMN user_shell_json TEXT;")?;
            }
            ensure_no_foreign_key_violation(&transaction)?;
            // 只推进到 13：后续分支失败时不能让库看起来已是当前版本。
            transaction.pragma_update(None, "user_version", 13)?;
            transaction.commit()?;
            Ok(())
        })();
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        result
    }

    /// v5：重建 `workspace_prompt` 去 `status` 列（页表外键指向重建后的同名表）。
    ///
    /// `DROP TABLE` 在打开外键时会级联清空页表，因此重建必须在关闭外键的
    /// 独立事务内完成；失败不推进版本，下次打开会重试（结构幂等）。
    fn rebuild_prompt_without_status(&mut self) -> Result<()> {
        self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let result = (|| -> Result<()> {
            let transaction = self.write_transaction()?;
            transaction.execute_batch(SCHEMA_V5_PROMPT)?;
            ensure_no_foreign_key_violation(&transaction)?;
            transaction.commit()?;
            Ok(())
        })();
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        result
    }
}

/// v9 迁移主体：补 `completed_at_ms`、回填历史思考完成时刻、重建工具调用表。
///
/// 调用方已开启事务，本函数不再提交；任一步失败由外层回滚，`user_version` 与旧数据不变。
fn migrate_v9(transaction: &Connection) -> Result<()> {
    if !column_exists(transaction, "agent_message_part", "completed_at_ms")? {
        transaction
            .execute_batch("ALTER TABLE agent_message_part ADD COLUMN completed_at_ms INTEGER;")?;
    }
    // 已终态消息的思考块：以最后增量时刻为准，缺失时用消息完成时刻。
    // streaming 消息的思考块留给启动恢复路径（`recover_interrupted_streams`）补齐。
    transaction.execute_batch(
        r#"UPDATE agent_message_part
           SET completed_at_ms = COALESCE(
                   ended_at_ms,
                   (SELECT m.completed_at_ms FROM agent_message m
                    WHERE m.external_id = agent_message_part.message_id))
           WHERE kind = 'reasoning' AND completed_at_ms IS NULL
             AND message_id IN (SELECT external_id FROM agent_message WHERE status <> 'streaming');"#,
    )?;
    let before: i64 =
        transaction.query_row("SELECT COUNT(*) FROM agent_tool_call", [], |row| row.get(0))?;
    transaction.execute_batch(SCHEMA_V9_TOOL_CALL_CREATE)?;
    let after: i64 =
        transaction.query_row("SELECT COUNT(*) FROM agent_tool_call_v9", [], |row| {
            row.get(0)
        })?;
    if before != after {
        return Err(DbError::ForeignKeyViolation);
    }
    ensure_no_foreign_key_violation(transaction)?;
    transaction.execute_batch(SCHEMA_V9_TOOL_CALL_FINISH)?;
    Ok(())
}

/// 外键自检：重建/搬运后不允许悬空引用。
fn ensure_no_foreign_key_violation(connection: &Connection) -> Result<()> {
    let violations: i64 =
        connection.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })?;
    if violations != 0 {
        return Err(DbError::ForeignKeyViolation);
    }
    Ok(())
}

/// `agent_session.model_provider` 是否仍带 NOT NULL（需要 v12 重建）。
///
/// 表不存在（全新库尚未建表）时返回 false：建表后由同一套列检查补齐。
fn session_model_not_null(connection: &Connection) -> Result<bool> {
    let mut statement = connection.prepare("PRAGMA table_info(agent_session)")?;
    let mut rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(1)?, row.get::<_, i64>(3)?))
    })?;
    Ok(rows.any(|row| row.is_ok_and(|(name, not_null)| name == "model_provider" && not_null == 1)))
}

/// 表是否已有指定列（`PRAGMA table_info`）；仅迁移期使用。
fn column_exists(connection: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut names = statement.query_map([], |row| row.get::<_, String>(1))?;
    Ok(names.any(|name| name.is_ok_and(|name| name == column)))
}

#[cfg(test)]
mod tests;
