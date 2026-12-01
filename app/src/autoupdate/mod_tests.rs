use std::sync::Arc;

use chrono::{Local, TimeZone};
use settings::{Setting as _, SettingsManager};
use warp_core::execution_mode::{AppExecutionMode, ExecutionMode};
use warpui::{App, ModelHandle, UpdateModel};

use super::*;
use crate::auth::{AuthManager, AuthStateProvider};
use crate::settings::AutoupdateSettings;

fn initialize_app(app: &mut App) -> ModelHandle<AutoupdateState> {
    app.add_singleton_model(|_| SettingsManager::default());
    app.update(crate::settings::init_and_register_user_preferences);
    AutoupdateSettings::register(app);
    app.add_singleton_model(|_| AuthStateProvider::new_for_test());
    app.add_singleton_model(AuthManager::new_for_test);

    app.add_model(|_| AutoupdateState::new(Arc::new(http_client::Client::new())))
}

#[test]
fn test_disabled_automatic_updates_skip_background_requests() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::App, false, ctx));
        let autoupdate_state = initialize_app(&mut app);

        app.update_model(&autoupdate_state, |autoupdate, ctx| {
            // 上游新增了 `polling_started` 闸门(onboarding 完成前所有请求都被推迟)。
            // 本用例考察的是"自动更新关闭时后台请求被丢弃、手动检查仍放行",与
            // onboarding 无关,所以模拟 onboarding 已完成。
            autoupdate.polling_started = true;

            AutoupdateSettings::handle(ctx).update(ctx, |settings, ctx| {
                settings
                    .automatic_updates_enabled
                    .set_value(false, ctx)
                    .expect("setting should update");
            });

            autoupdate.request_queue.push_back(RequestType::Poll);
            autoupdate.request_queue.push_back(RequestType::DailyCheck);
            assert_eq!(autoupdate.get_next_request(ctx), None);
            assert_eq!(autoupdate.request_queue.len(), 0);

            autoupdate.request_queue.push_back(RequestType::ManualCheck);
            assert_eq!(
                autoupdate.get_next_request(ctx),
                Some(RequestType::ManualCheck)
            );
        });
    });
}

#[test]
fn test_queueing_behavior() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::App, false, ctx));
        let autoupdate_state = initialize_app(&mut app);

        app.update_model(&autoupdate_state, |autoupdate, ctx| {
            // Simulate post-onboarding state so the polling_started gate doesn't interfere.
            autoupdate.polling_started = true;
            assert_eq!(autoupdate.get_next_request(ctx), None);
            autoupdate.request_queue.push_back(RequestType::DailyCheck);
            assert_eq!(autoupdate.request_queue.len(), 1);

            autoupdate.stage = AutoupdateStage::DownloadingUpdate;
            assert_eq!(autoupdate.get_next_request(ctx), None);
            assert_eq!(autoupdate.request_queue.len(), 1);

            autoupdate.stage = AutoupdateStage::NoUpdateAvailable;
            assert_eq!(
                autoupdate.get_next_request(ctx),
                Some(RequestType::DailyCheck)
            );
            assert_eq!(autoupdate.request_queue.len(), 0);

            autoupdate.request_queue.push_back(RequestType::Poll);
            autoupdate.request_queue.push_back(RequestType::DailyCheck);
            autoupdate.request_queue.push_back(RequestType::ManualCheck);
            assert_eq!(autoupdate.request_queue.len(), 3);
            assert_eq!(autoupdate.get_next_request(ctx), Some(RequestType::Poll));
            autoupdate.stage = AutoupdateStage::CheckingForUpdate;
            assert_eq!(autoupdate.get_next_request(ctx), None);
            assert_eq!(autoupdate.request_queue.len(), 2);
            autoupdate.stage = AutoupdateStage::NoUpdateAvailable;
            assert_eq!(
                autoupdate.get_next_request(ctx),
                Some(RequestType::DailyCheck)
            );
            assert_eq!(
                autoupdate.get_next_request(ctx),
                Some(RequestType::ManualCheck)
            );
            assert_eq!(autoupdate.request_queue.len(), 0);
        });
    });
}

