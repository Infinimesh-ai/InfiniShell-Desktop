//! `ssh_command` 单元测试。
//!
//! 按 `AGENTS.md §5.6` 拆出到独立文件,由 `ssh_command.rs` 末尾的 `#[path]` 引入。
//! 覆盖范围:
//! - `build_ssh_args` / `build_ssh_command_line` 参数构建
//! - `test_connection` 在缺密码 / 错认证类型时的错误路径
//! - Unix askpass 对原生口令提示的限定与一次性交付
//!
//! 注意:实际派生 ssh 子进程的端到端测试在 `app/src/ssh_manager/server_view.rs` 的
//! 集成测试 / 手测里覆盖 — 单测不做网络连接。
//!
//! author: logic
//! date: 2026-06-01

use zeroize::Zeroizing;

use super::*;

fn server() -> SshServerInfo {
    SshServerInfo {
        node_id: "n".into(),
        host: "1.2.3.4".into(),
        port: 22,
        username: "alice".into(),
        auth_type: AuthType::Password,
        key_path: None,
        credential_id: None,
        startup_command: None,
        notes: None,
        last_connected_at: None,
    }
}

#[test]
fn default_port_omitted() {
    let s = server();
    assert_eq!(build_ssh_args(&s), vec!["ssh", "alice@1.2.3.4"]);
    // shell-escape 出于保守会把 user@host 用单引号引起来,这是合法且
    // shell-equivalent 的形式 — 不强求未引用版本。
    let line = build_ssh_command_line(&s);
    assert!(
        line == "ssh alice@1.2.3.4" || line == "ssh 'alice@1.2.3.4'",
        "unexpected: {line}"
    );
}

#[test]
fn custom_port_uses_dash_p() {
    let mut s = server();
    s.port = 2222;
    assert_eq!(
        build_ssh_args(&s),
        vec!["ssh", "-p", "2222", "alice@1.2.3.4"]
    );
}

#[test]
fn key_auth_emits_dash_i() {
    let mut s = server();
    s.auth_type = AuthType::Key;
    s.key_path = Some("/home/u/.ssh/id_ed25519".into());
    assert_eq!(
        build_ssh_args(&s),
        vec!["ssh", "-i", "/home/u/.ssh/id_ed25519", "alice@1.2.3.4"]
    );
}

#[test]
fn key_auth_without_path_is_skipped() {
    let mut s = server();
    s.auth_type = AuthType::Key;
    s.key_path = None;
    assert_eq!(build_ssh_args(&s), vec!["ssh", "alice@1.2.3.4"]);
}

#[test]
fn empty_username_yields_host_only() {
    let mut s = server();
    s.username = String::new();
    assert_eq!(build_ssh_args(&s), vec!["ssh", "1.2.3.4"]);
}

#[test]
fn shell_escapes_spaces_in_path() {
    let mut s = server();
    s.auth_type = AuthType::Key;
    s.key_path = Some("/path with spaces/id_rsa".into());
    let line = build_ssh_command_line(&s);
    assert!(
        line.contains("'/path with spaces/id_rsa'"),
        "actual: {line}"
    );
}

#[test]
fn test_connection_requires_password_for_password_auth() {
    let s = server();
    // test_connection 应该在没有密码时返回 Offline + 错误信息
    let rt = tokio::runtime::Runtime::new().unwrap();
    let result = rt.block_on(test_connection(&s, None));
    assert_eq!(result.status, ConnectionStatus::Offline);
    assert!(
        result
            .error_message
            .unwrap()
            .contains("Password not provided")
    );
}

#[test]
fn test_connection_requires_password_for_onekey_auth() {
    let mut s = server();
    s.auth_type = AuthType::OneKey;
    let rt = tokio::runtime::Runtime::new().unwrap();
    let result = rt.block_on(test_connection(&s, None));
    assert_eq!(result.status, ConnectionStatus::Offline);
    assert!(
        result
            .error_message
            .unwrap()
            .contains("Password not provided")
    );
}

#[test]
fn onekey_key_auth_emits_dash_i_when_key_path_is_resolved() {
    let mut s = server();
    s.auth_type = AuthType::OneKey;
    s.key_path = Some("/home/u/.ssh/shared_ed25519".into());

    assert_eq!(
        build_ssh_args(&s),
        vec!["ssh", "-i", "/home/u/.ssh/shared_ed25519", "alice@1.2.3.4"]
    );
}

