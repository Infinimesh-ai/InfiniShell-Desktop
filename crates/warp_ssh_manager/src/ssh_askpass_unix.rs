//! 后台 SSH 测试通过一次性 FIFO 提供密码。普通文件中只保存不含凭据的助手脚本。

use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::process::Stdio;

use command::r#async::Command;
use nix::fcntl::OFlag;
use nix::sys::stat::Mode;
use nix::unistd::mkfifo;
use tempfile::{Builder, TempDir};
use zeroize::Zeroizing;

// OpenSSH 直接派生 askpass。跳板、代理和其他后代不可取得目标主机的密码。
const LAUNCH: &str = r#"export INFINISHELL_ASKPASS_PARENT=$$; exec "$@""#;
const HELPER: &str = r#"#!/bin/sh
[ "$PPID" = "$INFINISHELL_ASKPASS_PARENT" ] && [ -z "${SSH_ASKPASS_PROMPT:-}" ] || exit 1
case "$1" in
    *@*"'s password: " | *@*"'s password:") ;;
    *) exit 1 ;;
esac
fifo="${0%/*}/reply"
exec 3< "$fifo" || exit 1
/bin/rm "$fifo" || exit 1
IFS= read -r answer <&3 || exit 1
printf '%s\n' "$answer"
"#;

pub(super) struct Session {
    directory: TempDir,
    // 先打开非阻塞的读端，再打开写端。保留两端直至助手读完或测试被取消。
    _reader: File,
    _writer: File,
}

impl Session {
    pub(super) fn new(password: &Zeroizing<String>) -> io::Result<Self> {
        // OpenSSH 的 askpass 回答为单行，不能把多行口令静默截断后用于登录。
        if password.contains(['\n', '\r', '\0']) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let directory = Builder::new()
            .prefix("infinishell-askpass-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let mut script = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o700)
            .open(directory.path().join("askpass"))?;
        script.write_all(HELPER.as_bytes())?;

        let fifo = directory.path().join("reply");
        mkfifo(&fifo, Mode::S_IRUSR | Mode::S_IWUSR)?;
        let reader = OpenOptions::new()
            .read(true)
            .custom_flags(OFlag::O_NONBLOCK.bits())
            .open(&fifo)?;
        let mut writer = OpenOptions::new()
            .write(true)
            .custom_flags(OFlag::O_NONBLOCK.bits())
            .open(&fifo)?;
        writer.write_all(password.as_bytes())?;
        writer.write_all(b"\n")?;
        Ok(Self {
            directory,
            _reader: reader,
            _writer: writer,
        })
    }

    pub(super) fn command(&self, program: &str, args: &[String]) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", LAUNCH, "infinishell-askpass", program])
            .args(args)
            .env("SSH_ASKPASS", self.directory.path().join("askpass"))
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env_remove("SSH_ASKPASS_PROMPT")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }
}

#[cfg(test)]
#[path = "ssh_askpass_unix_tests.rs"]
mod tests;