#[test]
fn test_queue_behavior_sdk_mode() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::Sdk, false, ctx));
        let autoupdate_state = initialize_app(&mut app);

        app.update_model(&autoupdate_state, |autoupdate, ctx| {
            // Set polling_started so the onboarding gate doesn't mask SDK-mode filtering logic.
            autoupdate.polling_started = true;
            assert_eq!(autoupdate.get_next_request(ctx), None);
            autoupdate.request_queue.push_back(RequestType::DailyCheck);
            assert_eq!(autoupdate.request_queue.len(), 1);

            // The daily check should be ignored in SDK mode.
            assert_eq!(autoupdate.get_next_request(ctx), None);

            // Polling should be ignored in SDK mode.
            autoupdate.request_queue.push_back(RequestType::Poll);
            assert_eq!(autoupdate.request_queue.len(), 1);
            assert_eq!(autoupdate.get_next_request(ctx), None);

            // Manual checks should not be ignored in SDK mode.
            autoupdate.request_queue.push_back(RequestType::ManualCheck);
            assert_eq!(autoupdate.request_queue.len(), 1);
            assert_eq!(
                autoupdate.get_next_request(ctx),
                Some(RequestType::ManualCheck)
            );

            // If there are ignored requests, the queue skips to the next non-ignored request.
            autoupdate.request_queue.push_back(RequestType::Poll);
            autoupdate.request_queue.push_back(RequestType::Poll);
            autoupdate.request_queue.push_back(RequestType::DailyCheck);
            autoupdate.request_queue.push_back(RequestType::ManualCheck);
            assert_eq!(autoupdate.request_queue.len(), 4);
            assert_eq!(
                autoupdate.get_next_request(ctx),
                Some(RequestType::ManualCheck)
            );
            assert_eq!(autoupdate.request_queue.len(), 0);
        });
    });
}

/// In SDK (CLI) mode, `poll_for_update` must not cause any actual update check to run.
/// Poll and DailyCheck requests are discarded by `get_next_request` so that the autoupdate
/// state machine stays at `NoUpdateAvailable`. This ensures the CLI never kicks off a
/// background update-check loop.
#[test]
fn test_cli_sdk_mode_prevents_autoupdate_polling() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::Sdk, false, ctx));
        let autoupdate_state = initialize_app(&mut app);

        app.update_model(&autoupdate_state, |autoupdate, ctx| {
            // Set polling_started so the onboarding gate doesn't interfere with
            // SDK-mode filtering, which is what this test exercises.
            autoupdate.polling_started = true;
            // Simulate what the autoupdate poll loop would do: call poll_for_update.
            // In SDK mode, the Poll request enqueued by poll_for_update must be discarded
            // immediately without initiating a check (stage stays NoUpdateAvailable).
            autoupdate.poll_for_update(ctx);
            assert!(
                matches!(autoupdate.stage, AutoupdateStage::NoUpdateAvailable),
                "Stage must not advance to CheckingForUpdate in SDK mode"
            );
            assert_eq!(
                autoupdate.request_queue.len(),
                0,
                "Poll request must be discarded, not left in the queue"
            );

            // DailyCheck requests must also be discarded.
            autoupdate.request_queue.push_back(RequestType::DailyCheck);
            autoupdate.try_execute_request(ctx);
            assert!(
                matches!(autoupdate.stage, AutoupdateStage::NoUpdateAvailable),
                "DailyCheck must not trigger a check in SDK mode"
            );
            assert_eq!(autoupdate.request_queue.len(), 0);
        });
    });
}

/// Some user interactions like focusing/activating the app may trigger an update check
/// if the daily check hasn't been performed today. The daily check runs regardless of
/// login state so the server can track retention for anonymous users.
#[test]
fn test_user_usage_triggered_daily_check() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::App, false, ctx));
        let autoupdate_state = initialize_app(&mut app);
        let some_date = NaiveDate::from_ymd_opt(1991, 8, 22).unwrap();

        app.update_model(&autoupdate_state, |autoupdate, _| {
            assert!(
                autoupdate.should_make_daily_request(RequestType::DailyCheck, &some_date, true),
                "do daily check regardless of login state"
            );

            // same date with arbitrary time
            set_last_successful_daily_update_check(autoupdate, 1991, 8, 22, 4, 24, 19);
            assert!(
                !autoupdate.should_make_daily_request(RequestType::DailyCheck, &some_date, true),
                "don't do daily check again on same day"
            );
            assert!(
                autoupdate.should_make_daily_request(
                    RequestType::DailyCheck,
                    &NaiveDate::from_ymd_opt(1991, 8, 23).unwrap(),
                    false
                ),
                "do daily check on next day"
            );
        });
    });
}

