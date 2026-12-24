use std::collections::HashMap;

use chrono::{Local, TimeZone};
use prost_types::Timestamp;
use warp_multi_agent_api as api;
use warp_terminal::model::BlockIndex;

use super::{find_block_indices_for_exchange_timestamps, prepare_conversation_block_restoration};
use crate::AIConversationId;
use crate::ai::agent::conversation::AIConversation;
use crate::ai::blocklist::SerializedBlockListItem;
use crate::terminal::TerminalModel;
use crate::terminal::view::ConversationRestorationInNewPaneType;
use crate::test_util::ai_agent_tasks::{
    create_api_subtask, create_api_task, create_subagent_tool_call_message,
};

/// Helper: create a `DateTime<Local>` from a unix timestamp in seconds.
fn ts(secs: i64) -> chrono::DateTime<Local> {
    Local.timestamp_opt(secs, 0).unwrap()
}

fn bi(idx: usize) -> BlockIndex {
    BlockIndex::from(idx)
}

// ── All blocks in increasing timestamp order ──────────────────────────

#[test]
fn sorted_blocks_exchange_before_all_blocks() {
    // Exchange at t=1, blocks at t=10, t=20, t=30.
    // Should find the first block (t=10).
    let blocks = vec![(bi(0), ts(10)), (bi(1), ts(20)), (bi(2), ts(30))];
    let exchanges = vec![ts(1)];

    let result = find_block_indices_for_exchange_timestamps(&blocks, &exchanges);

    assert_eq!(result, vec![Some(bi(0))]);
}

#[test]
fn sorted_blocks_exchange_between_blocks() {
    // Exchange at t=15, blocks at t=10, t=20, t=30.
    // Should find t=20 (first block >= exchange).
    let blocks = vec![(bi(0), ts(10)), (bi(1), ts(20)), (bi(2), ts(30))];
    let exchanges = vec![ts(15)];

    let result = find_block_indices_for_exchange_timestamps(&blocks, &exchanges);

    assert_eq!(result, vec![Some(bi(1))]);
}

#[test]
fn sorted_blocks_exchange_equal_to_block() {
    // Exchange at t=20, blocks at t=10, t=20, t=30.
    // Should find t=20 (>= includes equality).
    let blocks = vec![(bi(0), ts(10)), (bi(1), ts(20)), (bi(2), ts(30))];
    let exchanges = vec![ts(20)];

    let result = find_block_indices_for_exchange_timestamps(&blocks, &exchanges);

    assert_eq!(result, vec![Some(bi(1))]);
}

#[test]
fn sorted_blocks_exchange_after_all_blocks() {
    // Exchange at t=100, blocks at t=10, t=20, t=30.
    // No block >= 100, should be None.
    let blocks = vec![(bi(0), ts(10)), (bi(1), ts(20)), (bi(2), ts(30))];
    let exchanges = vec![ts(100)];

    let result = find_block_indices_for_exchange_timestamps(&blocks, &exchanges);

    assert_eq!(result, vec![None]);
}

#[test]
fn sorted_blocks_multiple_exchanges() {
    // Blocks: t=10, t=20, t=30, t=40.
    // Exchanges: t=5 (→ bi(0)), t=15 (→ bi(1)), t=25 (→ bi(2)), t=35 (→ bi(3)), t=45 (→ None).
    let blocks = vec![
        (bi(0), ts(10)),
        (bi(1), ts(20)),
        (bi(2), ts(30)),
        (bi(3), ts(40)),
    ];
    let exchanges = vec![ts(5), ts(15), ts(25), ts(35), ts(45)];

    let result = find_block_indices_for_exchange_timestamps(&blocks, &exchanges);

    assert_eq!(
        result,
        vec![Some(bi(0)), Some(bi(1)), Some(bi(2)), Some(bi(3)), None]
    );
}

// ── Sorted tail appended after prefix ─────────────────────────────────
// Simulate restore_conversation_after_view_creation: the terminal already
// has blocks (the prefix), then insert_restored_block appends the
// conversation's command blocks as a sorted tail.
// Prefix: [t=40 @0, t=50 @1]  (pre-existing terminal blocks)
// Tail:   [t=10 @2, t=30 @3]  (conversation blocks, sorted)
//
// The search should only match against the tail. The backwards iteration
// with break stops at the boundary so prefix blocks are never considered.

