use std::sync::Arc;

#[cfg(all(unix, feature = "local_tty"))]
use command::blocking::Command;
use parking_lot::{FairMutex, Mutex};
use warpui::App;

use super::*;
use crate::terminal::event_listener::ChannelEventListener;
use crate::terminal::model::StartCommandOutcome;
use crate::terminal::model::ansi::{Handler, PreexecValue};
use crate::terminal::model::session::Sessions;
#[cfg(all(unix, feature = "local_tty"))]
use crate::terminal::model::terminal_model::SubshellInitializationInfo;

#[derive(Clone, Default)]
struct TestEventLoopSender {
    messages: Arc<Mutex<Vec<Message>>>,
}

impl EventLoopSender for TestEventLoopSender {
    fn send(&self, message: Message) -> Result<(), EventLoopSendError> {
        self.messages.lock().push(message);
        Ok(())
    }
}

fn terminal_model() -> Arc<FairMutex<TerminalModel>> {
    Arc::new(FairMutex::new(TerminalModel::mock(
        None,
        Some(ChannelEventListener::new_for_test()),
    )))
}

#[test]
fn rejected_and_coalesced_starts_do_not_mutate_controller_or_write_bytes() {
    App::test((), |mut app| async move {
        let model = terminal_model();
        let (model_events_tx, model_events_rx) = async_channel::unbounded();
        let (_executor_command_tx, executor_command_rx) = async_channel::unbounded();
        let sessions = app.add_model(|_| Sessions::new_for_test());
        let model_events =
            app.add_model(|ctx| ModelEventDispatcher::new(model_events_rx, sessions.clone(), ctx));
        let line_editor_status =
            app.add_model(|ctx| LineEditorStatus::new(model_events.clone(), sessions.clone(), ctx));
        let sender = TestEventLoopSender::default();
        let controller = app.add_model(|ctx| {
            PtyController::new(
                sender.clone(),
                model_events,
                line_editor_status,
                sessions,
                executor_command_rx,
                model.clone(),
                ctx,
            )
        });
        controller.update(&mut app, |controller, _| {
            controller.pending_writes.push_back(PtyWrite::Bytes {
                bytes: b"existing-pending-write".to_vec().into(),
            });
        });

        assert_eq!(
            model.lock().start_command_execution(),
            StartCommandOutcome::Accepted
        );
        let coalesced = controller.update(&mut app, |controller, ctx| {
            controller.write_command(
                "coalesced",
                ShellType::Zsh,
                CommandExecutionSource::User,
                ctx,
            )
        });
        assert_eq!(coalesced, StartCommandOutcome::Coalesced);
        controller.read(&app, |controller, _| {
            assert!(!controller.is_user_command_executing);
            assert_eq!(controller.pending_writes.len(), 1);
        });
        assert!(sender.messages.lock().is_empty());

        model.lock().preexec(PreexecValue {
            command: "running".to_owned(),
            session_id: None,
        });
        let rejected = controller.update(&mut app, |controller, ctx| {
            controller.write_command(
                "rejected",
                ShellType::Zsh,
                CommandExecutionSource::User,
                ctx,
            )
        });
        assert_eq!(rejected, StartCommandOutcome::RejectedExecuting);
        controller.read(&app, |controller, _| {
            assert!(!controller.is_user_command_executing);
            assert_eq!(controller.pending_writes.len(), 1);
        });
        assert!(sender.messages.lock().is_empty());

        drop(model_events_tx);
    });
}

#[test]
fn rejected_queued_in_band_start_is_cancelled_without_writing_bytes() {
    App::test((), |mut app| async move {
        let model = terminal_model();
        model.lock().start_command_execution();
        model.lock().preexec(PreexecValue {
            command: "running".to_owned(),
            session_id: None,
        });

        let (model_events_tx, model_events_rx) = async_channel::unbounded();
        let (_executor_command_tx, executor_command_rx) = async_channel::unbounded();
        let sessions = app.add_model(|_| Sessions::new_for_test());
        let model_events =
            app.add_model(|ctx| ModelEventDispatcher::new(model_events_rx, sessions.clone(), ctx));
        let line_editor_status =
            app.add_model(|ctx| LineEditorStatus::new(model_events.clone(), sessions.clone(), ctx));
        let sender = TestEventLoopSender::default();
        let controller = app.add_model(|ctx| {
            PtyController::new(
                sender.clone(),
                model_events,
                line_editor_status.clone(),
                sessions,
                executor_command_rx,
                model.clone(),
                ctx,
            )
        });
        let (cancel_tx, cancel_rx) = async_channel::unbounded();

        controller.update(&mut app, |controller, ctx| {
            controller.queue_in_band_command(
                "rejected-in-band",
                ShellType::Zsh,
                "command-id".to_owned(),
                cancel_tx,
                ctx,
            );
            let write = controller
                .pending_writes
                .pop_front()
                .expect("The inactive line editor should leave the in-band command queued.");
            assert!(!controller.send_write_to_event_loop(write, ctx));
        });

        assert_eq!(
            cancel_rx
                .try_recv()
                .expect("The rejected in-band command should be cancelled.")
                .command_id,
            "command-id"
        );
        assert!(sender.messages.lock().is_empty());
        line_editor_status.read(&app, |line_editor_status, _| {
            assert!(!line_editor_status.is_line_editor_active());
        });
        drop(model_events_tx);
    });
}