#[test]
fn test_polling_triggered_daily_check() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::App, false, ctx));
        let autoupdate_state = initialize_app(&mut app);
        let some_date = NaiveDate::from_ymd_opt(1991, 8, 22).unwrap();

        app.update_model(&autoupdate_state, |autoupdate, _| {
            assert!(
                !autoupdate.should_make_daily_request(RequestType::Poll, &some_date, false),
                "don't do daily check on poll without focus"
            );

            assert!(
                autoupdate.should_make_daily_request(RequestType::Poll, &some_date, true),
                "do daily check on poll with focus"
            );

            // same date with arbitrary time
            set_last_successful_daily_update_check(autoupdate, 1991, 8, 22, 23, 57, 22);
            assert!(
                !autoupdate.should_make_daily_request(RequestType::Poll, &some_date, true),
                "don't do daily check on same day"
            );
            assert!(
                autoupdate.should_make_daily_request(
                    RequestType::Poll,
                    &NaiveDate::from_ymd_opt(1991, 8, 23).unwrap(),
                    true
                ),
                "do daily check on next day"
            );
        });
    });
}

#[test]
fn test_manually_triggered_daily_check() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::App, false, ctx));
        let autoupdate_state = initialize_app(&mut app);
        let some_date = NaiveDate::from_ymd_opt(1991, 8, 22).unwrap();

        app.update_model(&autoupdate_state, |autoupdate, _| {
            assert!(
                autoupdate.should_make_daily_request(RequestType::ManualCheck, &some_date, true),
                "do daily check regardless of login state"
            );

            // same date with arbitrary time
            set_last_successful_daily_update_check(autoupdate, 1991, 8, 22, 1, 31, 53);
            assert!(
                !autoupdate.should_make_daily_request(RequestType::ManualCheck, &some_date, true),
                "don't do daily check on same day"
            );
            assert!(
                autoupdate.should_make_daily_request(
                    RequestType::ManualCheck,
                    &NaiveDate::from_ymd_opt(1991, 8, 23).unwrap(),
                    true
                ),
                "do daily check on next day"
            );
        });
    });
}

/// Helper function to assign a DateTime in EST
fn set_last_successful_daily_update_check(
    autoupdate_state: &mut AutoupdateState,
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    min: u32,
    sec: u32,
) {
    let local = Local
        .from_local_datetime(
            &NaiveDate::from_ymd_opt(year, month, day)
                .unwrap()
                .and_hms_opt(hour, min, sec)
                .unwrap(),
        )
        .unwrap();
    autoupdate_state.last_successful_daily_update_check = Some(local.with_timezone(local.offset()));
}

fn make_version_info(version_string: impl Into<String>, is_rollback: bool) -> VersionInfo {
    VersionInfo {
        version: version_string.into(),
        update_by: None,
        soft_cutoff: None,
        last_prominent_update: None,
        is_rollback: Some(is_rollback),
        version_for_new_users: None,
        cli_version: None,
        tui_version: None,
    }
}

#[test]
fn release_notes_url_preserves_the_installed_tag_and_handles_unversioned_builds() {
    let installed = "https://github.com/Infinimesh-ai/InfiniShell-Desktop/releases/tag/v0.2026.10.21.15.36.oss_00";
    for version in ["v0.2026.10.21.15.36.oss_00", "0.2026.10.21.15.36.oss_00"] {
        assert_eq!(github::release_notes_url(Some(version)), installed);
    }
    for version in [None, Some("local-unversioned-build"), Some("../draft")] {
        assert_eq!(
            github::release_notes_url(version),
            "https://github.com/Infinimesh-ai/InfiniShell-Desktop/releases/latest"
        );
    }
}

fn github_version(tag: &str) -> VersionInfo {
    let release = github::GithubRelease {
        tag_name: tag.to_owned(),
        html_url: "https://github.com/Infinimesh-ai/InfiniShell-Desktop/releases/latest".to_owned(),
        assets: vec![],
    };
    VersionInfo::new(release.version().unwrap().to_owned())
}