#[test]
fn sorted_tail_exchange_before_tail() {
    // Exchange at t=5: all tail blocks are >= 5; smallest is t=10 @2.
    let blocks = vec![
        (bi(0), ts(40)),
        (bi(1), ts(50)),
        (bi(2), ts(10)),
        (bi(3), ts(30)),
    ];
    let result = find_block_indices_for_exchange_timestamps(&blocks, &[ts(5)]);
    assert_eq!(result, vec![Some(bi(2))]);
}

#[test]
fn sorted_tail_exchange_between_tail_blocks() {
    // Exchange at t=15: t=30 @3 >= 15 (best), t=10 @2 < 15 → break.
    let blocks = vec![
        (bi(0), ts(40)),
        (bi(1), ts(50)),
        (bi(2), ts(10)),
        (bi(3), ts(30)),
    ];
    let result = find_block_indices_for_exchange_timestamps(&blocks, &[ts(15)]);
    assert_eq!(result, vec![Some(bi(3))]);
}

#[test]
fn sorted_tail_exchange_after_tail() {
    // Exchange at t=35: t=30 @3 < 35 → break immediately.
    // No tail block matches, so None (AI block appended at end).
    // Prefix blocks t=40, t=50 are intentionally not considered.
    let blocks = vec![
        (bi(0), ts(40)),
        (bi(1), ts(50)),
        (bi(2), ts(10)),
        (bi(3), ts(30)),
    ];
    let result = find_block_indices_for_exchange_timestamps(&blocks, &[ts(35)]);
    assert_eq!(result, vec![None]);
}

#[test]
fn sorted_tail_exchange_equals_tail_block() {
    // Exchange at t=10: t=30 @3 >= 10 (best), t=10 @2 >= 10 (better, 10 < 30) → best = @2.
    // t=50 @1… never reached because next step would be t=50 which is still >= 10,
    // but we already found t=10 which is the exact match.
    let blocks = vec![
        (bi(0), ts(40)),
        (bi(1), ts(50)),
        (bi(2), ts(10)),
        (bi(3), ts(30)),
    ];
    let result = find_block_indices_for_exchange_timestamps(&blocks, &[ts(10)]);
    assert_eq!(result, vec![Some(bi(2))]);
}

#[test]
fn sorted_tail_equal_timestamps_pick_first_inserted_block() {
    // When restored commands fall back to the same exchange/message timestamp,
    // insert the AI block before the first command from that exchange.
    let blocks = vec![
        (bi(0), ts(40)),
        (bi(1), ts(50)),
        (bi(2), ts(10)),
        (bi(3), ts(10)),
    ];
    let result = find_block_indices_for_exchange_timestamps(&blocks, &[ts(10)]);
    assert_eq!(result, vec![Some(bi(2))]);
}

#[test]
fn sorted_tail_multiple_exchanges() {
    // Prefix: [t=40 @0, t=50 @1], Tail: [t=10 @2, t=30 @3]
    let blocks = vec![
        (bi(0), ts(40)),
        (bi(1), ts(50)),
        (bi(2), ts(10)),
        (bi(3), ts(30)),
    ];
    let exchanges = vec![ts(5), ts(15), ts(35), ts(45), ts(55)];
    let result = find_block_indices_for_exchange_timestamps(&blocks, &exchanges);

    assert_eq!(
        result,
        vec![
            Some(bi(2)), // t=10 (first tail block)
            Some(bi(3)), // t=30
            None,        // past tail, appended at end
            None,        // past tail
            None,        // past tail
        ]
    );
}

// ── Edge cases ────────────────────────────────────────────────────────

#[test]
fn empty_blocks_returns_none_for_all_exchanges() {
    let blocks: Vec<(BlockIndex, chrono::DateTime<Local>)> = vec![];
    let exchanges = vec![ts(10), ts(20)];

    let result = find_block_indices_for_exchange_timestamps(&blocks, &exchanges);

    assert_eq!(result, vec![None, None]);
}

