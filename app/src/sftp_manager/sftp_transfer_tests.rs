use super::*;

fn download_for_test(
    target: &Path,
    cancel: &AtomicBool,
    write: impl FnOnce(fs::File) -> Result<(), SftpOpsError>,
) -> Result<(), SftpOpsError> {
    TransferDestination::Local.stage_file(target, cancel, |p| Ok(fs::File::create_new(p)?), write)
}

#[test]
fn overlapping_transfers_keep_existing_files_and_release_the_reservation() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("report");
    let old_partial = target.with_extension("sftp_partial");
    let old_backup = target.with_extension("sftp_backup");
    fs::write(&target, b"previous").unwrap();
    fs::write(&old_partial, b"user partial").unwrap();
    fs::write(&old_backup, b"user backup").unwrap();
    let flag = AtomicBool::new(false);
    download_for_test(&target, &flag, |mut first| {
        first.write_all(b"first")?;
        assert!(download_for_test(&target, &flag, |_| panic!("第二次传输不应取得文件")).is_err());
        assert_eq!(fs::read(&target)?, b"previous");
        Ok(())
    })
    .unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"first");

    assert!(matches!(
        download_for_test(&target, &flag, |mut second| {
            second.write_all(b"second")?;
            flag.store(true, Ordering::SeqCst);
            Ok(())
        }),
        Err(SftpOpsError::Cancelled)
    ));
    assert_eq!(fs::read(&target).unwrap(), b"first");
    assert_eq!(fs::read(&old_partial).unwrap(), b"user partial");
    assert_eq!(fs::read(&old_backup).unwrap(), b"user backup");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 3);
}

#[test]
fn opening_a_colliding_partial_never_removes_or_truncates_it() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("report");
    let cancel = AtomicBool::new(false);
    let result = TransferDestination::Local.stage_file(
        &target,
        &cancel,
        |path| {
            fs::write(path, b"existing entry")?;
            Ok(fs::File::create_new(path)?)
        },
        |_: fs::File| panic!("不能写入已存在的文件"),
    );
    assert!(result.is_err());
    let stage = fs::read_dir(root.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read(stage.join("partial")).unwrap(), b"existing entry");
}

#[cfg(unix)]
#[test]
fn a_symlink_at_the_reservation_is_left_untouched() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let target = root.path().join("report");
    symlink(
        elsewhere.path(),
        root.path().join(".infinishell-sftp-report"),
    )
    .unwrap();
    fs::write(
        elsewhere.path().join("partial"),
        b"owned by another transfer",
    )
    .unwrap();
    assert!(
        download_for_test(&target, &AtomicBool::new(false), |_| panic!("禁止跟随链接")).is_err()
    );
    assert_eq!(
        fs::read(elsewhere.path().join("partial")).unwrap(),
        b"owned by another transfer"
    );
}

#[test]
fn long_destination_still_fits_the_filesystem_component_limit() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("r".repeat(250));
    download_for_test(&target, &AtomicBool::new(false), |mut file| {
        Ok(file.write_all(b"finished")?)
    })
    .unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"finished");
}

#[cfg(target_os = "linux")]
#[test]
fn non_utf8_destination_is_preserved() {
    use std::os::unix::ffi::OsStringExt as _;

    let root = tempfile::tempdir().unwrap();
    let target = root
        .path()
        .join(std::ffi::OsString::from_vec(vec![0xff; 250]));
    download_for_test(&target, &AtomicBool::new(false), |mut file| {
        Ok(file.write_all(b"finished")?)
    })
    .unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"finished");
}

#[test]
fn write_failure_cleans_only_the_staged_file() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("report");
    fs::write(&target, b"old").unwrap();
    let flag = AtomicBool::new(false);
    assert!(
        download_for_test(&target, &flag, |mut file| {
            file.write_all(b"partial")?;
            Err(SftpOpsError::Operation("interrupted".into()))
        })
        .is_err()
    );
    assert_eq!(fs::read(&target).unwrap(), b"old");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

// 用本地文件系统模拟 SFTP v3 的拒绝覆盖语义，核实每个失败路径最终留下的内容。
fn rename_no_replace(from: &Path, to: &Path) -> Result<(), SftpOpsError> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into());
    }
    Ok(fs::rename(from, to)?)
}

#[test]
fn backup_replacement_restores_original_on_publish_failure() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target");
    let partial = root.path().join("partial");
    let backup = root.path().join("original");
    fs::write(&target, b"old").unwrap();
    let result = replace_with_backup(&partial, &target, &backup, rename_no_replace, |p| {
        Ok(fs::remove_file(p)?)
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&target).unwrap(), b"old");
    assert!(!backup.exists());
}