#[test]
#[serial_test::serial(autoupdate_version)]
fn release_update_order_rejects_older_github_release() {
    ChannelState::set_app_version(Some("v0.2026.10.14.16.45.oss_00"));
    let mut autoupdate = AutoupdateState::new(Arc::new(http_client::Client::new()));
    let version = github_version("v0.2026.10.07.01.09.oss_00");
    assert_eq!(version.version, "0.2026.10.07.01.09.oss_00");
    assert_eq!(version.is_rollback, None);

    assert_eq!(
        autoupdate
            .should_update(version, "older".to_owned())
            .unwrap(),
        UpdateReady::No
    );
}

#[test]
#[serial_test::serial(autoupdate_version)]
fn release_update_order_rejects_same_github_release() {
    ChannelState::set_app_version(Some("v0.2026.10.14.16.45.oss_00"));
    let mut autoupdate = AutoupdateState::new(Arc::new(http_client::Client::new()));

    assert_eq!(
        autoupdate
            .should_update(
                github_version("v0.2026.10.14.16.45.oss_00"),
                "same".to_owned()
            )
            .unwrap(),
        UpdateReady::No
    );
}

#[test]
#[serial_test::serial(autoupdate_version)]
fn release_update_order_accepts_newer_github_release() {
    ChannelState::set_app_version(Some("v0.2026.10.14.16.45.oss_00"));
    let mut autoupdate = AutoupdateState::new(Arc::new(http_client::Client::new()));
    let version = github_version("v0.2026.10.15.01.00.oss_00");

    assert_eq!(
        autoupdate
            .should_update(version.clone(), "newer".to_owned())
            .unwrap(),
        UpdateReady::CanDownload {
            new_version: version,
            update_id: "newer".to_owned(),
        }
    );
}

#[test]
#[serial_test::serial(autoupdate_version)]
fn release_update_order_allows_explicit_rollback() {
    ChannelState::set_app_version(Some("v0.2026.10.14.16.45.oss_00"));
    let mut autoupdate = AutoupdateState::new(Arc::new(http_client::Client::new()));
    let version = make_version_info("0.2026.10.07.01.09.oss_00", true);

    assert_eq!(
        autoupdate
            .should_update(version.clone(), "rollback".to_owned())
            .unwrap(),
        UpdateReady::CanDownload {
            new_version: version,
            update_id: "rollback".to_owned(),
        }
    );
}

#[test]
#[serial_test::serial(autoupdate_version)]
fn release_update_order_rejects_malformed_explicit_rollback() {
    ChannelState::set_app_version(Some("v0.2026.10.14.16.45.oss_00"));
    let mut autoupdate = AutoupdateState::new(Arc::new(http_client::Client::new()));

    assert!(
        autoupdate
            .should_update(make_version_info("unparseable", true), "invalid".to_owned())
            .is_err()
    );
}

#[test]
#[serial_test::serial(autoupdate_version)]
fn release_update_order_rejects_unparseable_installed_version() {
    ChannelState::set_app_version(Some("local-unversioned-build"));
    let mut autoupdate = AutoupdateState::new(Arc::new(http_client::Client::new()));

    assert!(
        autoupdate
            .should_update(
                github_version("v0.2026.10.15.01.00.oss_00"),
                "invalid-current".to_owned()
            )
            .is_err()
    );
}

#[test]
fn release_update_order_rejects_malformed_github_tag_before_normalization() {
    let release = github::GithubRelease {
        tag_name: "vv0.2026.10.15.01.00.oss_00".to_owned(),
        html_url: String::new(),
        assets: vec![],
    };
    assert!(release.version().is_err());
}

#[test]
#[serial_test::serial(autoupdate_version)]
fn release_update_order_reuses_download_with_equivalent_prefix() {
    ChannelState::set_app_version(Some("v0.2026.10.14.16.45.oss_00"));
    let mut autoupdate = AutoupdateState::new(Arc::new(http_client::Client::new()));
    let downloaded_version = make_version_info("v0.2026.10.15.01.00.oss_00", false);
    autoupdate.downloaded_update = Some(DownloadedUpdate {
        version: downloaded_version.clone(),
        update_id: "downloaded".to_owned(),
    });

    assert_eq!(
        autoupdate
            .should_update(
                github_version("v0.2026.10.15.01.00.oss_00"),
                "retry".to_owned()
            )
            .unwrap(),
        UpdateReady::Yes {
            new_version: downloaded_version,
            update_id: "downloaded".to_owned(),
        }
    );
}