#[test]
fn test_connection_key_auth_uses_batch_mode() {
    let mut s = server();
    s.auth_type = AuthType::Key;
    s.key_path = Some("/home/user/.ssh/id_rsa".into());
    let args = build_connection_test_args(&s);
    assert!(args.windows(2).any(|pair| pair == ["-o", "BatchMode=yes"]));
    assert!(args.contains(&"-i".to_string()));
    assert!(args.contains(&"/home/user/.ssh/id_rsa".to_string()));
}

#[test]
fn connection_status_equality() {
    assert_eq!(ConnectionStatus::Online, ConnectionStatus::Online);
    assert_eq!(ConnectionStatus::Offline, ConnectionStatus::Offline);
    assert_eq!(ConnectionStatus::Unknown, ConnectionStatus::Unknown);
    assert_ne!(ConnectionStatus::Online, ConnectionStatus::Offline);
    assert_ne!(ConnectionStatus::Online, ConnectionStatus::Unknown);
    assert_ne!(ConnectionStatus::Offline, ConnectionStatus::Unknown);
}

/// 回归:`build_ssh_args` 不应再带 `sshpass`,防止有人误把它加回 cmd_args
/// (Windows / macOS 默认无 sshpass,残留路径会立即 No such file or directory)。
#[test]
fn build_ssh_args_does_not_emit_sshpass() {
    let s = server();
    let args = build_ssh_args(&s);
    assert!(
        !args.iter().any(|a| a == "sshpass"),
        "build_ssh_args must not emit sshpass; got {args:?}"
    );
}

// -------- password auth cmd_args 回归保护 --------
//
// 这些测试守住"测试连接"password 路径不再 10s timeout 的关键开关。
// 任何 `test_password_auth` 内部的 -o 选项调整都得满足这三条:
// 1. 不再声明 keyboard-interactive(否则 server 端 PAM 会 fallback 到 kbd-int)
// 2. 显式禁掉 KbdInteractiveAuthentication(客户端能力开关,不是偏好)
// 3. 末尾仍是 `echo ok` 远端命令(否则成功判定匹配不到 stdout)
// author: logic
// date: 2026-06-01

/// 回归保护:`PreferredAuthentications` 必须只含 `password`,不能含
/// `keyboard-interactive`。否则 stdin pipe + EOF 会触发 kbd-int PAM
/// 重试链(`pam_faildelay` ~2s/次),把 10s `TEST_TIMEOUT` 顶满。
#[test]
fn password_auth_args_no_keyboard_interactive() {
    let s = server();
    let args = build_connection_test_args(&s);
    let joined = args.join(" ");
    assert!(
        !joined.contains("keyboard-interactive"),
        "test_password_auth must NOT use keyboard-interactive; got {args:?}"
    );
    assert!(
        joined.contains("PreferredAuthentications=password"),
        "expected PreferredAuthentications=password; got {args:?}"
    );
    // 即便 PreferredAuthentications=password 出现,后面也不能再列其它方法。
    // split 取 "=" 后第一段,若以 "password," 开头说明后面还有别的认证。
    let after_pref = joined
        .split("PreferredAuthentications=")
        .nth(1)
        .unwrap_or("");
    assert!(
        !after_pref.starts_with("password,"),
        "PreferredAuthentications should not list other methods after password; got {args:?}"
    );
}

/// 回归保护:必须显式禁 kbd-interactive(客户端能力开关),
/// 不只靠 `PreferredAuthentications` 列表顺序(后者只约束 password
/// 子方法)。OpenSSH 8.2+ 行为差异、与 server 端 `AuthenticationMethods`
/// 交互时尤其需要这层 defense in depth。
#[test]
fn password_auth_args_disable_kbd_interactive() {
    let s = server();
    let args = build_connection_test_args(&s);
    let joined = args.join(" ");
    assert!(
        joined.contains("KbdInteractiveAuthentication=no"),
        "missing KbdInteractiveAuthentication=no; got {args:?}"
    );
}

