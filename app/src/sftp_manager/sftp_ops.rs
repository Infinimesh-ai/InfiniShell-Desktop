//! SFTP 操作封装层
//!
//! 将 infinishell_sftp 协议层 API 封装为 UI 层可直接使用的高级操作。
//! author: logic
//! date: 2026-05-26

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use command::{Stdio, blocking::Command};
use infinishell_sftp::session::{AuthMethod, HostTrust, SftpSession};
use infinishell_sftp::types::{FileType, OpenOptions, RenameOptions};
use infinishell_sftp::{Sftp, SftpError};
use warp_ssh_manager::SshRepository;
use warp_ssh_manager::secrets::SshSecretStore;
use warp_ssh_manager::types::{AuthType, ResolvedSshAuth, SshServerInfo};

use super::types::{FileEntry, FileEntryType};

/// SFTP 操作错误
#[derive(Debug)]
pub enum SftpOpsError {
    /// 连接错误
    Connection(String),
    /// 操作错误
    Operation(String),
    /// 本地 IO 错误
    LocalIo(String),
    /// 未找到凭据
    NoCredentials(String),
    /// 传输已取消
    Cancelled,
}

impl std::fmt::Display for SftpOpsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SftpOpsError::Connection(msg) => {
                f.write_str(&crate::t!("sftp-error-connection", message = msg.as_str()))
            }
            SftpOpsError::Operation(msg) => {
                f.write_str(&crate::t!("sftp-error-operation", message = msg.as_str()))
            }
            SftpOpsError::LocalIo(msg) => {
                f.write_str(&crate::t!("sftp-error-local-io", message = msg.as_str()))
            }
            SftpOpsError::NoCredentials(msg) => f.write_str(&crate::t!(
                "sftp-error-no-credentials",
                message = msg.as_str()
            )),
            SftpOpsError::Cancelled => f.write_str(&crate::t!("sftp-error-transfer-cancelled")),
        }
    }
}

impl From<infinishell_sftp::SftpError> for SftpOpsError {
    fn from(e: infinishell_sftp::SftpError) -> Self {
        SftpOpsError::Operation(e.to_string())
    }
}

impl From<std::io::Error> for SftpOpsError {
    fn from(e: std::io::Error) -> Self {
        SftpOpsError::LocalIo(e.to_string())
    }
}

/// 进度回调类型
pub type ProgressCallback = Box<dyn Fn(u64, u64) + Send>;

/// 连接超时时间
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// 使用服务器配置建立 SFTP 连接
pub fn connect_from_server(
    server: &SshServerInfo,
    secret_store: &dyn SshSecretStore,
) -> Result<SftpSession, SftpOpsError> {
    let resolved_auth = resolve_sftp_auth(server)?;
    let trust = resolve_host_trust(server, &resolved_auth.username)?;
    let auth = build_auth_method(server, &resolved_auth, secret_store)?;
    SftpSession::connect(&trust, &resolved_auth.username, auth, Some(CONNECT_TIMEOUT))
        .map_err(connection_error)
}

fn connection_error(error: SftpError) -> SftpOpsError {
    let message = match error {
        SftpError::HostKeyUnknown(host) => crate::t!("sftp-host-key-unknown", host = host.as_str()),
        SftpError::HostKeyRejected(host) => {
            crate::t!("sftp-host-key-rejected", host = host.as_str())
        }
        SftpError::HostTrustUnavailable => crate::t!("sftp-host-trust-unavailable"),
        other => other.to_string(),
    };
    SftpOpsError::Connection(message)
}