#[test]
#[serial_test::serial(autoupdate_version)]
fn release_update_order_invalid_metadata_preserves_download() {
    ChannelState::set_app_version(Some("v0.2026.10.14.16.45.oss_00"));
    let mut autoupdate = AutoupdateState::new(Arc::new(http_client::Client::new()));
    let downloaded_version = make_version_info("v0.2026.10.15.01.00.oss_00", false);
    autoupdate.downloaded_update = Some(DownloadedUpdate {
        version: downloaded_version.clone(),
        update_id: "downloaded".to_owned(),
    });
    let mut invalid_version = make_version_info("unparseable", false);
    invalid_version.soft_cutoff = Some("v0.2026.10.15.01.00.oss_00".to_owned());

    assert!(
        autoupdate
            .should_update(invalid_version, "invalid".to_owned())
            .is_err()
    );
    let download = autoupdate.downloaded_update.as_ref().unwrap();
    assert_eq!(download.version, downloaded_version);
    assert_eq!(download.update_id, "downloaded");
}

#[test]
#[serial_test::serial(autoupdate_version)]
fn release_update_order_failed_check_is_retryable_without_new_version_ui() {
    App::test((), |mut app| async move {
        let autoupdate_state = initialize_app(&mut app);
        let results = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let captured_results = results.clone();
        app.update(|ctx| {
            ctx.subscribe_to_model(&autoupdate_state, move |_, event, _| match event {
                AutoupdateStateEvent::CheckComplete { result, .. } => {
                    captured_results.lock().push(Some(result.is_err()));
                }
                AutoupdateStateEvent::UpdateAvailable => {
                    captured_results.lock().push(None);
                }
            });
        });

        app.update_model(&autoupdate_state, |autoupdate, ctx| {
            ChannelState::set_app_version(Some("v0.2026.10.14.16.45.oss_00"));
            autoupdate.stage = AutoupdateStage::CheckingForUpdate;
            autoupdate.on_update_check_complete(
                RequestType::ManualCheck,
                "invalid".to_owned(),
                Ok(make_version_info("unparseable", false)),
                true,
                ctx,
            );

            assert_eq!(autoupdate.stage, AutoupdateStage::CheckFailed);
            assert_eq!(autoupdate.stage.available_new_version(), None);
            assert!(!autoupdate.stage.ready_for_update());
            assert!(autoupdate.should_start_update_check());
            assert!(autoupdate.downloaded_update.is_none());
            assert!(autoupdate.download_progress.is_none());
            assert!(autoupdate.last_successful_daily_update_check.is_none());
        });

        assert_eq!(*results.lock(), vec![Some(true)]);

        app.update_model(&autoupdate_state, |autoupdate, ctx| {
            autoupdate.on_update_check_complete(
                RequestType::ManualCheck,
                "retry-older".to_owned(),
                Ok(github_version("v0.2026.10.07.01.09.oss_00")),
                true,
                ctx,
            );

            assert_eq!(autoupdate.stage, AutoupdateStage::NoUpdateAvailable);
            assert_eq!(autoupdate.stage.available_new_version(), None);
            assert!(autoupdate.downloaded_update.is_none());
            assert!(autoupdate.download_progress.is_none());
            assert!(autoupdate.last_successful_daily_update_check.is_some());
        });
        assert_eq!(*results.lock(), vec![Some(true), Some(false)]);
    });
}

#[test]
fn release_update_order_failed_check_accessibility_reports_failure() {
    let content = accessibility_content(
        &Err(anyhow!("invalid release version")),
        RequestType::ManualCheck,
    )
    .unwrap();
    assert_eq!(
        content.value,
        crate::t!("settings-about-update-check-failed")
    );
    assert_ne!(content.value, crate::t!("autoupdate-a11y-no-updates"));
    assert!(
        accessibility_content(&Err(anyhow!("invalid release version")), RequestType::Poll)
            .is_none()
    );
}

