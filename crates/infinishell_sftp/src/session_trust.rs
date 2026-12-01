//! 独立的 SFTP 连接只接受与实际连接端点匹配的 OpenSSH 主机公钥。

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use glob::Pattern;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use ssh_key::known_hosts::{Entry, HostPatterns, Marker};
use ssh_key::{HashAlg, PublicKey};

use crate::error::SftpError;

pub struct HostTrust {
    host: String,
    port: u16,
    identity: String,
    algorithms: Vec<String>,
    required_rsa_bits: u32,
    files: Vec<PathBuf>,
}

impl HostTrust {
    /// 从本机 ssh -G 的有效配置提取与直连 SFTP 相同的端点和信任库。
    pub fn from_openssh(config: &str) -> Result<Self, SftpError> {
        #[cfg(windows)]
        let program_data =
            dirs_sys::known_folder(windows_sys::Win32::UI::Shell::FOLDERID_ProgramData);
        #[cfg(not(windows))]
        let program_data: Option<PathBuf> = None;
        Self::from_config(config, dirs::home_dir().as_deref(), program_data.as_deref())
    }

    pub(super) fn from_config(
        config: &str,
        home: Option<&Path>,
        program_data: Option<&Path>,
    ) -> Result<Self, SftpError> {
        let mut host = None;
        let mut port = None;
        let mut algorithms = None;
        let mut required_rsa_bits = 1024;
        let mut user_files = None;
        let mut global_files = None;
        for line in config.lines() {
            let Some((name, value)) = line.split_once(' ') else {
                continue;
            };
            let value = value.trim();
            match name {
                "hostname" => host = Some(value.to_ascii_lowercase()),
                "hostkeyalgorithms" => {
                    algorithms = Some(value.split(',').map(str::to_owned).collect())
                }
                "requiredrsasize" => {
                    required_rsa_bits =
                        value.parse().map_err(|_| SftpError::HostTrustUnavailable)?;
                }
                "port" => port = value.parse::<u16>().ok().filter(|p| *p != 0),
                "userknownhostsfile" => user_files = Some(trust_paths(value, home, program_data)?),
                "globalknownhostsfile" => {
                    global_files = Some(trust_paths(value, home, program_data)?)
                }
                // 这些选项会改变端点、信任身份或信任来源。直接使用 SSH2 无法等价执行。
                // 未配置的 HostKeyAlias 不输出；显式设置的任意值都是主机别名。
                "hostkeyalias" => return Err(SftpError::HostTrustUnavailable),
                "revokedhostkeys" | "knownhostscommand" | "proxycommand" | "proxyjump"
                    if !value.eq_ignore_ascii_case("none") =>
                {
                    return Err(SftpError::HostTrustUnavailable);
                }
                "verifyhostkeydns" | "checkhostip" if !matches!(value, "no" | "false") => {
                    return Err(SftpError::HostTrustUnavailable);
                }
                _ => {}
            }
        }
        let host = host
            .filter(|s| !s.is_empty())
            .ok_or(SftpError::HostTrustUnavailable)?;
        let port = port.ok_or(SftpError::HostTrustUnavailable)?;
        let identity = if port == 22 {
            host.clone()
        } else {
            format!("[{host}]:{port}")
        };
        let mut files = user_files.ok_or(SftpError::HostTrustUnavailable)?;
        files.extend(global_files.ok_or(SftpError::HostTrustUnavailable)?);
        if files.is_empty() {
            return Err(SftpError::HostTrustUnavailable);
        }
        Ok(Self {
            host,
            port,
            identity,
            algorithms: algorithms.ok_or(SftpError::HostTrustUnavailable)?,
            required_rsa_bits,
            files,
        })
    }

    pub(super) fn endpoint(&self) -> (&str, u16) {
        (&self.host, self.port)
    }

    pub(super) fn authenticate(
        &self,
        server_key: Option<&[u8]>,
        authenticate: impl FnOnce() -> Result<(), SftpError>,
    ) -> Result<(), SftpError> {
        self.verify(server_key)?;
        authenticate()
    }