fn resolve_host_trust(server: &SshServerInfo, username: &str) -> Result<HostTrust, SftpOpsError> {
    let unavailable = || connection_error(SftpError::HostTrustUnavailable);
    // ssh -G 可展开用户配置的 Match exec。只传入主机和用户名，拒绝 shell 元字符。
    let host = server
        .host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .filter(|s| s.parse::<std::net::Ipv6Addr>().is_ok())
        .unwrap_or(&server.host);
    let valid_login_part = |name: &str| {
        !name.is_empty()
            && !name.starts_with('-')
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_@".contains(&c))
    };
    let valid_login = match username.split_once('\\') {
        Some((domain, user)) => valid_login_part(domain) && valid_login_part(user),
        None => valid_login_part(username),
    };
    if host.is_empty()
        || host.starts_with('-')
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_:".contains(&c))
        || !valid_login
    {
        return Err(unavailable());
    }

    #[cfg(windows)]
    let ssh = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|p| p.join("System32").join("OpenSSH").join("ssh.exe"))
        .ok_or_else(unavailable)?;
    #[cfg(not(windows))]
    let ssh = "ssh";
    let output = Command::new(ssh)
        .args([
            "-G",
            "-p",
            &server.port.to_string(),
            "-l",
            username,
            "--",
            host,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|_| unavailable())?;
    if !output.status.success() {
        return Err(unavailable());
    }
    let config = std::str::from_utf8(&output.stdout).map_err(|_| unavailable())?;
    HostTrust::from_openssh(config).map_err(connection_error)
}

fn resolve_sftp_auth(server: &SshServerInfo) -> Result<ResolvedSshAuth, SftpOpsError> {
    warp_ssh_manager::with_conn(|conn| Ok(SshRepository::resolve_server_auth(conn, server)?))
        .map_err(|e| {
            SftpOpsError::NoCredentials(crate::t!("sftp-ops-resolve-auth", error = e.to_string()))
        })
}

/// 列出远程目录内容，转换为 UI 层 FileEntry
pub fn list_dir(sftp: &Sftp, path: &Path) -> Result<Vec<FileEntry>, SftpOpsError> {
    let entries = sftp.read_dir(path)?;
    let result = entries
        .into_iter()
        .map(|entry| {
            let file_type = match entry.metadata.file_type {
                infinishell_sftp::types::FileType::Dir => FileEntryType::Directory,
                infinishell_sftp::types::FileType::File => FileEntryType::File,
                infinishell_sftp::types::FileType::Symlink => FileEntryType::Symlink,
                infinishell_sftp::types::FileType::Other => FileEntryType::Other,
            };
            let modified = entry.metadata.modified.map(|t| {
                let datetime: chrono::DateTime<chrono::Local> = t.into();
                datetime.format("%Y-%m-%d %H:%M").to_string()
            });
            let perms = &entry.metadata.permissions;
            let owner = bool_to_rwx(perms.owner_read, perms.owner_write, perms.owner_exec);
            let group = bool_to_rwx(perms.group_read, perms.group_write, perms.group_exec);
            let other = bool_to_rwx(perms.other_read, perms.other_write, perms.other_exec);
            let permissions = Some(format!("{owner}{group}{other}"));
            FileEntry {
                name: entry.name,
                path: entry.path,
                file_type,
                size: entry.metadata.size,
                modified,
                permissions,
            }
        })
        .collect();
    Ok(result)
}

/// 删除远程文件
pub fn delete_file(sftp: &Sftp, path: &Path) -> Result<(), SftpOpsError> {
    sftp.remove_file(path)?;
    Ok(())
}

/// 递归删除远程目录
pub fn delete_dir_recursive(sftp: &Sftp, path: &Path) -> Result<(), SftpOpsError> {
    let entries = sftp.read_dir(path)?;
    for entry in entries {
        match entry.metadata.file_type {
            infinishell_sftp::types::FileType::Dir => {
                delete_dir_recursive(sftp, &entry.path)?;
            }
            infinishell_sftp::types::FileType::File
            | infinishell_sftp::types::FileType::Symlink
            | infinishell_sftp::types::FileType::Other => {
                sftp.remove_file(&entry.path)?;
            }
        }
    }
    sftp.remove_dir(path)?;
    Ok(())
}

/// 创建远程目录
pub fn create_dir(sftp: &Sftp, path: &Path) -> Result<(), SftpOpsError> {
    sftp.create_dir(path)?;
    Ok(())
}

/// 重命名远程文件或目录
pub fn rename(sftp: &Sftp, old_path: &Path, new_path: &Path) -> Result<(), SftpOpsError> {
    let opts = infinishell_sftp::types::RenameOptions {
        overwrite: false,
        atomic: false,
        native: false,
    };
    sftp.rename(old_path, new_path, opts)?;
    Ok(())
}

/// 同一目标在文件系统中只能有一个暂存目录，跨连接、跨进程也能协调。
#[derive(Clone, Copy)]
enum TransferDestination<'a> {
    Local,
    Remote(&'a Sftp),
}