#[cfg(all(unix, feature = "local_tty"))]
#[test]
fn bootstrap_pipe_only_serves_the_matching_local_login_once() {
    App::test((), |mut app| async move {
        let (_events_tx, events_rx) = async_channel::unbounded();
        let (_executor_tx, executor_rx) = async_channel::unbounded();
        let sessions = app.add_model(|_| Sessions::new_for_test());
        let events =
            app.add_model(|ctx| ModelEventDispatcher::new(events_rx, sessions.clone(), ctx));
        let editor =
            app.add_model(|ctx| LineEditorStatus::new(events.clone(), sessions.clone(), ctx));
        let sender = TestEventLoopSender::default();
        let controller = app.add_model(|ctx| {
            PtyController::new(
                sender.clone(),
                events,
                editor,
                sessions,
                executor_rx,
                terminal_model(),
                ctx,
            )
        });
        let login = SessionInfo::new_for_test()
            .with_id(17_u64)
            .with_shell_type(ShellType::Bash);
        let mut subshell = login.clone();
        subshell.subshell_info = Some(SubshellInitializationInfo {
            spawning_command: "bash".to_owned(),
            was_triggered_by_rc_file_snippet: false,
            env_var_collection_name: None,
            ssh_connection_info: None,
        });
        controller.update(&mut app, |controller, ctx| {
            let mut initialize = |controller: &mut PtyController<TestEventLoopSender>, session| {
                controller.initialize_shell(session, ctx);
                let mut bytes = Vec::new();
                for message in sender.messages.lock().drain(..) {
                    let Message::Input(input) = message else {
                        panic!("预期收到 PTY 写入")
                    };
                    bytes.extend_from_slice(&input);
                }
                bytes
            };
            let full_script =
                bootstrap::script_for_shell(ShellType::Bash, &crate::ASSETS).into_owned();
            let remote = login
                .clone()
                .with_session_type(BootstrapSessionType::WarpifiedRemote);
            let next = login.clone().with_id(18_u64);
            controller.set_bootstrap_pipe(login.session_id, Some(ShellType::Bash));
            for other in [&remote, &subshell, &next] {
                assert_eq!(initialize(controller, other), full_script);
            }
            let command = initialize(controller, &login);
            assert_eq!(
                command,
                bootstrap_pipe_command(ShellType::Bash, true)
                    .unwrap()
                    .as_bytes()
            );
            assert!(command.len() < 256 && command.ends_with(b"\n"));
            assert_eq!(initialize(controller, &login), full_script);

            // 重新派生并切换到不支持管道的启动方式，不能复用旧标志。
            controller.set_bootstrap_pipe(login.session_id, Some(ShellType::Bash));
            controller.set_bootstrap_pipe(next.session_id, None);
            assert_eq!(initialize(controller, &login), full_script);
            assert_eq!(initialize(controller, &next), full_script);

            // 新会话报告了另一种 shell 时，先关闭旧 FD，再发送实际 shell 的脚本。
            controller.set_bootstrap_pipe(next.session_id, Some(ShellType::Zsh));
            let mut fallback = bootstrap_pipe_command(ShellType::Bash, false)
                .unwrap()
                .into_bytes();
            fallback.extend_from_slice(&full_script);
            assert_eq!(initialize(controller, &next), fallback);
            assert_eq!(initialize(controller, &next), full_script);
        });
    });
}

#[cfg(all(unix, feature = "local_tty"))]
#[test]
fn bootstrap_pipe_closes_before_profile_and_discards_mismatched_script() {
    // 由子进程自己从标准输入绑定 FD，避免在并行测试进程里复用固定 FD。
    for load in [true, false] {
        let command = bootstrap_pipe_command(ShellType::Bash, load).unwrap();
        let (reader, mut writer) = std::io::pipe().unwrap();
        std::io::Write::write_all(
            &mut writer,
            b"if ( : <&3 ) 2>/dev/null; then exit 42; fi\nprintf loaded\n",
        )
        .unwrap();
        drop(writer);
        let output = Command::new("/bin/bash")
            .env_clear()
            .args(["--noprofile", "--norc", "-c"])
            .arg(format!(
                "exec 3<&0; {command}if ( : <&3 ) 2>/dev/null; then exit 43; fi"
            ))
            .stdin(reader)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, if load { "loaded" } else { "" }.as_bytes());
    }
}