    fn verify(&self, server_key: Option<&[u8]>) -> Result<(), SftpError> {
        let server_key = PublicKey::from_bytes(server_key.ok_or(SftpError::HostTrustUnavailable)?)
            .map_err(|_| SftpError::HostTrustUnavailable)?;
        if let Some(rsa) = server_key.key_data().rsa() {
            let modulus = rsa
                .n()
                .as_positive_bytes()
                .ok_or(SftpError::HostTrustUnavailable)?;
            let bits = rsa.key_size().saturating_sub(
                modulus
                    .first()
                    .ok_or(SftpError::HostTrustUnavailable)?
                    .leading_zeros(),
            );
            if bits < self.required_rsa_bits {
                return Err(SftpError::HostTrustUnavailable);
            }
        }
        let identity_with_fingerprint = || {
            format!(
                "{} ({})",
                self.identity,
                server_key.fingerprint(HashAlg::Sha256)
            )
        };
        let mut trusted = false;
        let mut host_has_pin = false;
        let mut host_has_ca = false;
        for entry in self.matching_entries()? {
            let same_key = entry.public_key().key_data() == server_key.key_data();
            match entry.marker() {
                Some(Marker::Revoked) if same_key => {
                    return Err(SftpError::HostKeyRejected(identity_with_fingerprint()));
                }
                // CA 记录只授权证书，不能将 CA 公钥作为普通服务器公钥。
                Some(Marker::CertAuthority) => host_has_ca = true,
                Some(Marker::Revoked) => {}
                None => {
                    host_has_pin = true;
                    trusted |= same_key;
                }
            }
        }
        if trusted {
            Ok(())
        } else if host_has_pin {
            Err(SftpError::HostKeyRejected(identity_with_fingerprint()))
        } else if host_has_ca {
            Err(SftpError::HostTrustUnavailable)
        } else {
            Err(SftpError::HostKeyUnknown(identity_with_fingerprint()))
        }
    }

    pub(super) fn host_key_preferences(&self, supported: &[&str]) -> Result<String, SftpError> {
        let entries = self.matching_entries()?;
        // 同时受 OpenSSH 配置和 libssh2 编译能力约束。优先选已有的主机密钥，避免因算法偏好不同而误报更换。
        let (mut known, other): (Vec<_>, Vec<_>) = self
            .algorithms
            .iter()
            .map(String::as_str)
            .filter(|alg| supported.contains(alg) && !alg.ends_with("-cert-v01@openssh.com"))
            .partition(|alg| {
                let key_algorithm = match *alg {
                    "rsa-sha2-256" | "rsa-sha2-512" => "ssh-rsa",
                    raw => raw,
                };
                entries.iter().any(|entry| {
                    entry.marker().is_none()
                        && entry.public_key().algorithm().as_str() == key_algorithm
                })
            });
        known.extend(other);
        if known.is_empty() {
            return Err(SftpError::HostTrustUnavailable);
        }
        Ok(known.join(","))
    }

    fn matching_entries(&self) -> Result<Vec<Entry>, SftpError> {
        let mut entries = Vec::new();
        for path in &self.files {
            let contents = match fs::read(path) {
                Ok(contents) => contents,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    // 缺省库可以不存在；配置中仍有链接而目标已丢失时，不能跳过其中可能的撤销项。
                    match fs::symlink_metadata(path) {
                        Err(missing) if missing.kind() == ErrorKind::NotFound => continue,
                        _ => return Err(SftpError::HostTrustUnavailable),
                    }
                }
                Err(_) => return Err(SftpError::HostTrustUnavailable),
            };
            for line in contents.split(|byte| *byte == b'\n') {
                // 注释可使用本地编码。只解析参与信任判定的字段。
                let mut fields = line
                    .split(|b| b.is_ascii_whitespace())
                    .filter(|s| !s.is_empty());
                let Some(first) = fields.next() else { continue };
                if first.starts_with(b"#") {
                    continue;
                }
                let (marker, hosts) = if first.starts_with(b"@") {
                    (
                        Some(first),
                        fields.next().ok_or(SftpError::HostTrustUnavailable)?,
                    )
                } else {
                    (None, first)
                };
                let field =
                    |bytes| std::str::from_utf8(bytes).map_err(|_| SftpError::HostTrustUnavailable);
                let hosts = field(hosts)?;
                let patterns = hosts.parse().map_err(|_| SftpError::HostTrustUnavailable)?;
                if !matches_host(&patterns, &self.identity)? {
                    continue;
                }
                let algorithm = field(fields.next().ok_or(SftpError::HostTrustUnavailable)?)?;
                let key = field(fields.next().ok_or(SftpError::HostTrustUnavailable)?)?;
                let entry = if let Some(marker) = marker {
                    format!("{} {hosts} {algorithm} {key}", field(marker)?)
                } else {
                    format!("{hosts} {algorithm} {key}")
                };
                entries.push(entry.parse().map_err(|_| SftpError::HostTrustUnavailable)?);
            }
        }
        Ok(entries)
    }
}