impl TransferDestination<'_> {
    fn path(self, path: PathBuf) -> PathBuf {
        #[cfg(windows)]
        if matches!(self, Self::Remote(_)) {
            return normalize_remote_path(&path);
        }
        path
    }

    fn stage_file<F>(
        self,
        target: &Path,
        cancel: &AtomicBool,
        create: impl FnOnce(&Path) -> Result<F, SftpOpsError>,
        copy: impl FnOnce(F) -> Result<(), SftpOpsError>,
    ) -> Result<(), SftpOpsError> {
        check_cancelled(cancel)?;
        let name = target.file_name().ok_or_else(|| {
            SftpOpsError::Operation(crate::t!(
                "sftp-ops-target-name",
                path = target.display().to_string()
            ))
        })?;
        // 普通文件名沿用文件系统自身的大小写、规范化语义。长名称使用固定长度摘要。
        let mut dir_name = std::ffi::OsString::from(".infinishell-sftp-");
        if name.as_encoded_bytes().len() <= 220 {
            dir_name.push(name);
        } else {
            let folded = name.to_string_lossy().to_lowercase();
            dir_name.push(blake3::hash(folded.as_bytes()).to_hex().as_str());
        }
        let directory = self.path(target.with_file_name(dir_name));
        let reserve = match self {
            Self::Local => {
                let mut builder = fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt as _;
                    builder.mode(0o700);
                }
                builder.create(&directory).map_err(SftpOpsError::from)
            }
            Self::Remote(sftp) => sftp
                .create_dir_with_mode(&directory, 0o700)
                .map_err(Into::into),
        };
        reserve.map_err(|e| {
            SftpOpsError::Operation(crate::t!(
                "sftp-ops-stage-reserve",
                path = directory.display().to_string(),
                error = e.to_string()
            ))
        })?;

        let partial = self.path(directory.join("partial"));
        let result = (|| {
            let output = create(&partial)?;
            // 写入方返回时已经关闭句柄，Windows 此时才可以移动或删除文件。
            if let Err(e) = copy(output).and_then(|()| check_cancelled(cancel)) {
                match self {
                    Self::Local => fs::remove_file(&partial)?,
                    Self::Remote(sftp) => sftp.remove_file(&partial)?,
                }
                return Err(e);
            }
            match self {
                Self::Local => Ok(fs::rename(&partial, target)?),
                Self::Remote(sftp) => {
                    let backup = self.path(directory.join("original"));
                    publish_remote(sftp, &partial, target, &backup)
                }
            }
        })();
        // 只删除空目录。提交或恢复失败时，保留新文件和仍在目录中的原件。
        let cleanup = match self {
            Self::Local => fs::remove_dir(&directory).map_err(SftpOpsError::from),
            Self::Remote(sftp) => sftp.remove_dir(&directory).map_err(Into::into),
        };
        if let Err(cleanup_error) = cleanup {
            let error = result.err().unwrap_or(cleanup_error);
            return Err(SftpOpsError::Operation(crate::t!(
                "sftp-ops-stage-retained",
                path = directory.display().to_string(),
                error = error.to_string()
            )));
        }
        result
    }
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), SftpOpsError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(SftpOpsError::Cancelled);
    }
    Ok(())
}

fn copy_transfer(
    mut read: impl FnMut(&mut [u8]) -> Result<usize, SftpOpsError>,
    mut write: impl FnMut(&[u8]) -> Result<(), SftpOpsError>,
    total_size: u64,
    progress: Option<&ProgressCallback>,
    cancel: &AtomicBool,
) -> Result<(), SftpOpsError> {
    let mut buf = vec![0u8; 32 * 1024];
    let mut transferred = 0;
    loop {
        check_cancelled(cancel)?;
        let n = read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        write(&buf[..n])?;
        transferred += n as u64;
        if let Some(cb) = progress {
            cb(transferred, total_size);
        }
    }
}