#[test]
fn empty_exchanges_returns_empty() {
    let blocks = vec![(bi(0), ts(10))];
    let exchanges: Vec<chrono::DateTime<Local>> = vec![];

    let result = find_block_indices_for_exchange_timestamps(&blocks, &exchanges);

    assert!(result.is_empty());
}

#[test]
fn single_block_at_same_time_as_exchange() {
    let blocks = vec![(bi(0), ts(42))];
    let exchanges = vec![ts(42)];

    let result = find_block_indices_for_exchange_timestamps(&blocks, &exchanges);

    assert_eq!(result, vec![Some(bi(0))]);
}

// ── Forked conversation startup working directory ──────────────────────

/// Build a user query message that records `pwd` as its directory context, so
/// the restored exchange picks up that working directory.
fn user_query_with_pwd(id: &str, request_id: &str, query: &str, pwd: &str) -> api::Message {
    api::Message {
        fetched_memories: vec![],
        id: id.to_string(),
        task_id: "root-task".to_string(),
        server_message_data: String::new(),
        citations: vec![],
        message: Some(api::message::Message::UserQuery(api::message::UserQuery {
            query: query.to_string(),
            context: Some(api::InputContext {
                directory: Some(api::input_context::Directory {
                    pwd: pwd.to_string(),
                    home: String::new(),
                    pwd_file_symbols_indexed: false,
                }),
                ..Default::default()
            }),
            referenced_attachments: HashMap::new(),
            mode: None,
            intended_agent: Default::default(),
        })),
        request_id: request_id.to_string(),
        timestamp: None,
    }
}

fn agent_output(id: &str, request_id: &str) -> api::Message {
    api::Message {
        fetched_memories: vec![],
        id: id.to_string(),
        task_id: "root-task".to_string(),
        server_message_data: String::new(),
        citations: vec![],
        message: Some(api::message::Message::AgentOutput(
            api::message::AgentOutput {
                text: "Done".to_string(),
            },
        )),
        request_id: request_id.to_string(),
        timestamp: None,
    }
}

fn user_query_with_command(
    id: &str,
    exchange_start: i64,
    command_start: i64,
    command: &str,
) -> api::Message {
    let mut message = user_query_with_pwd(id, id, "resume", "/work");
    let Some(api::message::Message::UserQuery(query)) = &mut message.message else {
        unreachable!();
    };
    query.context.as_mut().unwrap().current_time = Some(Timestamp {
        seconds: exchange_start,
        nanos: 0,
    });
    query.referenced_attachments.insert(
        id.to_owned(),
        api::Attachment {
            value: Some(api::attachment::Value::ExecutedShellCommand(
                api::ExecutedShellCommand {
                    command_id: id.to_owned(),
                    command: command.to_owned(),
                    started_ts: Some(Timestamp {
                        seconds: command_start,
                        nanos: 0,
                    }),
                    finished_ts: Some(Timestamp {
                        seconds: command_start,
                        nanos: 0,
                    }),
                    ..Default::default()
                },
            )),
        },
    );
    message
}

#[test]
fn after_view_restore_batches_commands_and_excludes_unrelated_setup() {
    let mut model = TerminalModel::mock(None, None);
    let setup_index = model.block_list().active_block_index();
    model.simulate_block("setup", "");
    model
        .block_list_mut()
        .block_at_mut(setup_index)
        .unwrap()
        .override_start_ts(ts(7));
    let original_count = model.block_list().blocks().len();
    let conversation = AIConversation::new_restored(
        AIConversationId::new(),
        vec![create_api_task(
            "root-task",
            vec![
                user_query_with_command("first", 5, 10, "echo first"),
                agent_output("agent-first", "first"),
                user_query_with_command("second", 20, 30, "echo second"),
                agent_output("agent-second", "second"),
            ],
        )],
        None,
    )
    .unwrap();

    let exchanges =
        prepare_conversation_block_restoration(&conversation, &mut model).into_exchanges();

    assert_eq!(model.block_list().blocks().len() - original_count, 3);
    let commands: Vec<_> = exchanges
        .iter()
        .map(|exchange| {
            model
                .block_list()
                .block_at(exchange.command_block_index().unwrap())
                .unwrap()
                .command_to_string()
        })
        .collect();
    assert_eq!(commands, ["echo first", "echo second"]);
}

