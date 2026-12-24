use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use warp::features::FeatureFlag;
use warp::integration_testing::agent_mode::{
    BATCH_RESTORATION_COMMANDS, BATCH_RESTORATION_TASK_ID, BATCH_RESTORATION_TOKEN,
    restore_batch_conversation_fixture,
};
use warp::integration_testing::persistence::{PersistenceScope, database_file_path_for_scope};
use warp::integration_testing::step::new_step_with_default_assertions;
use warp::integration_testing::terminal::util::ExpectedExitStatus;
use warp::integration_testing::terminal::{
    clear_blocklist_to_remove_bootstrapped_blocks, execute_command_for_single_terminal_in_tab,
    wait_until_bootstrapped_single_pane_for_tab,
};
use warp::integration_testing::view_getters::single_terminal_view_for_tab;
use warpui_core::integration::{ARTIFACTS_DIR_ENV_VAR, AssertionOutcome, TestStep};
use warpui_core::{async_assert, async_assert_eq};

use crate::Builder;

const TEST_NAME: &str = "test_agent_batch_restoration_continues_shell";
const LIVE_COMMAND: &str = "echo live-after-restoration";

/// 真实窗口验收历史批量恢复与 PTY 继续执行，并保存可供 TUI --resume 的隔离数据库。
pub fn test_agent_batch_restoration_continues_shell() -> Builder {
    FeatureFlag::AgentView.set_enabled(true);
    Builder::new()
        .use_tmp_filesystem_for_test_root_directory()
        .with_real_display()
        .with_step(wait_until_bootstrapped_single_pane_for_tab(0))
        .with_step(clear_blocklist_to_remove_bootstrapped_blocks())
        .with_step(restore_batch_conversation_fixture())
        .with_step(assert_command_blocks(false).add_named_assertion(
            "历史命令没有重新成为待附加上下文",
            |app, window_id| {
                let terminal = single_terminal_view_for_tab(app, window_id, 0);
                terminal.read(app, |view, ctx| {
                    let context = view.ai_context_model().as_ref(ctx);
                    async_assert!(context.pending_context_block_ids().is_empty())
                })
            },
        ))
        .with_step(
            TestStep::new("等待合成历史由生产 writer 落盘").add_named_assertion(
                "SQLite 中存在带本地恢复标识的合成任务",
                |_, _| match persisted_fixture_exists() {
                    Ok(persisted) => async_assert!(persisted),
                    Err(error) => AssertionOutcome::failure(format!("读取隔离历史失败: {error:#}")),
                },
            ),
        )
        .with_step(execute_command_for_single_terminal_in_tab(
            0,
            LIVE_COMMAND.to_owned(),
            ExpectedExitStatus::Success,
            "live-after-restoration".to_owned(),
        ))
        .with_step(assert_command_blocks(true))
        .with_step(
            TestStep::new("截取恢复后的窗口并导出 TUI 历史快照")
                .with_take_screenshot("agent_batch_restoration.png")
                .with_action(|_, _, _| {
                    let root = std::env::var_os(ARTIFACTS_DIR_ENV_VAR)
                        .map(PathBuf::from)
                        .unwrap_or_else(|| {
                            std::env::temp_dir().join("warp_integration_test_artifacts")
                        })
                        .join(TEST_NAME);
                    std::fs::create_dir_all(&root).expect("应能创建测试产物目录");
                    let snapshot =
                        root.join(format!("resume-fixture-{}.sqlite", std::process::id()));
                    // VACUUM INTO 读取一致快照，不能直接复制仍有 WAL writer 的源数据库。
                    diesel::sql_query("VACUUM INTO ?")
                        .bind::<Text, _>(snapshot.to_string_lossy().into_owned())
                        .execute(&mut isolated_database().expect("应能打开隔离测试数据库"))
                        .expect("应能导出完整 SQLite 快照");
                    log::info!(
                        "TUI resume fixture: {}; token: {BATCH_RESTORATION_TOKEN}",
                        snapshot.display()
                    );
                }),
        )
}

fn assert_command_blocks(include_live_command: bool) -> TestStep {
    new_step_with_default_assertions("检查恢复后的命令数量、顺序和输出").add_named_assertion(
        "命令块没有丢失、乱序或重复",
        move |app, window_id| {
            let terminal = single_terminal_view_for_tab(app, window_id, 0);
            let actual = terminal.read(app, |view, _| {
                let model = view.model.lock();
                model
                    .block_list()
                    .blocks()
                    .iter()
                    .filter_map(|block| {
                        let command = block.command_to_string();
                        (!command.is_empty())
                            .then(|| (command, block.output_to_string().trim().to_owned()))
                    })
                    .collect::<Vec<_>>()
            });
            let mut expected = BATCH_RESTORATION_COMMANDS
                .iter()
                .map(|command| {
                    (
                        command.to_string(),
                        command.trim_start_matches("echo ").to_owned(),
                    )
                })
                .collect::<Vec<_>>();
            if include_live_command {
                expected.push((LIVE_COMMAND.to_owned(), "live-after-restoration".to_owned()));
            }
            async_assert_eq!(actual, expected)
        },
    )
}

#[derive(QueryableByName)]
struct PersistedFixture {
    #[diesel(sql_type = Text)]
    conversation_data: String,
    #[diesel(sql_type = BigInt)]
    task_bytes: i64,
}

fn persisted_fixture_exists() -> Result<bool> {
    let rows = diesel::sql_query(
        "SELECT c.conversation_data, length(t.task) AS task_bytes \
         FROM agent_conversations c JOIN agent_tasks t ON c.conversation_id = t.conversation_id \
         WHERE t.task_id = ?",
    )
    .bind::<Text, _>(BATCH_RESTORATION_TASK_ID)
    .load::<PersistedFixture>(&mut isolated_database()?)?;
    let [row] = rows.as_slice() else {
        return Ok(false);
    };
    let metadata: serde_json::Value = serde_json::from_str(&row.conversation_data)?;
    Ok(row.task_bytes > 0 && metadata["server_conversation_token"] == BATCH_RESTORATION_TOKEN)
}

fn isolated_database() -> Result<SqliteConnection> {
    let database = database_file_path_for_scope(&PersistenceScope::App);
    let test_home = PathBuf::from(std::env::var_os("HOME").context("缺少隔离测试 HOME")?);
    ensure!(
        database.starts_with(&test_home),
        "数据库必须位于隔离测试 HOME 内"
    );
    ensure!(database.is_file(), "测试数据库尚未创建");
    SqliteConnection::establish(database.to_str().context("测试数据库路径必须是 UTF-8")?)
        .context("无法连接隔离测试数据库")
}