fn publish_remote(
    sftp: &Sftp,
    partial: &Path,
    target: &Path,
    backup: &Path,
) -> Result<(), SftpOpsError> {
    let overwrite = RenameOptions {
        overwrite: true,
        ..Default::default()
    };
    if let Err(e) = sftp.rename(partial, target, overwrite) {
        // 有些 SFTP v3 服务器拒绝替换。响应丢失、目标为目录或类型不明时，保留现场。
        if !sftp
            .lstat(partial)
            .is_ok_and(|m| m.file_type == FileType::File)
            || !sftp
                .lstat(target)
                .is_ok_and(|m| matches!(m.file_type, FileType::File | FileType::Symlink))
        {
            return Err(e.into());
        }
        replace_with_backup(
            partial,
            target,
            backup,
            |from, to| Ok(sftp.rename(from, to, RenameOptions::default())?),
            |path| Ok(sftp.remove_file(path)?),
        )?;
    }
    Ok(())
}

fn replace_with_backup(
    partial: &Path,
    target: &Path,
    backup: &Path,
    rename_without_overwrite: impl Fn(&Path, &Path) -> Result<(), SftpOpsError>,
    remove_backup: impl FnOnce(&Path) -> Result<(), SftpOpsError>,
) -> Result<(), SftpOpsError> {
    rename_without_overwrite(target, backup)?;
    if let Err(install_error) = rename_without_overwrite(partial, target) {
        // 外部程序可能已占用目标。回滚同样禁止覆盖，新旧文件均可从暂存目录找回。
        if let Err(restore_error) = rename_without_overwrite(backup, target) {
            return Err(SftpOpsError::Operation(crate::t!(
                "sftp-ops-stage-restore",
                path = backup.display().to_string(),
                install = install_error.to_string(),
                restore = restore_error.to_string()
            )));
        }
        return Err(install_error);
    }
    remove_backup(backup)
}

/// 流式上传，收到写入与关闭确认后才替换目标。
pub fn upload_file_streaming(
    sftp: &Sftp,
    local_path: &Path,
    remote_path: &Path,
    progress_cb: Option<&ProgressCallback>,
    cancel_flag: &AtomicBool,
) -> Result<(), SftpOpsError> {
    let mut source = fs::File::open(local_path)?;
    let size = source.metadata().map(|m| m.len()).unwrap_or(0);
    TransferDestination::Remote(sftp).stage_file(
        remote_path,
        cancel_flag,
        |path| Ok(sftp.open(path, OpenOptions::create_new())?),
        |mut output| {
            copy_transfer(
                |buf| Ok(source.read(buf)?),
                |buf| Ok(output.write_all(buf)?),
                size,
                progress_cb,
                cancel_flag,
            )?;
            output.flush()?;
            Ok(output.close()?)
        },
    )
}

/// 流式下载，在同一文件系统中提交已关闭的暂存文件。
pub fn download_file_streaming(
    sftp: &Sftp,
    remote_path: &Path,
    local_path: &Path,
    progress_cb: Option<&ProgressCallback>,
    cancel_flag: &AtomicBool,
) -> Result<(), SftpOpsError> {
    let mut source = sftp.open(remote_path, OpenOptions::read())?;
    let size = source.stat()?.size;
    if let Some(parent) = local_path.parent() {
        fs::create_dir_all(parent)?;
    }
    TransferDestination::Local.stage_file(
        local_path,
        cancel_flag,
        |path| Ok(fs::File::create_new(path)?),
        |mut output| {
            copy_transfer(
                |buf| Ok(source.read(buf)?),
                |buf| Ok(output.write_all(buf)?),
                size,
                progress_cb,
                cancel_flag,
            )?;
            Ok(output.flush()?)
        },
    )
}

#[cfg(test)]
#[path = "sftp_transfer_tests.rs"]
mod transfer_tests;

/// 递归上传本地目录到远程
pub fn upload_dir_recursive(
    sftp: &Sftp,
    local_dir: &Path,
    remote_dir: &Path,
    progress_cb: Option<&ProgressCallback>,
    cancel_flag: &AtomicBool,
) -> Result<(), SftpOpsError> {
    if cancel_flag.load(Ordering::SeqCst) {
        return Err(SftpOpsError::Cancelled);
    }

    sftp.create_dir(remote_dir)?;

    let entries = fs::read_dir(local_dir).map_err(|e| SftpOpsError::LocalIo(e.to_string()))?;

    for entry in entries {
        if cancel_flag.load(Ordering::SeqCst) {
            return Err(SftpOpsError::Cancelled);
        }

        let entry = entry.map_err(|e| SftpOpsError::LocalIo(e.to_string()))?;
        let file_name = entry.file_name();
        let remote_path = normalize_remote_path(&remote_dir.join(&file_name));

        let file_type = entry
            .file_type()
            .map_err(|e| SftpOpsError::LocalIo(e.to_string()))?;

        if file_type.is_dir() {
            upload_dir_recursive(sftp, &entry.path(), &remote_path, progress_cb, cancel_flag)?;
        } else {
            upload_file_streaming(sftp, &entry.path(), &remote_path, progress_cb, cancel_flag)?;
        }
    }

    Ok(())
}

