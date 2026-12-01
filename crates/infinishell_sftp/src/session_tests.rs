use std::cell::Cell;
use std::fs;
use std::path::Path;

use command::{blocking::Command, Stdio};
use ssh_key::PublicKey;
use tempfile::tempdir;

use super::{HostTrust, SftpError};

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
const OTHER: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA6rWI3G2sz07DnfFlrouTcysQlj2P+jpNSOEWD9OJ3X";

fn config(host: &str, port: u16, user: &Path, global: &Path) -> String {
    format!(
        "hostname {host}\nport {port}\nrevokedhostkeys none\nhostkeyalgorithms ecdsa-sha2-nistp256,ssh-ed25519,rsa-sha2-512\nuserknownhostsfile {}\nglobalknownhostsfile {}\n",
        user.display(),
        global.display()
    )
}

fn attempt(trust: &HostTrust, key: &str) -> Result<(), SftpError> {
    let wire = PublicKey::from_openssh(key).unwrap().to_bytes().unwrap();
    let called = Cell::new(0);
    let result = trust.authenticate(Some(&wire), || {
        called.set(called.get() + 1);
        Ok(())
    });
    assert_eq!(called.get(), usize::from(result.is_ok()));
    result
}

#[test]
fn known_pin_and_revocation_across_stores_precede_authentication() {
    let root = tempdir().unwrap();
    let user = root.path().join("user");
    let global = root.path().join("global");
    let trust = HostTrust::from_openssh(&config("Sftp.Example", 22, &user, &global)).unwrap();
    assert!(matches!(
        attempt(&trust, KEY),
        Err(SftpError::HostKeyUnknown(_))
    ));
    fs::write(&user, format!("sftp.example {KEY}\n")).unwrap();
    fs::write(
        &global,
        "other.example future-certificate opaque-binary-field",
    )
    .unwrap();
    attempt(&trust, KEY).unwrap();
    assert_eq!(
        trust
            .host_key_preferences(&["ecdsa-sha2-nistp256", "ssh-ed25519", "ssh-rsa"])
            .unwrap(),
        "ssh-ed25519,ecdsa-sha2-nistp256"
    );
    assert!(matches!(
        trust.host_key_preferences(&["ssh-rsa"]),
        Err(SftpError::HostTrustUnavailable)
    ));
    assert!(matches!(
        attempt(&trust, OTHER),
        Err(SftpError::HostKeyRejected(_))
    ));
    fs::write(&global, format!("@revoked *.example {KEY}\n")).unwrap();
    assert!(matches!(
        attempt(&trust, KEY),
        Err(SftpError::HostKeyRejected(_))
    ));
    fs::write(&user, "").unwrap();
    fs::write(&global, format!("@cert-authority *.example {KEY}\n")).unwrap();
    assert!(matches!(
        attempt(&trust, KEY),
        Err(SftpError::HostTrustUnavailable)
    ));
}

#[test]
fn nonstandard_ports_negations_and_hashes_select_only_their_endpoint() {
    let root = tempdir().unwrap();
    let user = root.path().join("user");
    let global = root.path().join("global");
    let config_at =
        |host, port| HostTrust::from_openssh(&config(host, port, &user, &global)).unwrap();
    let trust = config_at("sftp.example", 2222);
    fs::write(&user, format!("sftp.example {KEY}\n")).unwrap();
    assert!(matches!(
        attempt(&trust, KEY),
        Err(SftpError::HostKeyUnknown(_))
    ));
    fs::write(&user, format!("[sftp.example]:2222 {KEY}\n")).unwrap();
    attempt(&trust, KEY).unwrap();
    fs::write(&user, format!("*.example,!sftp.example {KEY}\n")).unwrap();
    assert!(matches!(
        attempt(&config_at("sftp.example", 22), KEY),
        Err(SftpError::HostKeyUnknown(_))
    ));
    attempt(&config_at("other.example", 22), KEY).unwrap();
    fs::write(
        &user,
        format!("|1|MDEyMzQ1Njc4OWFiY2RlZmdoaWo=|HeX2KowECa4CPR7zcwF39QxBU8g= {KEY}\n"),
    )
    .unwrap();
    attempt(&trust, KEY).unwrap();
    assert!(matches!(
        attempt(&config_at("sftp.example", 22), KEY),
        Err(SftpError::HostKeyUnknown(_))
    ));
}