fn conversation_with_stable_cli_block(following_messages: Vec<api::Message>) -> AIConversation {
    let mut query = user_query_with_pwd("user", "request", "resume", "/work");
    let Some(api::message::Message::UserQuery(user_query)) = &mut query.message else {
        unreachable!();
    };
    user_query.context.as_mut().unwrap().current_time = Some(Timestamp {
        seconds: 5,
        nanos: 0,
    });
    let call = api::Message {
        id: "call".into(),
        task_id: "root-task".into(),
        request_id: "request".into(),
        timestamp: Some(Timestamp {
            seconds: 10,
            nanos: 0,
        }),
        message: Some(api::message::Message::ToolCall(api::message::ToolCall {
            tool_call_id: "shell".into(),
            tool: Some(api::message::tool_call::Tool::RunShellCommand(
                api::message::tool_call::RunShellCommand {
                    command: "ssh jump".into(),
                    ..Default::default()
                },
            )),
        })),
        ..Default::default()
    };
    let result = api::Message {
        id: "result".into(),
        task_id: "root-task".into(),
        request_id: "request".into(),
        timestamp: Some(Timestamp {
            seconds: 11,
            nanos: 0,
        }),
        message: Some(api::message::Message::ToolCallResult(
            api::message::ToolCallResult {
                tool_call_id: "shell".into(),
                result: Some(api::message::tool_call_result::Result::RunShellCommand(
                    api::RunShellCommandResult {
                        command: "ssh jump".into(),
                        result: Some(api::run_shell_command_result::Result::CommandFinished(
                            api::ShellCommandFinished {
                                command_id: "stable-cli-block".into(),
                                output: "history".into(),
                                ..Default::default()
                            },
                        )),
                        ..Default::default()
                    },
                )),
                // 恢复 exchange 使用最后一项输入的时间，避免落入无序消息时间戳回退。
                context: Some(api::InputContext {
                    current_time: Some(Timestamp {
                        seconds: 5,
                        nanos: 0,
                    }),
                    ..Default::default()
                }),
            },
        )),
        ..Default::default()
    };
    let mut child_call = create_subagent_tool_call_message(
        "child",
        "root-task",
        "child-task",
        Some(api::message::tool_call::subagent::Metadata::Cli(
            api::message::tool_call::subagent::CliSubagent {
                command_id: "stable-cli-block".into(),
            },
        )),
    );
    // 默认夹具的空 request_id 会切开 exchange；此调用属于同一次用户请求。
    child_call.request_id = "request".into();
    let mut messages = vec![
        query,
        call,
        result,
        child_call,
        agent_output("agent", "request"),
    ];
    messages.extend(following_messages);
    AIConversation::new_restored(
        AIConversationId::new(),
        vec![
            create_api_task("root-task", messages),
            create_api_subtask("child-task", "root-task", vec![]),
        ],
        None,
    )
    .unwrap()
}

#[test]
fn after_view_restore_keeps_preloaded_cli_block_for_exchange_placement() {
    let conversation = conversation_with_stable_cli_block(vec![]);
    let serialized = conversation.to_serialized_blocklist_items();
    let SerializedBlockListItem::Command { block } = &serialized[0];
    assert_eq!(block.id.as_str(), "stable-cli-block");
    let mut model = TerminalModel::mock(None, None);
    model.block_list_mut().insert_restored_block(block);
    let preloaded_index = model.block_list().block_index_for_id(&block.id).unwrap();
    let setup_index = model.block_list().active_block_index();
    model.simulate_block("unrelated setup", "");
    model
        .block_list_mut()
        .block_at_mut(setup_index)
        .unwrap()
        .override_start_ts(ts(7));
    let original_count = model.block_list().blocks().len();

    let exchanges =
        prepare_conversation_block_restoration(&conversation, &mut model).into_exchanges();

    assert_eq!(model.block_list().blocks().len(), original_count);
    assert_eq!(exchanges[0].command_block_index(), Some(preloaded_index));
    assert_eq!(
        model
            .block_list()
            .block_at(preloaded_index)
            .unwrap()
            .command_to_string(),
        "ssh jump"
    );
}