/// 递归下载远程目录到本地
pub fn download_dir_recursive(
    sftp: &Sftp,
    remote_dir: &Path,
    local_dir: &Path,
    progress_cb: Option<&ProgressCallback>,
    cancel_flag: &AtomicBool,
) -> Result<(), SftpOpsError> {
    if cancel_flag.load(Ordering::SeqCst) {
        return Err(SftpOpsError::Cancelled);
    }

    fs::create_dir_all(local_dir).map_err(|e| SftpOpsError::LocalIo(e.to_string()))?;

    let entries = sftp.read_dir(remote_dir)?;

    for entry in entries {
        if cancel_flag.load(Ordering::SeqCst) {
            return Err(SftpOpsError::Cancelled);
        }

        // 路径遍历防护：验证远程服务器返回的文件名安全性
        if entry.name.is_empty()
            || entry.name.starts_with('/')
            || entry.name.starts_with('\\')
            || entry.name.contains("..")
            || entry.name.contains('/')
            || entry.name.contains('\\')
        {
            continue;
        }

        let safe_remote_path = normalize_remote_path(&remote_dir.join(&entry.name));
        let local_path = local_dir.join(&entry.name);

        match entry.metadata.file_type {
            infinishell_sftp::types::FileType::Dir => {
                download_dir_recursive(
                    sftp,
                    &safe_remote_path,
                    &local_path,
                    progress_cb,
                    cancel_flag,
                )?;
            }
            infinishell_sftp::types::FileType::File
            | infinishell_sftp::types::FileType::Symlink
            | infinishell_sftp::types::FileType::Other => {
                download_file_streaming(
                    sftp,
                    &safe_remote_path,
                    &local_path,
                    progress_cb,
                    cancel_flag,
                )?;
            }
        }
    }

    Ok(())
}

/// 根据服务器配置构建认证方式
fn build_auth_method(
    server: &SshServerInfo,
    resolved_auth: &ResolvedSshAuth,
    secret_store: &dyn SshSecretStore,
) -> Result<AuthMethod, SftpOpsError> {
    match resolved_auth.auth_type {
        AuthType::Password | AuthType::OneKey => {
            let password = secret_store
                .get(&resolved_auth.secret_lookup_id, resolved_auth.secret_kind)
                .map_err(|e| {
                    SftpOpsError::NoCredentials(crate::t!(
                        "sftp-ops-read-password",
                        error = e.to_string()
                    ))
                })?
                .ok_or_else(|| {
                    SftpOpsError::NoCredentials(crate::t!(
                        "sftp-ops-password-not-stored",
                        host = server.host.as_str()
                    ))
                })?;
            Ok(AuthMethod::Password {
                password: password.to_string(),
            })
        }
        AuthType::Key => {
            let key_path = resolved_auth.key_path.as_ref().ok_or_else(|| {
                SftpOpsError::NoCredentials(crate::t!("sftp-ops-key-path-missing"))
            })?;
            let expanded = shellexpand_path(key_path);
            let passphrase = secret_store
                .get(&resolved_auth.secret_lookup_id, resolved_auth.secret_kind)
                .ok()
                .flatten()
                .map(|p| p.to_string());
            Ok(AuthMethod::PublicKey {
                key_path: PathBuf::from(expanded),
                passphrase,
            })
        }
    }
}

/// 展开路径中的 ~ 为用户主目录
fn shellexpand_path(path: &str) -> String {
    if path.starts_with("~/") {
        if let Some(home) = dirs::home_dir() {
            let home_path = home.display();
            let suffix = &path[2..];
            return format!("{home_path}/{suffix}");
        }
    }
    path.to_string()
}

