use std::cell::Cell;
use std::fs;
use std::rc::Rc;
#[cfg(feature = "integration_tests")]
use std::sync::atomic::Ordering;

use tempfile::TempDir;

use super::*;

#[test]
fn early_skip_checks_after_setup_and_cleans_only_once() {
    let root = TempDir::new().unwrap();
    let test_dir = root.path().join("skip");
    let predicate_calls = Rc::new(Cell::new(0));
    let cleanup_calls = Rc::new(Cell::new(0));
    let predicate_count = predicate_calls.clone();
    let cleanup_count = cleanup_calls.clone();
    let prepared_file = test_dir.join("prepared");
    let mut driver = Builder::new(root.path().to_path_buf())
        .with_setup(|utils| {
            fs::create_dir(utils.test_dir()).unwrap();
            fs::write(utils.test_dir().join("prepared"), "ready").unwrap();
        })
        .set_should_run_test(move || {
            assert!(prepared_file.is_file());
            predicate_count.set(predicate_count.get() + 1);
            false
        })
        .with_cleanup(move |utils| {
            assert!(!utils.test_dir().exists());
            cleanup_count.set(cleanup_count.get() + 1);
        })
        // 单测不改进程的 HOME；只准备这一轮专属目录。
        .build("skip", false);

    assert!(!driver.check_should_run_or_cleanup());
    assert!(!test_dir.exists());
    assert_eq!(predicate_calls.get(), 1);
    assert_eq!(cleanup_calls.get(), 1);

    // 同名位置被后续使用后，重复检查或清理不能删除新内容。
    fs::create_dir(&test_dir).unwrap();
    let replacement = test_dir.join("replacement");
    fs::write(&replacement, "keep").unwrap();
    assert!(!driver.check_should_run_or_cleanup());
    driver.cleanup();
    assert_eq!(predicate_calls.get(), 1);
    assert_eq!(cleanup_calls.get(), 1);
    assert_eq!(fs::read_to_string(replacement).unwrap(), "keep");
}

#[test]
fn early_run_check_preserves_setup_and_caches_stateful_predicate() {
    let root = TempDir::new().unwrap();
    let test_dir = root.path().join("run");
    let predicate_calls = Rc::new(Cell::new(0));
    let cleanup_calls = Rc::new(Cell::new(0));
    let predicate_count = predicate_calls.clone();
    let cleanup_count = cleanup_calls.clone();
    let mut driver = Builder::new(root.path().to_path_buf())
        .with_setup(|utils| fs::create_dir(utils.test_dir()).unwrap())
        .set_should_run_test(move || {
            predicate_count.set(predicate_count.get() + 1);
            predicate_count.get() == 1
        })
        .with_cleanup(move |_| cleanup_count.set(cleanup_count.get() + 1))
        .build("run", false);

    assert!(driver.check_should_run_or_cleanup());
    assert!(driver.check_should_run_or_cleanup());
    assert_eq!(predicate_calls.get(), 1);
    assert_eq!(cleanup_calls.get(), 0);
    assert!(test_dir.is_dir());

    driver.cleanup();
    driver.cleanup();
    assert_eq!(cleanup_calls.get(), 1);
    assert!(!test_dir.exists());
}

#[cfg(feature = "integration_tests")]
#[test]
fn finalization_without_recorder_does_not_yield() {
    let root = TempDir::new().unwrap();
    let driver = Builder::new(root.path().to_path_buf()).build("no_recorder", false);
    let mut data = StepDataMap::default();

    assert!(
        driver
            .finalize_recording(&mut data)
            .now_or_never()
            .is_some()
    );
}

#[cfg(feature = "integration_tests")]
#[test]
fn idle_recorder_stops_capture_without_yielding() {
    let root = TempDir::new().unwrap();
    let driver = Builder::new(root.path().to_path_buf()).build("idle_recorder", false);
    let recorder = VideoRecorder::new();
    let capture = recorder.capture_loop_state();
    let mut data = StepDataMap::default();
    data.insert(VIDEO_RECORDER_KEY, recorder);

    assert!(
        driver
            .finalize_recording(&mut data)
            .now_or_never()
            .is_some()
    );
    assert!(capture.stopped.load(Ordering::Relaxed));
    assert!(!video_recorder::get_recorder(&data).unwrap().is_recording());
}

#[cfg(all(feature = "integration_tests", not(target_family = "wasm")))]
#[test]
fn active_recorder_without_frames_waits_before_finalization() {
    let root = TempDir::new().unwrap();
    let driver = Builder::new(root.path().to_path_buf()).build("active_recorder", false);
    let mut recorder = VideoRecorder::new();
    recorder.start_recording();
    let capture = recorder.capture_loop_state();
    let mut data = StepDataMap::default();
    data.insert(VIDEO_RECORDER_KEY, recorder);

    let mut finalization = Box::pin(driver.finalize_recording(&mut data));
    assert!(finalization.as_mut().now_or_never().is_none());
    assert!(capture.stopped.load(Ordering::Relaxed));
    // 停止信号先于等待发出，等待结束后才关闭录制状态。
    assert!(capture.recording.load(Ordering::Relaxed));
    crate::r#async::block_on(finalization);
    assert!(!video_recorder::get_recorder(&data).unwrap().is_recording());
}

#[cfg(all(feature = "integration_tests", not(target_family = "wasm")))]
#[test]
fn stopped_recorder_with_buffered_frames_still_waits() {
    let root = TempDir::new().unwrap();
    let driver = Builder::new(root.path().to_path_buf()).build("buffered_recorder", false);
    let mut recorder = VideoRecorder::new();
    recorder.start_recording();
    let capture = recorder.capture_loop_state();
    capture
        .frames
        .lock()
        .unwrap()
        .push(video_recorder::TimestampedFrame {
            frame: crate::platform::CapturedFrame::new(1, 1, vec![0, 0, 0, 255]),
            captured_at: Instant::now(),
        });
    recorder.stop_recording();
    let mut data = StepDataMap::default();
    data.insert(VIDEO_RECORDER_KEY, recorder);

    let mut finalization = Box::pin(driver.finalize_recording(&mut data));
    assert!(finalization.as_mut().now_or_never().is_none());
    assert!(capture.stopped.load(Ordering::Relaxed));
    assert_eq!(capture.frames.lock().unwrap().len(), 1);
    crate::r#async::block_on(finalization);
    assert_eq!(
        video_recorder::get_recorder(&data).unwrap().frame_count(),
        1
    );
}