/// When a download fails, `downloaded_update` must stay None so the next poll retries.
/// This is the state-machine behavior underlying a disk-space issue where,
/// without cleanup, every failed download retry would leave lots of failed artifacts behind,
/// eventually filling the user's cache directory.
#[test]
#[serial_test::serial(autoupdate_version)]
fn test_download_failure_allows_retry() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::App, false, ctx));
        let autoupdate_state = initialize_app(&mut app);

        app.update_model(&autoupdate_state, |autoupdate, ctx| {
            ChannelState::set_app_version(Some("v0.2023.05.15.08.04.stable_01"));
            let target_version = "v0.2023.05.15.08.04.stable_02";

            autoupdate.on_download_update_complete(
                RequestType::Poll,
                make_version_info(target_version, false),
                "failed_id".to_string(),
                Err(anyhow!("simulated download failure")),
                ctx,
            );

            // After failure: downloaded_update must remain None.
            assert!(
                autoupdate.downloaded_update.is_none(),
                "downloaded_update should not be set after a failed download"
            );
            assert_eq!(
                autoupdate.stage,
                AutoupdateStage::NoUpdateAvailable,
                "Stage should reset to NoUpdateAvailable after download failure"
            );

            // The next should_update call must return CanDownload (allowing retry).
            let version = make_version_info(target_version, false);
            let result = autoupdate
                .should_update(version, "retry_id".to_string())
                .unwrap();
            assert!(
                matches!(result, UpdateReady::CanDownload { .. }),
                "Should allow retry download after failure"
            );
        });
    });
}

/// After a successful download, `downloaded_update` is set and subsequent `should_update`
/// calls return `UpdateReady::Yes` — preventing re-downloads on the next poll.
#[test]
#[serial_test::serial(autoupdate_version)]
fn test_successful_download_prevents_redownload() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::App, false, ctx));
        let autoupdate_state = initialize_app(&mut app);

        app.update_model(&autoupdate_state, |autoupdate, ctx| {
            ChannelState::set_app_version(Some("v0.2023.05.15.08.04.stable_01"));
            let target_version = "v0.2023.05.15.08.04.stable_02";

            autoupdate.on_download_update_complete(
                RequestType::Poll,
                make_version_info(target_version, false),
                "success_id".to_string(),
                Ok(DownloadReady::Yes),
                ctx,
            );

            // After success: downloaded_update must be set.
            let download = autoupdate
                .downloaded_update
                .as_ref()
                .expect("downloaded_update should be set after successful download");
            assert_eq!(download.version.version, target_version);
            assert_eq!(download.update_id, "success_id");
            assert!(
                matches!(autoupdate.stage, AutoupdateStage::UpdateReady { .. }),
                "Stage should be UpdateReady after successful download"
            );

            // The next should_update call must return Yes, NOT CanDownload.
            let version = make_version_info(target_version, false);
            let result = autoupdate
                .should_update(version, "another_id".to_string())
                .unwrap();
            match result {
                UpdateReady::Yes { update_id, .. } => {
                    assert_eq!(
                        update_id, "success_id",
                        "Should reuse the existing update_id, not trigger a new download"
                    );
                }
                other => panic!(
                    "Expected UpdateReady::Yes but got {other:?} — this would cause re-downloading!"
                ),
            }
        });
    });
}