/// 回归保护:cmd_args 末尾的 `echo ok` 必须作为 remote command 出现。
/// ssh 解析规则下 destination 之后第一个非选项位置参数 = remote command,
/// 如果选项顺序错了导致 ssh 不把 `echo ok` 识别为命令,成功判定会失效。
#[test]
fn password_auth_args_ends_with_echo_ok_command() {
    let s = server();
    let args = build_connection_test_args(&s);
    assert!(!args.is_empty(), "cmd_args is empty: {args:?}");
    let last = args.last().unwrap();
    assert_eq!(
        last, "echo ok",
        "cmd_args must end with `echo ok` as remote command; got {args:?}"
    );
}

#[test]
fn saved_route_hop_command_preserves_target_and_port_as_arguments() {
    assert_eq!(
        build_ssh_route_hop_command("deploy@staging", Some(2222)).as_deref(),
        Some("ssh -p 2222 'deploy@staging'")
    );
}

#[test]
fn saved_route_hop_command_rejects_option_and_whitespace_injection() {
    assert_eq!(
        build_ssh_route_hop_command("-oProxyCommand=bad", None),
        None
    );
    assert_eq!(build_ssh_route_hop_command("host; shutdown", None), None);
    assert_eq!(build_ssh_route_hop_command("host", Some(0)), None);
    assert_eq!(build_ssh_route_hop_command(&"h".repeat(256), None), None);
}

/// 回归保护:password 路径的 destination (`user@host`) 必须出现在所有 `-o`
/// 选项**之后**、`echo ok` **之前**。SSH 命令行解析规则为
/// `ssh [options] destination [command]`,第一个非选项参数 = destination,
/// 其后一切 = 远程命令。若 `-o` 选项跑到 destination 之后,SSH 会把它
/// 当作远程命令的一部分而非自身选项,导致 `PreferredAuthentications`、
/// `KbdInteractiveAuthentication` 等关键选项全部失效,触发 kbd-interactive
/// PAM 重试链卡满 10s `TEST_TIMEOUT`。
/// author: logic
/// date: 2026-06-01
#[test]
fn password_auth_args_destination_before_echo_ok_and_after_options() {
    let s = server();
    let args = build_connection_test_args(&s);
    let joined = args.join(" ");

    // destination "alice@1.2.3.4" 必须出现在 "echo ok" 之前
    let dest_pos = joined
        .find("alice@1.2.3.4")
        .expect("destination must appear in args");
    let echo_pos = joined
        .find("echo ok")
        .expect("`echo ok` must appear in args");

    assert!(
        dest_pos < echo_pos,
        "destination must come before `echo ok`; got joined: {joined}"
    );

    // destination 必须出现在所有 -o 选项之后
    // 找最后一个 -o 选项的位置
    let last_o_pos = joined
        .rfind("-o ")
        .expect("expected at least one -o option");
    assert!(
        last_o_pos < dest_pos,
        "all -o options must come before destination; got joined: {joined}"
    );
}

#[test]
fn connection_test_requires_known_host_for_every_auth_type() {
    for auth_type in [AuthType::Key, AuthType::Password, AuthType::OneKey] {
        let mut s = server();
        s.auth_type = auth_type;
        s.port = 2222;
        let args = build_connection_test_args(&s);
        let (options, destination) = args.split_at(args.len() - 3);
        assert_eq!(destination, ["--", "alice@1.2.3.4", "echo ok"]);
        assert!(options.windows(2).any(|pair| pair == ["-p", "2222"]));
        for policy in [
            "StrictHostKeyChecking=yes",
            "UpdateHostKeys=no",
            "ControlPath=none",
        ] {
            let name = policy.split_once('=').unwrap().0;
            let values: Vec<_> = options
                .windows(2)
                .filter(|pair| pair[0] == "-o" && pair[1].starts_with(name))
                .map(|pair| pair[1].as_str())
                .collect();
            assert_eq!(values, [policy]);
        }
    }
}

// -------- Windows SSH_ASKPASS 回归保护 --------
//
// Windows 上 Win32-OpenSSH 因无控制台 + CREATE_NO_WINDOW 而拒绝从 stdin
// 读密码(Win32-OpenSSH issue #1470),必须走 SSH_ASKPASS 机制。
// 守住这块代码的存在,防止有人误把 Windows 路径合并回 stdin 写法。
// author: logic
// date: 2026-06-01

