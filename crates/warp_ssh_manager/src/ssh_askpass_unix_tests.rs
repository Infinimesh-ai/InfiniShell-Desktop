use std::fs;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};

use super::*;

#[test]
fn password_is_only_delivered_once_to_the_direct_password_prompt() {
    let password = Zeroizing::new("  p\\@$$ 测试 ' 密码  ".to_owned());
    let askpass = Session::new(&password).unwrap();
    let directory = askpass.directory.path().to_owned();
    assert_eq!(
        fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let fifo = fs::metadata(directory.join("reply")).unwrap();
    assert!(fifo.file_type().is_fifo());
    assert_eq!(fifo.permissions().mode() & 0o777, 0o600);
    assert!(
        !fs::read_to_string(directory.join("askpass"))
            .unwrap()
            .contains(password.as_str())
    );

    // 与 OpenSSH 一样从父进程派生助手；确认、私钥口令和跳板子进程都不能消耗本次密码。
    let script = r#"
if SSH_ASKPASS_PROMPT=confirm "$SSH_ASKPASS" "fixture@localhost's password: "; then exit 1; fi
if "$SSH_ASKPASS" "Enter passphrase for key"; then exit 2; fi
if /bin/sh -c '"$SSH_ASKPASS" "$1"; exit $?' nested "other@jump's password: "; then exit 3; fi
"$SSH_ASKPASS" "fixture@localhost's password: " || exit 4
if "$SSH_ASKPASS" "fixture@localhost's password: "; then exit 5; fi
exit 0
"#;
    let output = tokio::runtime::Runtime::new().unwrap().block_on(async {
        askpass
            .command("/bin/sh", &["-c".into(), script.into()])
            .output()
            .await
            .unwrap()
    });
    assert!(output.status.success(), "{:?}", output.status);
    assert_eq!(output.stdout, format!("{}\n", password.as_str()).as_bytes());
    assert!(!directory.join("reply").exists());
    drop(askpass);
    assert!(!directory.exists());
}

#[test]
fn cancellation_before_askpass_removes_the_unused_pipe() {
    let password = Zeroizing::new("unused-test-password".to_owned());
    let askpass = Session::new(&password).unwrap();
    let directory = askpass.directory.path().to_owned();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut command = askpass.command("/bin/sleep", &["20".into()]);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(40), command.output())
                .await
                .is_err()
        );
    });
    drop(askpass);
    assert!(!directory.exists());
}
