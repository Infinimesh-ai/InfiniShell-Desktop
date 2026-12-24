use std::time::{Duration, UNIX_EPOCH};

use warp_multi_agent_api as api;
use warpui::SingletonEntity;
use warpui::integration::TestStep;

use crate::ai::blocklist::BlocklistAIHistoryModel;
use crate::integration_testing::step::new_step_with_default_assertions;
use crate::integration_testing::view_getters::single_terminal_view_for_tab;

pub const BATCH_RESTORATION_TASK_ID: &str = "batch-restoration-fixture-task";
pub const BATCH_RESTORATION_TOKEN: &str = "b47c0000-0000-4000-8000-000000000003";
pub const BATCH_RESTORATION_COMMANDS: [&str; 3] = [
    "echo restored-first",
    "echo restored-second",
    "echo restored-third",
];

/// 仅用合成消息经过真实历史恢复入口，再由生产 writer 持久化本地恢复标识。
pub fn restore_batch_conversation_fixture() -> TestStep {
    new_step_with_default_assertions("恢复包含三个命令块的合成会话").with_action(
        |app, window_id, _| {
            let terminal = single_terminal_view_for_tab(app, window_id, 0);
            terminal.update(app, |view, ctx| {
                let directory = view.pwd().expect("测试终端应有工作目录");
                view.load_conversation_from_tasks(conversation_fixture(&directory), ctx);
                let conversation_id = view
                    .active_conversation_id(ctx)
                    .expect("恢复后应选中合成会话");
                BlocklistAIHistoryModel::handle(ctx).update(ctx, |history, ctx| {
                    history.set_server_conversation_token_for_conversation_and_persist(
                        conversation_id,
                        BATCH_RESTORATION_TOKEN.to_owned(),
                        ctx,
                    );
                });
            });
        },
    )
}

fn conversation_fixture(directory: &str) -> api::ConversationData {
    let mut messages = Vec::new();
    for (exchange, command_indices) in [[0], [1], [2]].into_iter().enumerate() {
        let request_id = format!("batch-restoration-request-{exchange}");
        let timestamp = UNIX_EPOCH + Duration::from_secs(1_700_000_005 + exchange as u64 * 10);
        let attachments = command_indices
            .into_iter()
            .map(|index| {
                let command_id = format!("batch-restoration-command-{index}");
                let started = UNIX_EPOCH + Duration::from_secs(1_700_000_010 + index as u64 * 10);
                (
                    command_id.clone(),
                    api::Attachment {
                        value: Some(api::attachment::Value::ExecutedShellCommand(
                            api::ExecutedShellCommand {
                                command_id,
                                command: BATCH_RESTORATION_COMMANDS[index].to_owned(),
                                output: format!(
                                    "{}\n",
                                    BATCH_RESTORATION_COMMANDS[index].trim_start_matches("echo ")
                                ),
                                exit_code: 0,
                                started_ts: Some(started.into()),
                                finished_ts: Some(started.into()),
                                ..Default::default()
                            },
                        )),
                    },
                )
            })
            .collect();
        messages.push(api::Message {
            id: format!("batch-restoration-query-{exchange}"),
            task_id: BATCH_RESTORATION_TASK_ID.to_owned(),
            request_id: request_id.clone(),
            timestamp: Some(timestamp.into()),
            message: Some(api::message::Message::UserQuery(api::message::UserQuery {
                query: format!("Inspect saved commands, exchange {}", exchange + 1),
                context: Some(api::InputContext {
                    current_time: Some(timestamp.into()),
                    directory: Some(api::input_context::Directory {
                        pwd: directory.to_owned(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                referenced_attachments: attachments,
                ..Default::default()
            })),
            ..Default::default()
        });
        messages.push(api::Message {
            id: format!("batch-restoration-output-{exchange}"),
            task_id: BATCH_RESTORATION_TASK_ID.to_owned(),
            request_id,
            message: Some(api::message::Message::AgentOutput(
                api::message::AgentOutput {
                    text: format!("Saved exchange {} restored locally.", exchange + 1),
                },
            )),
            ..Default::default()
        });
    }
    api::ConversationData {
        tasks: vec![api::Task {
            id: BATCH_RESTORATION_TASK_ID.to_owned(),
            messages,
            ..Default::default()
        }],
        ..Default::default()
    }
}