#[test]
fn after_view_restore_matches_interleaved_preloaded_and_earlier_commands() {
    // 后续消息引用时间更早的命令，使序列化顺序和实际追加顺序均与时间顺序不同。
    let conversation = conversation_with_stable_cli_block(vec![
        user_query_with_command("earlier", 1, 2, "echo earlier"),
        agent_output("agent-earlier", "earlier"),
    ]);
    let serialized = conversation.to_serialized_blocklist_items();
    assert_eq!(serialized.len(), 2);
    let SerializedBlockListItem::Command { block: preloaded } = &serialized[0];
    assert_eq!(preloaded.id.as_str(), "stable-cli-block");
    let mut model = TerminalModel::mock(None, None);
    model.block_list_mut().insert_restored_block(preloaded);
    let preloaded_index = model
        .block_list()
        .block_index_for_id(&preloaded.id)
        .unwrap();
    let original_count = model.block_list().blocks().len();

    let exchanges =
        prepare_conversation_block_restoration(&conversation, &mut model).into_exchanges();

    assert_eq!(model.block_list().blocks().len() - original_count, 2);
    assert_eq!(exchanges.len(), 2);
    // 展示顺序由 Task::new_restored_root 按开始时间排序，身份不能依赖原消息下标。
    let later_exchange = exchanges
        .iter()
        .find(|entry| {
            entry
                .exchange()
                .added_message_ids
                .iter()
                .any(|id| &**id == "user")
        })
        .expect("缺少原请求对应的 exchange");
    let earlier_exchange = exchanges
        .iter()
        .find(|entry| {
            entry
                .exchange()
                .added_message_ids
                .iter()
                .any(|id| &**id == "earlier")
        })
        .expect("缺少引用早期命令的 exchange");
    assert_eq!(later_exchange.exchange().start_time, ts(5));
    assert_eq!(earlier_exchange.exchange().start_time, ts(1));
    assert_eq!(later_exchange.command_block_index(), Some(preloaded_index));
    let earlier_index = earlier_exchange.command_block_index().unwrap();
    assert!(earlier_index > preloaded_index);
    let earlier = model.block_list().block_at(earlier_index).unwrap();
    assert_eq!(earlier.command_to_string(), "echo earlier");
    assert_eq!(earlier.start_ts(), Some(&ts(2)));
    assert_eq!(
        model
            .block_list()
            .block_at(preloaded_index)
            .unwrap()
            .start_ts(),
        Some(&ts(10))
    );
}

/// A restored conversation whose first exchange ran in `initial` and whose
/// latest exchange ran in `latest` (e.g. after the agent `cd`'d into a worktree).
fn conversation_with_dirs(initial: &str, latest: &str) -> AIConversation {
    let messages = vec![
        user_query_with_pwd("user-0", "request-0", "first", initial),
        agent_output("agent-0", "request-0"),
        user_query_with_pwd("user-1", "request-1", "second", latest),
        agent_output("agent-1", "request-1"),
    ];

    AIConversation::new_restored(
        AIConversationId::new(),
        vec![api::Task {
            id: "root-task".to_string(),
            messages,
            dependencies: None,
            description: String::new(),
            summary: String::new(),
            server_data: String::new(),
        }],
        None,
    )
    .unwrap()
}

#[test]
fn conversation_tracks_initial_and_latest_working_directory() {
    let conversation = conversation_with_dirs("/home/user/code/warp", "/home/user/code/warp/wt");

    assert_eq!(
        conversation.initial_working_directory().as_deref(),
        Some("/home/user/code/warp"),
    );
    assert_eq!(
        conversation.current_working_directory().as_deref(),
        Some("/home/user/code/warp/wt"),
    );
}

#[test]
fn forked_startup_working_directory_uses_latest_directory() {
    let conversation = conversation_with_dirs("/home/user/code/warp", "/home/user/code/warp/wt");

    let restoration = ConversationRestorationInNewPaneType::Forked {
        conversation,
        has_initial_query: false,
    };

    // Regression: forking must start the new pane in the conversation's *latest*
    // working directory, not the directory it was originally started in.
    assert_eq!(
        restoration.startup_working_directory().as_deref(),
        Some("/home/user/code/warp/wt"),
    );
    // The initial working directory getter still returns the original directory.
    assert_eq!(
        restoration.initial_working_directory().as_deref(),
        Some("/home/user/code/warp"),
    );
}
