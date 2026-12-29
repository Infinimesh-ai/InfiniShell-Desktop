use std::io::Read;

use super::*;

fn shell_starter(shell_type: ShellType, shell_path: &str) -> DirectShellStarter {
    DirectShellStarter::new_for_test(shell_type, PathBuf::from(shell_path), Vec::new())
}

fn env_value(command: &Command, key: &str) -> Option<Option<String>> {
    command
        .get_envs()
        .find(|(env_key, _)| *env_key == std::ffi::OsStr::new(key))
        .map(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
}

#[test]
fn host_graphical_terminal_scales_respect_session_overrides() {
    let command = build_host_shell_command(
        shell_starter(ShellType::Zsh, "/bin/zsh"),
        None,
        HashMap::from([
            ("TERMINAL_BROWSER_DISPLAY_SCALE".into(), "3".into()),
            ("PIXEL_DISPLAY_SCALE".into(), "1.25".into()),
        ]),
        None,
        false,
        false,
        false,
        false,
        true,
    );

    assert_eq!(
        env_value(&command, "TERMINAL_BROWSER_DISPLAY_SCALE"),
        Some(Some("3".to_owned()))
    );
    assert_eq!(
        env_value(&command, "PIXEL_DISPLAY_SCALE"),
        Some(Some("1.25".to_owned()))
    );
}

#[test]
fn host_bash_command_sets_history_size_sentinels() {
    let command = build_host_shell_command(
        shell_starter(ShellType::Bash, "/bin/bash"),
        None,
        HashMap::new(),
        None,
        false,
        false,
        false,
        false,
        true,
    );

    assert_eq!(
        env_value(&command, "HISTFILESIZE"),
        Some(Some(BASH_HISTORY_SIZE_SENTINEL.to_owned()))
    );
    assert_eq!(
        env_value(&command, "HISTSIZE"),
        Some(Some(BASH_HISTORY_SIZE_SENTINEL.to_owned()))
    );
    assert_eq!(
        env_value(&command, "WARP_INITIAL_HISTFILESIZE"),
        Some(Some(BASH_HISTORY_SIZE_SENTINEL.to_owned()))
    );
    assert_eq!(
        env_value(&command, "WARP_INITIAL_HISTSIZE"),
        Some(Some(BASH_HISTORY_SIZE_SENTINEL.to_owned()))
    );
}

#[test]
fn host_non_bash_command_does_not_set_history_size_sentinels() {
    let command = build_host_shell_command(
        shell_starter(ShellType::Zsh, "/bin/zsh"),
        None,
        HashMap::new(),
        None,
        false,
        false,
        false,
        false,
        true,
    );

    assert_eq!(env_value(&command, "HISTFILESIZE"), None);
    assert_eq!(env_value(&command, "HISTSIZE"), None);
    assert_eq!(env_value(&command, "WARP_INITIAL_HISTFILESIZE"), None);
    assert_eq!(env_value(&command, "WARP_INITIAL_HISTSIZE"), None);
}

#[test]
fn host_notification_worker_replaces_stale_override_and_respects_capability() {
    for enabled in [true, false] {
        let _guard = FeatureFlag::HOANotifications.override_enabled(enabled);
        let command = build_host_shell_command(
            shell_starter(ShellType::Bash, "/bin/bash"),
            None,
            HashMap::from([(
                WARP_CLI_AGENT_NOTIFY_EXECUTABLE_ENV.into(),
                "/old-host/worker".into(),
            )]),
            None,
            false,
            false,
            false,
            false,
            true,
        );
        let advertised = env_value(&command, WARP_CLI_AGENT_NOTIFY_EXECUTABLE_ENV);
        if enabled {
            assert_eq!(
                advertised,
                Some(Some(
                    std::env::current_exe()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                ))
            );
        } else {
            assert_eq!(advertised, Some(None));
        }
    }
}

#[test]
fn container_does_not_advertise_a_host_notification_worker() {
    let _guard = FeatureFlag::HOANotifications.override_enabled(true);
    let starter = DockerSandboxShellStarter::new(shell_starter(ShellType::Bash, "sbx"), None);
    let command = build_docker_sandbox_command(
        &starter,
        None,
        HashMap::from([(
            WARP_CLI_AGENT_NOTIFY_EXECUTABLE_ENV.into(),
            "/host/worker".into(),
        )]),
        false,
        false,
        false,
        false,
        true,
    );
    assert_eq!(
        env_value(&command, WARP_CLI_AGENT_NOTIFY_EXECUTABLE_ENV),
        Some(None)
    );
}

#[test]
fn docker_sandbox_command_sets_history_size_sentinels() {
    let docker_starter =
        DockerSandboxShellStarter::new(shell_starter(ShellType::Bash, "sbx"), None);
    let command = build_docker_sandbox_command(
        &docker_starter,
        None,
        HashMap::new(),
        false,
        false,
        false,
        false,
        true,
    );

    assert_eq!(
        env_value(&command, "HISTFILESIZE"),
        Some(Some(BASH_HISTORY_SIZE_SENTINEL.to_owned()))
    );
    assert_eq!(
        env_value(&command, "HISTSIZE"),
        Some(Some(BASH_HISTORY_SIZE_SENTINEL.to_owned()))
    );
    assert_eq!(
        env_value(&command, "WARP_INITIAL_HISTFILESIZE"),
        Some(Some(BASH_HISTORY_SIZE_SENTINEL.to_owned()))
    );
    assert_eq!(
        env_value(&command, "WARP_INITIAL_HISTSIZE"),
        Some(Some(BASH_HISTORY_SIZE_SENTINEL.to_owned()))
    );
}

#[test]
fn new_pty_replaces_inherited_cli_agent_terminal_with_its_own_slave() {
    let directory = tempfile::tempdir().unwrap();
    let inherited = directory.path().join("inherited");
    let actual = directory.path().join("actual");
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(r#"printf '%s' "$WARP_CLI_AGENT_TTY" > "$1"; tty > "$2""#)
        .arg("pty-test")
        .arg(&inherited)
        .arg(&actual)
        .env(WARP_CLI_AGENT_TTY_ENV, "/dev/stale-outer-terminal");
    let mut spawned = spawn_command_in_pty(
        command,
        &SizeInfo::new_without_font_metrics(80, 24),
        true,
        None,
    )
    .unwrap();
    // 保持 leader 存活直到子进程退出，避免 SIGHUP 使真实 PTY 身份检查失真。
    let _leader = unsafe { File::from_raw_fd(spawned.result.leader_fd) };
    assert!(spawned.child.wait().unwrap().success());
    let advertised = std::fs::read_to_string(inherited).unwrap();
    assert!(advertised.starts_with("/dev/"));
    assert_ne!(advertised, "/dev/stale-outer-terminal");
    assert_eq!(advertised, std::fs::read_to_string(actual).unwrap().trim());
}

#[test]
fn bootstrap_pipe_preserves_bytes_and_closes_writer() {
    let script = b"printf 'bootstrap\n'\n# \xe4\xb8\xad\xe6\x96\x87\n";
    let fd = create_bootstrap_pipe(script).unwrap();
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
    assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
    let read_flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    assert!(read_flags >= 0 && read_flags & libc::O_NONBLOCK == 0);

    let mut reader = File::from(fd);
    let mut actual = Vec::new();
    // 能读到 EOF 同时验证写端已关闭，而非仅验证第一次 read 的内容。
    reader.read_to_end(&mut actual).unwrap();
    assert_eq!(actual, script);
}

#[test]
fn bootstrap_pipe_rejects_oversized_script_before_spawning() {
    let script = vec![b'x'; MAX_BOOTSTRAP_PIPE_BYTES + 1];
    let error = create_bootstrap_pipe(&script).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(create_bootstrap_pipe_fd(ShellType::Fish).is_none());
}

#[test]
fn bootstrap_pipe_capacity_failure_does_not_block_or_keep_writer_open() {
    let (mut reader, writer) = io::pipe().unwrap();
    // 直接覆盖预填辅助函数的部分写路径；生产入口会先拒绝超过 64 KiB 的脚本。
    let script = vec![b'x'; MAX_BOOTSTRAP_PIPE_BYTES * 32];
    let error = fill_bootstrap_pipe(writer, &script).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    let mut partial = Vec::new();
    reader.read_to_end(&mut partial).unwrap();
    assert!(!partial.is_empty());
    assert!(partial.len() < script.len());
    assert_eq!(partial, script[..partial.len()]);
}

#[cfg(target_os = "linux")]
#[test]
fn bootstrap_pipe_falls_back_when_linux_pipe_capacity_is_smaller_than_script() {
    let (mut reader, writer) = io::pipe().unwrap();
    // 缩小当前测试独有管道，不修改系统限额；重现低容量管道下的部分写入回退。
    let capacity = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };
    assert!(capacity > 0);
    let script = vec![b'x'; capacity as usize + 1];
    let error = fill_bootstrap_pipe(writer, &script).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    let mut partial = Vec::new();
    reader.read_to_end(&mut partial).unwrap();
    assert!(partial.len() < script.len());
}

fn assert_bootstrap_pipe_reaches_child_and_closes(close_fds: bool) {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bootstrap.txt");
    let script = b"printf 'pipe bootstrap\n'\n";
    // 让 FD 3 在父进程中已被占用，切勿直接覆盖测试进程中其他组件的 FD。
    let _occupied = File::open("/dev/null").unwrap();
    assert!(unsafe { libc::fcntl(BOOTSTRAP_SCRIPT_FD, libc::F_GETFD) } >= 0);
    let read_fd = create_bootstrap_pipe(script).unwrap();
    // 用较高的源 FD 覆盖 dup2 路径，并确认 close_fds=false 时源副本靠 CLOEXEC 关闭。
    let high_fd =
        unsafe { utils::cvt(libc::fcntl(read_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 64)).unwrap() };
    drop(read_fd);
    let read_fd = unsafe { OwnedFd::from_raw_fd(high_fd) };
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(
            r#"cat <&3 > "$1"; exec 3<&-; if /bin/sh -c ': <&3' 2>/dev/null; then exit 41; fi; if [ -e "/dev/fd/$2" ]; then exit 42; fi"#,
        )
        .arg("bootstrap-pipe-test")
        .arg(&output)
        .arg(high_fd.to_string());
    let mut spawned = spawn_command_in_pty(
        command,
        &SizeInfo::new_without_font_metrics(80, 24),
        close_fds,
        Some((read_fd, ShellType::Bash)),
    )
    .unwrap();
    assert_eq!(spawned.result.bootstrap_fd_shell, Some(ShellType::Bash));
    let _leader = unsafe { File::from_raw_fd(spawned.result.leader_fd) };
    assert!(spawned.child.wait().unwrap().success());
    assert_eq!(std::fs::read(output).unwrap(), script);
}

#[test]
fn bootstrap_pipe_reaches_direct_child_and_closes() {
    assert_bootstrap_pipe_reaches_child_and_closes(true);
}

#[test]
fn bootstrap_pipe_reaches_server_style_child_and_closes() {
    assert_bootstrap_pipe_reaches_child_and_closes(false);
}

#[test]
fn bootstrap_pipe_reader_closes_when_pty_spawn_fails() {
    for close_fds in [false, true] {
        let (reader, mut writer) = io::pipe().unwrap();
        let mut command = Command::new("/bin/sh");
        // 在已有 close_fds 清理前拒绝启动，验证两条派生路径的父端资源清理。
        unsafe {
            command.pre_exec(|| Err(io::Error::from_raw_os_error(libc::EACCES)));
        }
        let result = spawn_command_in_pty(
            command,
            &SizeInfo::new_without_font_metrics(80, 24),
            close_fds,
            Some((reader.into(), ShellType::Bash)),
        );
        assert!(result.is_err());
        // 无读取者时写端必须报 EPIPE；比检查可能被其他线程复用的 FD 数字更稳健。
        assert_eq!(
            writer.write(b"x").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }
}

#[test]
fn bootstrap_pipe_reader_closes_when_child_exec_fails() {
    let directory = tempfile::tempdir().unwrap();
    let (reader, mut writer) = io::pipe().unwrap();
    let command = Command::new(directory.path().join("missing-shell"));
    let result = spawn_command_in_pty(
        command,
        &SizeInfo::new_without_font_metrics(80, 24),
        false,
        Some((reader.into(), ShellType::Bash)),
    );
    assert!(result.is_err());
    assert_eq!(
        writer.write(b"x").unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
}

#[test]
fn fallback_pty_spawn_does_not_advertise_bootstrap_pipe() {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg("exit 0");
    let mut spawned = spawn_command_in_pty(
        command,
        &SizeInfo::new_without_font_metrics(80, 24),
        true,
        None,
    )
    .unwrap();
    let _leader = unsafe { File::from_raw_fd(spawned.result.leader_fd) };
    assert_eq!(spawned.result.bootstrap_fd_shell, None);
    assert!(spawned.child.wait().unwrap().success());
}