/// After a successful download of v2, if a download of v3 fails, `downloaded_update`
/// must still point to v2. This is the state-machine invariant that enables the filesystem
/// fix: `download_new_update` captures `last_successful_update_id` from `downloaded_update`,
/// so failure cleanup preserves the old download's directory on disk.
#[test]
#[serial_test::serial(autoupdate_version)]
fn test_failed_download_preserves_previous_successful_download() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::App, false, ctx));
        let autoupdate_state = initialize_app(&mut app);

        app.update_model(&autoupdate_state, |autoupdate, ctx| {
            ChannelState::set_app_version(Some("v0.2023.05.15.08.04.stable_01"));
            let v2 = "v0.2023.05.15.08.04.stable_02";
            let v3 = "v0.2023.05.15.08.04.stable_03";

            // Successful download of v2.
            autoupdate.on_download_update_complete(
                RequestType::Poll,
                make_version_info(v2, false),
                "id_v2".to_string(),
                Ok(DownloadReady::Yes),
                ctx,
            );
            assert_eq!(
                autoupdate.downloaded_update.as_ref().unwrap().update_id,
                "id_v2"
            );
            assert!(matches!(
                autoupdate.stage,
                AutoupdateStage::UpdateReady { .. }
            ));

            // Failed download of v3.
            autoupdate.on_download_update_complete(
                RequestType::Poll,
                make_version_info(v3, false),
                "id_v3_fail".to_string(),
                Err(anyhow!("simulated network failure")),
                ctx,
            );

            // v2 download must be preserved.
            let download = autoupdate
                .downloaded_update
                .as_ref()
                .expect("downloaded_update should still reference the v2 download");
            assert_eq!(download.version.version, v2);
            assert_eq!(download.update_id, "id_v2");
            assert_eq!(autoupdate.stage, AutoupdateStage::NoUpdateAvailable);

            // Re-checking for v2 should return Yes (already downloaded).
            let result = autoupdate
                .should_update(make_version_info(v2, false), "check_v2".to_string())
                .unwrap();
            assert!(
                matches!(result, UpdateReady::Yes { ref update_id, .. } if update_id == "id_v2"),
                "should_update for the preserved v2 should return Yes with the original update_id"
            );

            // Checking for v3 should return CanDownload (retry).
            let result = autoupdate
                .should_update(make_version_info(v3, false), "check_v3".to_string())
                .unwrap();
            assert!(
                matches!(result, UpdateReady::CanDownload { .. }),
                "should_update for v3 should allow a retry download"
            );
        });
    });
}

/// Full cycle: success → failure (preserves) → retry success (replaces).
/// Verifies that after a failed download preserves an earlier success, a subsequent
/// successful download correctly replaces it.
#[test]
#[serial_test::serial(autoupdate_version)]
fn test_successful_download_after_failure_replaces_preserved_download() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::App, false, ctx));
        let autoupdate_state = initialize_app(&mut app);

        app.update_model(&autoupdate_state, |autoupdate, ctx| {
            ChannelState::set_app_version(Some("v0.2023.05.15.08.04.stable_01"));
            let v2 = "v0.2023.05.15.08.04.stable_02";
            let v3 = "v0.2023.05.15.08.04.stable_03";

            // Step 1: Successful download of v2.
            autoupdate.on_download_update_complete(
                RequestType::Poll,
                make_version_info(v2, false),
                "id_v2".to_string(),
                Ok(DownloadReady::Yes),
                ctx,
            );
            assert_eq!(autoupdate.downloaded_update.as_ref().unwrap().update_id, "id_v2");

            // Step 2: Failed download of v3 — v2 preserved.
            autoupdate.on_download_update_complete(
                RequestType::Poll,
                make_version_info(v3, false),
                "id_v3_fail".to_string(),
                Err(anyhow!("network error")),
                ctx,
            );
            assert_eq!(autoupdate.downloaded_update.as_ref().unwrap().update_id, "id_v2");

            // Step 3: Retry v3 succeeds — replaces v2.
            autoupdate.on_download_update_complete(
                RequestType::Poll,
                make_version_info(v3, false),
                "id_v3_success".to_string(),
                Ok(DownloadReady::Yes),
                ctx,
            );
            let download = autoupdate.downloaded_update.as_ref().unwrap();
            assert_eq!(download.version.version, v3);
            assert_eq!(download.update_id, "id_v3_success");
            assert!(matches!(autoupdate.stage, AutoupdateStage::UpdateReady { .. }));

            // v3 is now the downloaded version.
            let result = autoupdate.should_update(make_version_info(v3, false), "check".to_string()).unwrap();
            assert!(
                matches!(result, UpdateReady::Yes { ref update_id, .. } if update_id == "id_v3_success"),
                "should_update for v3 should return Yes with the new update_id"
            );
        });
    });
}