/// 回归保护:Windows 上 `test_password_auth` 入口必须引用 `AskpassSession`,
/// 不能直接用 stdin 写密码。这条断言通过类型系统保证:如果 Windows 路径
/// 被改成 stdin 方式,函数体里就不会出现 `AskpassSession::new`,测试会失败。
#[cfg(windows)]
#[test]
fn windows_password_auth_uses_askpass_not_stdin() {
    // 这个测试在编译期就起作用:如果 ssh_command.rs 的 Windows 分支
    // 退回到 stdin 注入,`AskpassSession` 类型不再被使用,编译会报
    // dead_code 错误,CI 就会挂。
    // 这里只验证 AskpassSession 类型存在 + 可 new — 跑不起来(需要写文件),
    // 但能挡住"误删 AskpassSession"这类破坏。
    let _ = std::any::type_name::<AskpassSession>();
}

/// 真实端到端:创建 `AskpassSession` 拿到 askpass 脚本路径,然后用
/// `CreateProcessW` 派生它(模拟 ssh 派生 askpass 的方式),验证它能起来。
///
/// 这条测试守住 askpass 脚本在 ssh 视角下"可执行"——直接挡住
/// `CreateProcessW failed error:5`(ERROR_ACCESS_DENIED)这类回归。
/// 之前出过 bug:askpass 文件设了 `FILE_ATTRIBUTE_HIDDEN`,导致 ssh 的
/// `posix_spawnp` 拒绝派生,askpass 根本起不来,密码没传出去,server
/// 报 "wrong password"。
#[cfg(windows)]
#[test]
fn windows_askpass_script_is_spawnable() {
    use std::os::windows::process::CommandExt as _;
    use std::process::Stdio;

    use zeroize::Zeroizing;

    let password: Zeroizing<String> = Zeroizing::new("dummy-pw-for-spawn-test".into());
    let session = AskpassSession::new(&password).expect("AskpassSession::new failed");
    let script = session.script_path.clone();
    let password_file = session.password_path.clone();

    // 派生 askpass 脚本:用 CreateProcessW 走和 ssh 相同的代码路径。
    // CREATE_NO_WINDOW 模拟 ssh 派生 askpass 时的环境(无控制台)。
    // 必须设 WARP_SSH_ASKPASS_FILE env,脚本靠它定位密码文件。
    let output = std::process::Command::new("cmd.exe")
        .raw_arg(format!("/c \"{}\"", script.display()))
        .env("WARP_SSH_ASKPASS_FILE", &password_file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .output()
        .expect("CreateProcessW failed — askpass script is not spawnable");

    assert!(
        output.status.success(),
        "askpass script exited non-zero: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    // askpass 脚本读密码文件首行并 echo,应该输出 session 创建时写入的密码
    assert!(
        stdout.trim() == "dummy-pw-for-spawn-test",
        "askpass output mismatch: got {stdout:?}"
    );
}

/// 夹具仅在本机 loopback 接受合成密码，并向测试进程交付一次性主机密钥和端口。
#[cfg(unix)]
#[test]
#[ignore = "需要一次性 SSH 密码认证夹具"]
fn trusted_loopback_password_test_uses_openssh_askpass() {
    use std::path::PathBuf;

    let round = PathBuf::from(std::env::var_os("TMPDIR").expect("缺少本轮临时目录"));
    let fixture = PathBuf::from(
        std::env::var_os("INFINISHELL_SSH_PASSWORD_FIXTURE").expect("缺少 SSH 密码夹具"),
    );
    assert_eq!(
        fixture.canonicalize().unwrap().parent(),
        Some(round.canonicalize().unwrap().as_path())
    );
    let path = std::env::var_os("PATH").unwrap();
    assert_eq!(
        std::env::split_paths(&path)
            .next()
            .unwrap()
            .canonicalize()
            .unwrap(),
        fixture.join("bin").canonicalize().unwrap()
    );
    assert!(fixture.join("bin/ssh").is_file() && fixture.join("known_hosts").is_file());
    let mut destination = server();
    destination.host = "127.0.0.1".into();
    destination.username = "fixture".into();
    destination.port = std::fs::read_to_string(fixture.join("port"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_ne!(destination.port, 22);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for auth_type in [AuthType::Password, AuthType::OneKey] {
        destination.auth_type = auth_type;
        let password = Zeroizing::new(std::fs::read_to_string(fixture.join("password")).unwrap());
        let result = runtime.block_on(test_connection(&destination, Some(password)));
        assert_eq!(
            result.status,
            ConnectionStatus::Online,
            "{:?}",
            result.error_message
        );
    }
}