#[test]
fn backup_replacement_preserves_both_files_if_target_is_taken_during_rollback() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target");
    let partial = root.path().join("partial");
    let backup = root.path().join("original");
    fs::write(&target, b"old").unwrap();
    fs::write(&partial, b"new").unwrap();
    let result = replace_with_backup(
        &partial,
        &target,
        &backup,
        |from, to| {
            if from == partial {
                fs::write(&target, b"other writer")?;
            }
            rename_no_replace(from, to)
        },
        |p| Ok(fs::remove_file(p)?),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains(backup.to_str().unwrap())
    );
    assert_eq!(fs::read(&target).unwrap(), b"other writer");
    assert_eq!(fs::read(&partial).unwrap(), b"new");
    assert_eq!(fs::read(&backup).unwrap(), b"old");
}

#[test]
fn backup_replacement_removes_only_its_own_backup_on_success() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target");
    let partial = root.path().join("partial");
    let backup = root.path().join("original");
    fs::write(&target, b"old").unwrap();
    fs::write(&partial, b"new").unwrap();
    fs::write(&backup, b"existing recovery file").unwrap();
    assert!(
        replace_with_backup(&partial, &target, &backup, rename_no_replace, |p| Ok(
            fs::remove_file(p)?
        ))
        .is_err()
    );
    assert_eq!(fs::read(&backup).unwrap(), b"existing recovery file");
    assert_eq!(fs::read(&target).unwrap(), b"old");
    let free_backup = root.path().join("unused");
    replace_with_backup(&partial, &target, &free_backup, rename_no_replace, |p| {
        Ok(fs::remove_file(p)?)
    })
    .unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_eq!(fs::read(&backup).unwrap(), b"existing recovery file");
    assert!(!free_backup.exists());
}

/// 由隔离的 loopback SSH/SFTP 夹具提供临时公钥和受信任端口；缺少夹具时显式失败。
#[cfg(unix)]
#[test]
#[ignore = "需要一次性本机 SFTP 夹具"]
fn trusted_loopback_upload_and_download() {
    let fixture =
        PathBuf::from(std::env::var_os("INFINISHELL_SFTP_FIXTURE").expect("缺少 SFTP 夹具路径"));
    let round = PathBuf::from(std::env::var_os("TMPDIR").expect("缺少本轮临时目录"));
    assert_eq!(
        fixture.canonicalize().unwrap().parent(),
        Some(round.canonicalize().unwrap().as_path())
    );
    let port: u16 = fs::read_to_string(fixture.join("port"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(port > 1023);
    let user_known_hosts = format!(
        "UserKnownHostsFile={}",
        fixture.join("known_hosts").display()
    );
    let config = Command::new("ssh")
        .args([
            "-G",
            "-F",
            "/dev/null",
            "-o",
            &user_known_hosts,
            "-o",
            "GlobalKnownHostsFile=none",
            "-p",
            &port.to_string(),
            "-l",
            "fixture",
            "--",
            "127.0.0.1",
        ])
        .output()
        .unwrap();
    assert!(config.status.success());
    let trust = HostTrust::from_openssh(std::str::from_utf8(&config.stdout).unwrap()).unwrap();
    let auth = AuthMethod::PublicKey {
        key_path: fixture.join("client"),
        passphrase: None,
    };
    let session =
        SftpSession::connect(&trust, "fixture", auth, Some(Duration::from_secs(10))).unwrap();
    let sftp = session.sftp().unwrap();
    let local = tempfile::tempdir().unwrap();
    let source = local.path().join("source.bin");
    let received = local.path().join("received.bin");
    let payload: Vec<u8> = (0..100_000u32).map(|n| (n % 251) as u8).collect();
    fs::write(&source, &payload).unwrap();
    fs::write(&received, b"previous download").unwrap();
    let target = Path::new("roundtrip.bin");
    let mut old = sftp.open(target, OpenOptions::create_new()).unwrap();
    old.write_all(b"previous upload").unwrap();
    old.close().unwrap();
    let flag = AtomicBool::new(false);
    upload_file_streaming(&sftp, &source, target, None, &flag).unwrap();
    assert_eq!(sftp.stat(target).unwrap().size, payload.len() as u64);
    download_file_streaming(&sftp, target, &received, None, &flag).unwrap();
    assert_eq!(fs::read(received).unwrap(), payload);
    let names: Vec<_> = sftp
        .read_dir(Path::new("."))
        .unwrap()
        .into_iter()
        .map(|entry| entry.name)
        .filter(|name| name != "." && name != "..")
        .collect();
    assert_eq!(names, ["roundtrip.bin"]);
    drop(sftp);
    session.disconnect().unwrap();
}