/// 将读/写/执行布尔值转换为 rwx 权限字符串
pub(crate) fn bool_to_rwx(read: bool, write: bool, exec: bool) -> String {
    let mut s = String::with_capacity(3);
    s.push(if read { 'r' } else { '-' });
    s.push(if write { 'w' } else { '-' });
    s.push(if exec { 'x' } else { '-' });
    s
}

/// 规范化远程路径，将 Windows 反斜杠替换为正斜杠
///
/// 远程服务器（Linux）只接受正斜杠路径分隔符，
/// 在 Windows 上 PathBuf::join 会产生反斜杠，必须转换。
pub(crate) fn normalize_remote_path(path: &PathBuf) -> PathBuf {
    PathBuf::from(path.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试 SftpOpsError::Connection Display 输出
    #[test]
    fn test_sftp_ops_error_display_connection() {
        assert_eq!(
            SftpOpsError::Connection("refused".into()).to_string(),
            crate::t!("sftp-error-connection", message = "refused")
        );
    }

    /// 测试 SftpOpsError::Operation Display 输出
    #[test]
    fn test_sftp_ops_error_display_operation() {
        assert_eq!(
            SftpOpsError::Operation("not found".into()).to_string(),
            crate::t!("sftp-error-operation", message = "not found")
        );
    }

    /// 测试 SftpOpsError::LocalIo Display 输出
    #[test]
    fn test_sftp_ops_error_display_local_io() {
        assert_eq!(
            SftpOpsError::LocalIo("disk full".into()).to_string(),
            crate::t!("sftp-error-local-io", message = "disk full")
        );
    }

    /// 测试 SftpOpsError::NoCredentials Display 输出
    #[test]
    fn test_sftp_ops_error_display_no_credentials() {
        assert_eq!(
            SftpOpsError::NoCredentials("no key".into()).to_string(),
            crate::t!("sftp-error-no-credentials", message = "no key")
        );
    }

    /// 测试 SftpOpsError::Cancelled Display 输出
    #[test]
    fn test_sftp_ops_error_display_cancelled() {
        assert_eq!(
            SftpOpsError::Cancelled.to_string(),
            crate::t!("sftp-error-transfer-cancelled")
        );
    }

    /// 测试从 std::io::Error 转换为 SftpOpsError
    #[test]
    fn test_sftp_ops_error_from_io_error() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "file not found");
        let ops_err: SftpOpsError = io_err.into();
        assert!(matches!(ops_err, SftpOpsError::LocalIo(_)));
    }

    /// 测试从 infinishell_sftp::SftpError 转换为 SftpOpsError
    #[test]
    fn test_sftp_ops_error_from_sftp_error() {
        let sftp_err = infinishell_sftp::SftpError::General("test error".into());
        let ops_err: SftpOpsError = sftp_err.into();
        assert!(matches!(ops_err, SftpOpsError::Operation(_)));
    }

    /// 测试 shellexpand_path 展开 ~/ 路径
    #[test]
    fn test_shellexpand_path_home() {
        let home = dirs::home_dir().unwrap_or_default();
        let result = shellexpand_path("~/test");
        if !home.as_os_str().is_empty() {
            assert!(!result.starts_with('~'));
            assert!(result.contains("test"));
        }
    }

    /// 测试 shellexpand_path 不变绝对路径
    #[test]
    fn test_shellexpand_path_absolute() {
        let result = shellexpand_path("/absolute/path");
        assert_eq!(result, "/absolute/path");
    }

    /// 测试 shellexpand_path 不变相对路径
    #[test]
    fn test_shellexpand_path_relative() {
        let result = shellexpand_path("relative/path");
        assert_eq!(result, "relative/path");
    }

    /// 测试 shellexpand_path 仅 ~ 不展开
    #[test]
    fn test_shellexpand_path_tilde_only() {
        let result = shellexpand_path("~");
        assert_eq!(result, "~");
    }

    /// 测试 shellexpand_path 空路径
    #[test]
    fn test_shellexpand_path_empty() {
        let result = shellexpand_path("");
        assert_eq!(result, "");
    }

    // ==================== bool_to_rwx 测试 ====================

    /// 测试全部权限 rwx
    #[test]
    fn test_bool_to_rwx_all_true() {
        assert_eq!(bool_to_rwx(true, true, true), "rwx");
    }

    /// 测试全部无权限
    #[test]
    fn test_bool_to_rwx_all_false() {
        assert_eq!(bool_to_rwx(false, false, false), "---");
    }

    /// 测试仅读权限
    #[test]
    fn test_bool_to_rwx_read_only() {
        assert_eq!(bool_to_rwx(true, false, false), "r--");
    }

    /// 测试仅写权限
    #[test]
    fn test_bool_to_rwx_write_only() {
        assert_eq!(bool_to_rwx(false, true, false), "-w-");
    }

    /// 测试仅执行权限
    #[test]
    fn test_bool_to_rwx_exec_only() {
        assert_eq!(bool_to_rwx(false, false, true), "--x");
    }

    /// 测试读写权限
    #[test]
    fn test_bool_to_rwx_read_write() {
        assert_eq!(bool_to_rwx(true, true, false), "rw-");
    }

    /// 测试读执行权限
    #[test]
    fn test_bool_to_rwx_read_exec() {
        assert_eq!(bool_to_rwx(true, false, true), "r-x");
    }

    /// 测试写执行权限
    #[test]
    fn test_bool_to_rwx_write_exec() {
        assert_eq!(bool_to_rwx(false, true, true), "-wx");
    }

    /// 测试返回值长度始终为 3
    #[test]
    fn test_bool_to_rwx_length() {
        for r in [true, false] {
            for w in [true, false] {
                for x in [true, false] {
                    assert_eq!(bool_to_rwx(r, w, x).len(), 3);
                }
            }
        }
    }

    /// 测试每个位置字符只可能是目标字符
    #[test]
    fn test_bool_to_rwx_valid_chars() {
        for r in [true, false] {
            for w in [true, false] {
                for x in [true, false] {
                    let s = bool_to_rwx(r, w, x);
                    let chars: Vec<char> = s.chars().collect();
                    assert!((chars[0] == 'r') || (chars[0] == '-'));
                    assert!((chars[1] == 'w') || (chars[1] == '-'));
                    assert!((chars[2] == 'x') || (chars[2] == '-'));
                }
            }
        }
    }

    // ==================== SftpOpsError 边界场景测试 ====================

    /// 测试 SftpOpsError::Connection 空消息
    #[test]
    fn test_sftp_ops_error_connection_empty() {
        assert_eq!(
            SftpOpsError::Connection(String::new()).to_string(),
            crate::t!("sftp-error-connection", message = "")
        );
    }

    /// 测试 SftpOpsError::Operation 空消息
    #[test]
    fn test_sftp_ops_error_operation_empty() {
        assert_eq!(
            SftpOpsError::Operation(String::new()).to_string(),
            crate::t!("sftp-error-operation", message = "")
        );
    }

    /// 测试 SftpOpsError::LocalIo 空消息
    #[test]
    fn test_sftp_ops_error_local_io_empty() {
        assert_eq!(
            SftpOpsError::LocalIo(String::new()).to_string(),
            crate::t!("sftp-error-local-io", message = "")
        );
    }

    /// 测试 SftpOpsError::NoCredentials 空消息
    #[test]
    fn test_sftp_ops_error_no_credentials_empty() {
        assert_eq!(
            SftpOpsError::NoCredentials(String::new()).to_string(),
            crate::t!("sftp-error-no-credentials", message = "")
        );
    }

    /// 测试 SftpOpsError::Cancelled 始终为固定文本
    #[test]
    fn test_sftp_ops_error_cancelled_consistent() {
        let s1 = SftpOpsError::Cancelled.to_string();
        let s2 = SftpOpsError::Cancelled.to_string();
        assert_eq!(s1, s2);
        assert_eq!(s1, crate::t!("sftp-error-transfer-cancelled"));
    }

    /// 测试 shellexpand_path 多级 ~/ 展开
    #[test]
    fn test_shellexpand_path_home_nested() {
        let result = shellexpand_path("~/a/b/c");
        assert!(!result.starts_with('~'));
        assert!(result.contains("a/b/c"));
    }

    /// 测试 shellexpand_path 仅 ~ 后跟 / 无附加路径
    #[test]
    fn test_shellexpand_path_home_root() {
        let result = shellexpand_path("~/");
        let home = dirs::home_dir().unwrap_or_default();
        if !home.as_os_str().is_empty() {
            assert!(!result.starts_with('~'));
        }
    }
}