#[test]
#[serial_test::serial(autoupdate_version)]
fn test_should_update() {
    App::test((), |mut app| async move {
        app.add_singleton_model(|ctx| AppExecutionMode::new(ExecutionMode::App, false, ctx));
        let autoupdate_state = initialize_app(&mut app);

        app.update_model(&autoupdate_state, |autoupdate, _| {
            // Test 1: No version tag set
            ChannelState::set_app_version(None);
            let version = make_version_info(
                "v0.2023.05.15.08.04.stable_01",
                false, /* is_rollback */
            );

            let result = autoupdate
                .should_update(version, "update1".to_string())
                .unwrap();
            assert!(
                matches!(result, UpdateReady::No),
                "Should not update when no version tag is set"
            );

            // Test 2: Already up to date
            ChannelState::set_app_version(Some("v0.2023.05.15.08.04.stable_01"));
            let version = make_version_info(
                "v0.2023.05.15.08.04.stable_01",
                false, /* is_rollback */
            );
            let result = autoupdate
                .should_update(version, "update2".to_string())
                .unwrap();
            assert!(
                matches!(result, UpdateReady::No),
                "Should not update when already on the latest version"
            );

            // Test 3: Current version ahead of server version (no rollback)
            ChannelState::set_app_version(Some("v0.2023.05.15.08.04.stable_02"));
            let version = make_version_info(
                "v0.2023.05.15.08.04.stable_01",
                false, /* is_rollback */
            );
            let result = autoupdate
                .should_update(version, "update3".to_string())
                .unwrap();
            assert!(
                matches!(result, UpdateReady::No),
                "Should not update when current version is ahead and no rollback"
            );

            // Test 4: Current version ahead of server version (with rollback)
            ChannelState::set_app_version(Some("v0.2023.05.15.08.04.stable_02"));
            let version =
                make_version_info("v0.2023.05.15.08.04.stable_01", true /* is_rollback */);
            let result = autoupdate
                .should_update(version, "update4".to_string())
                .unwrap();
            assert!(
                matches!(result, UpdateReady::CanDownload { .. }),
                "Should update when current version is ahead but rollback is true"
            );

            // Test 5: New update available for download
            ChannelState::set_app_version(Some("v0.2023.05.15.08.04.stable_01"));
            let version = make_version_info(
                "v0.2023.05.15.08.04.stable_02",
                false, /* is_rollback */
            );
            let result = autoupdate
                .should_update(version.clone(), "updateid".to_string())
                .unwrap();
            match result {
                UpdateReady::CanDownload {
                    new_version,
                    update_id,
                } => {
                    assert_eq!(
                        new_version.version, "v0.2023.05.15.08.04.stable_02",
                        "New version should match server version"
                    );
                    assert_eq!(
                        update_id, "updateid",
                        "Update ID should match provided update ID"
                    );
                }
                _ => panic!("Expected UpdateReady::CanDownload for new update"),
            }

            // openWarp(Channel::Oss)下 `ChannelState::app_version()` 保留 `v` 前缀,
            // 而 `github::GithubRelease::version()` 已经 trim 掉 `v`。两者只差 `v`
            // 前缀时应识别为 `UpdateReady::No`,否则关于页会永远提示“发现新版本”。
            // Test 6: openWarp 同版本(本地带 v、远端不带 v)
            ChannelState::set_app_version(Some("v0.2026.10.14.16.45.oss_00"));
            let version = make_version_info("0.2026.10.14.16.45.oss_00", false);
            let result = autoupdate
                .should_update(version, "oss_same_version".to_string())
                .unwrap();
            assert!(
                matches!(result, UpdateReady::No),
                "openWarp 仅 v 前缀差异应识别为已是最新,实际: {result:?}"
            );

            // Test 7: 反向(本地不带 v、远端带 v)同样应识别为同版本
            ChannelState::set_app_version(Some("0.2026.10.14.16.45.oss_00"));
            let version = make_version_info("v0.2026.10.14.16.45.oss_00", false);
            let result = autoupdate
                .should_update(version, "oss_same_version_2".to_string())
                .unwrap();
            assert!(
                matches!(result, UpdateReady::No),
                "反向前缀差异应识别为已是最新,实际: {result:?}"
            );

            // Test 8: 不同版本仍须能识别为可下载(不被归一化误伤)
            ChannelState::set_app_version(Some("v0.2026.10.14.16.45.oss_00"));
            let version = make_version_info("0.2026.10.15.01.00.oss_00", false);
            let result = autoupdate
                .should_update(version, "oss_new_version".to_string())
                .unwrap();
            assert!(
                matches!(result, UpdateReady::CanDownload { .. }),
                "不同版本应识别为 CanDownload,实际: {result:?}"
            );
        });
    });
}