#[test]
fn unsupported_policy_unreadable_or_malformed_sources_block_authentication() {
    let root = tempdir().unwrap();
    let user = root.path().join("user");
    let global = root.path().join("global");
    let config = config("test.example", 22, &user, &global);
    fs::write(&user, format!("test.example {KEY}\n")).unwrap();
    for extra in [
        "revokedhostkeys /separate-revocations",
        "knownhostscommand helper",
        "checkhostip yes",
        "proxyjump bastion",
        "hostkeyalias alias",
        "hostkeyalias none",
        "userknownhostsfile /custom/store /other/store",
    ] {
        assert!(matches!(
            HostTrust::from_openssh(&format!("{config}{extra}\n")),
            Err(SftpError::HostTrustUnavailable)
        ));
    }
    let trust = HostTrust::from_openssh(&config).unwrap();
    fs::write(&global, format!("@unsupported test.example {KEY}")).unwrap();
    assert!(matches!(
        attempt(&trust, KEY),
        Err(SftpError::HostTrustUnavailable)
    ));
    fs::remove_file(&global).unwrap();
    fs::create_dir(&global).unwrap();
    assert!(matches!(
        attempt(&trust, KEY),
        Err(SftpError::HostTrustUnavailable)
    ));
    assert!(matches!(
        trust.authenticate(None, || panic!("未经校验不得认证")),
        Err(SftpError::HostTrustUnavailable)
    ));
}

#[test]
fn native_default_roots_preserve_spaces_and_unexpanded_tokens() {
    let root = tempdir().unwrap();
    let home = root.path().join("SFTP User");
    let global = root.path().join("System Data");
    let pin = home.join(".ssh").join("known_hosts");
    fs::create_dir_all(pin.parent().unwrap()).unwrap();
    fs::write(&pin, format!("[2001:db8::1]:2222 {KEY}\n")).unwrap();
    fs::create_dir_all(global.join("ssh")).unwrap();
    for user in [
        "~/.ssh/known_hosts ~/.ssh/known_hosts2".to_owned(),
        format!(
            "{} {}",
            pin.display(),
            home.join(".ssh").join("known_hosts2").display()
        ),
    ] {
        let config = format!("hostname 2001:db8::1\nport 2222\nhostkeyalgorithms ssh-ed25519\nuserknownhostsfile {user}\nglobalknownhostsfile __PROGRAMDATA__/ssh/ssh_known_hosts __PROGRAMDATA__/ssh/ssh_known_hosts2\n");
        let trust = HostTrust::from_config(&config, Some(&home), Some(&global)).unwrap();
        attempt(&trust, KEY).unwrap();
        let revoked = global.join("ssh").join("ssh_known_hosts2");
        fs::write(&revoked, format!("@revoked [2001:db8::1]:2222 {KEY}\n")).unwrap();
        assert!(matches!(
            attempt(&trust, KEY),
            Err(SftpError::HostKeyRejected(_))
        ));
        fs::remove_file(revoked).unwrap();
    }
}

#[test]
fn installed_openssh_default_loopback_policy_is_supported() {
    // 使用空配置解析本机客户端默认值，不读取用户的 SSH 配置，也不发起 TCP 握手。
    let dir = tempdir().unwrap();
    let config = dir.path().join("ssh_config");
    fs::write(&config, "").unwrap();
    #[cfg(windows)]
    let ssh = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32")
        .join("OpenSSH")
        .join("ssh.exe");
    #[cfg(not(windows))]
    let ssh = "ssh";
    let output = Command::new(ssh)
        .args(["-G", "-T", "-F"])
        .arg(config)
        .args(["-l", "release-test", "--", "localhost"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let trust = HostTrust::from_openssh(std::str::from_utf8(&output.stdout).unwrap()).unwrap();
    assert_eq!(trust.endpoint(), ("localhost", 22));
}