fn trust_paths(
    value: &str,
    home: Option<&Path>,
    program_data: Option<&Path>,
) -> Result<Vec<PathBuf>, SftpError> {
    if value == "none" {
        return Ok(Vec::new());
    }
    if value.is_empty() || value.contains(['%', '$', '"', '\'']) {
        return Err(SftpError::HostTrustUnavailable);
    }
    // ssh -G 输出未加引号的路径列表。先识别操作系统给出的完整根目录，保留用户名中的空格。
    // 无从区分文件名空格与额外相对路径时，保守拒绝，避免漏读撤销记录。
    let normalize = |s: &str| {
        if cfg!(windows) {
            s.replace('\\', "/")
        } else {
            s.to_owned()
        }
    };
    let roots = [(home, "~"), (program_data, "__PROGRAMDATA__")];
    let roots =
        roots.map(|(path, token)| (path, token, path.and_then(Path::to_str).map(&normalize)));
    let value = normalize(value);
    let mut remaining = value.as_str();
    let mut paths = Vec::new();
    while !remaining.is_empty() {
        let mut base = None;
        for (root, token, expanded) in &roots {
            let Some(root) = root else { continue };
            for prefix in [Some(*token), expanded.as_deref()].into_iter().flatten() {
                if let Some(rest) = remaining
                    .strip_prefix(prefix)
                    .and_then(|rest| rest.strip_prefix('/'))
                {
                    remaining = rest;
                    base = Some(root);
                    break;
                }
            }
            if base.is_some() {
                break;
            }
        }
        let (word, rest) = remaining
            .split_once(char::is_whitespace)
            .unwrap_or((remaining, ""));
        let path = if let Some(base) = base {
            // 不能让第二个绝对路径或 Windows 盘符覆盖已确认的基址。
            let suffix = Path::new(word);
            if word.is_empty()
                || suffix.has_root()
                || matches!(suffix.components().next(), Some(Component::Prefix(_)))
            {
                return Err(SftpError::HostTrustUnavailable);
            }
            base.join(suffix)
        } else {
            PathBuf::from(word)
        };
        if !path.is_absolute() {
            return Err(SftpError::HostTrustUnavailable);
        }
        paths.push(path);
        remaining = rest.trim_start();
    }
    // 对自定义多路径，ssh -G 未保留引号，无法证明它们是多份库还是一个包含空格的文件名。
    if paths.len() > 1 {
        let is_default_pair =
            |dir: &Path, name: &str| paths == [dir.join(name), dir.join(format!("{name}2"))];
        let user_defaults = home.is_some_and(|h| is_default_pair(&h.join(".ssh"), "known_hosts"));
        let system_defaults = program_data
            .is_some_and(|p| is_default_pair(&p.join("ssh"), "ssh_known_hosts"))
            || (cfg!(unix) && is_default_pair(Path::new("/etc/ssh"), "ssh_known_hosts"));
        if !user_defaults && !system_defaults {
            return Err(SftpError::HostTrustUnavailable);
        }
    }
    Ok(paths)
}

fn matches_host(patterns: &HostPatterns, identity: &str) -> Result<bool, SftpError> {
    match patterns {
        HostPatterns::HashedName { salt, hash } => {
            // OpenSSH 的 |1| 记录使用 HMAC-SHA1 隐藏主机名，与主机密钥签名算法无关。
            if salt.len() != 20 {
                return Err(SftpError::HostTrustUnavailable);
            }
            let mut mac =
                Hmac::<Sha1>::new_from_slice(salt).map_err(|_| SftpError::HostTrustUnavailable)?;
            mac.update(identity.as_bytes());
            Ok(mac.verify_slice(hash).is_ok())
        }
        HostPatterns::Patterns(patterns) => {
            let mut matched = false;
            for pattern in patterns {
                let (negated, pattern) = pattern
                    .strip_prefix('!')
                    .map_or((false, pattern.as_str()), |p| (true, p));
                if pattern.is_empty() || pattern.starts_with('|') {
                    return Err(SftpError::HostTrustUnavailable);
                }
                // OpenSSH 只把 * 和 ? 当作通配符，端口和 IPv6 外围方括号按字面量匹配。
                let mut glob = String::new();
                for c in pattern.to_ascii_lowercase().chars() {
                    match c {
                        '[' => glob.push_str("[[]"),
                        ']' => glob.push_str("[]]"),
                        '*' if glob.ends_with('*') => {}
                        _ => glob.push(c),
                    }
                }
                if Pattern::new(&glob)
                    .map_err(|_| SftpError::HostTrustUnavailable)?
                    .matches(identity)
                {
                    if negated {
                        return Ok(false);
                    }
                    matched = true;
                }
            }
            Ok(matched)
        }
    }
}
