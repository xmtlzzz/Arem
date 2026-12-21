use super::*;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect};
use windows_core::w;

#[test]
fn worker_payloads_are_send() {
    fn assert_send<T: Send + 'static>() {}
    assert_send::<Hit>();
    assert_send::<Hits>();
    assert_send::<CustomHit>();
    assert_send::<CustomRequest>();
    assert_send::<CustomMessage>();
    assert_send::<CustomQueue>();
    assert_send::<BehaviorConfig>();
}

#[test]
fn apartment_flags_require_sta_only_for_custom_first() {
    assert_eq!(
        apartment_flags(true),
        COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE
    );
    assert_eq!(apartment_flags(false), COINIT_MULTITHREADED);
}

#[test]
fn sta_apartment_reinitializes_after_idle_release() {
    thread::Builder::new()
        .name("arem-taskbar-sta-test".into())
        .spawn(|| {
            let apartment = Apartment::start_for(true).expect("STA COM initialization");
            drop(apartment);
            let apartment =
                Apartment::start_for(true).expect("STA COM re-initialization after release");
            drop(apartment);
        })
        .expect("spawn taskbar COM test thread")
        .join()
        .expect("taskbar COM test thread panicked");
}

#[test]
fn wake_interval_keeps_fast_only_while_moving_or_probe_is_pending() {
    assert_eq!(
        wake_interval(true, false, true, true, true, true),
        MOVING_INTERVAL
    );
    assert_eq!(
        wake_interval(true, false, true, true, true, false),
        MOVING_INTERVAL
    );
    assert_eq!(
        wake_interval(true, false, true, true, false, true),
        FAST_INTERVAL
    );
    assert_eq!(
        wake_interval(true, false, true, true, false, false),
        INTERVAL
    );
    assert_eq!(
        wake_interval(true, false, false, false, true, true),
        AWAY_INTERVAL
    );
    assert_eq!(
        wake_interval(true, false, false, false, false, true),
        AWAY_INTERVAL
    );
    assert_eq!(
        wake_interval(true, false, false, false, true, false),
        AWAY_INTERVAL
    );
    assert_eq!(
        wake_interval(true, false, false, false, false, false),
        AWAY_INTERVAL
    );
    // Foreground Explorer outside the shell view is not "away".
    assert_eq!(
        wake_interval(true, false, true, false, true, true),
        INTERVAL
    );
    assert_eq!(
        wake_interval(true, false, true, false, false, true),
        INTERVAL
    );
    // Taskbar hit testing keeps the original cadence.
    assert_eq!(
        wake_interval(true, true, false, false, true, true),
        INTERVAL
    );
    assert_eq!(
        wake_interval(true, true, false, false, false, true),
        INTERVAL
    );
    assert_eq!(
        wake_interval(true, true, true, true, true, true),
        MOVING_INTERVAL
    );
    assert_eq!(
        wake_interval(true, true, true, true, false, true),
        FAST_INTERVAL
    );
    assert_eq!(wake_interval(false, true, true, true, true, true), INTERVAL);
    assert_eq!(
        wake_interval(false, true, false, false, true, true),
        INTERVAL
    );
    assert_eq!(
        wake_interval(false, false, true, true, false, false),
        INTERVAL
    );
    assert_eq!(
        wake_interval(false, false, false, false, false, false),
        INTERVAL
    );
    assert_eq!(MOVING_INTERVAL, Duration::from_millis(8));
    assert_eq!(FAST_INTERVAL, Duration::from_millis(12));
    assert_eq!(INTERVAL, Duration::from_millis(65));
    assert_eq!(AWAY_INTERVAL, Duration::from_millis(250));
    assert_eq!(EXPLORER_IDLE_RELEASE_GRACE, Duration::from_secs(5));

    let point = POINT { x: 10, y: 20 };
    assert!(cursor_moved(None, Some(point)));
    assert!(!cursor_moved(Some(point), Some(point)));
    assert!(cursor_moved(Some(point), Some(POINT { x: 11, ..point })));
}

#[test]
fn wake_interval_matches_five_probe_scenarios() {
    // Moving inside the foreground Explorer shell view.
    assert_eq!(
        wake_interval(true, false, true, true, true, false),
        MOVING_INTERVAL
    );
    // Parked in the view while a probe or retry is pending.
    assert_eq!(
        wake_interval(true, false, true, true, false, true),
        FAST_INTERVAL
    );
    // Parked in the view with nothing left to probe.
    assert_eq!(
        wake_interval(true, false, true, true, false, false),
        INTERVAL
    );
    // Away from Explorer with no taskbar hit testing to service.
    assert_eq!(
        wake_interval(true, false, false, false, true, true),
        AWAY_INTERVAL
    );
    assert_eq!(
        wake_interval(true, false, false, false, false, false),
        AWAY_INTERVAL
    );
    // Taskbar hit testing remains on the original cadence.
    assert_eq!(
        wake_interval(true, true, false, false, true, true),
        INTERVAL
    );
    assert_eq!(
        wake_interval(true, true, false, false, false, false),
        INTERVAL
    );
}

#[test]
fn idle_policy_releases_once_after_grace_and_rearms_on_activity() {
    let start = Instant::now();
    let mut policy = IdleProbePolicy::default();
    assert!(!should_release_idle_com(None, start));
    assert!(!policy.observe(false, start));
    assert!(!policy.observe(true, start));

    let grace_end = start + EXPLORER_IDLE_RELEASE_GRACE;
    assert!(!should_release_idle_com(Some(start), grace_end));
    assert!(!policy.observe(false, grace_end));
    let after = grace_end + Duration::from_millis(1);
    assert!(should_release_idle_com(Some(start), after));
    assert!(policy.observe(false, after));
    // Only release once per idle stretch.
    assert!(!policy.observe(false, after + Duration::from_secs(30)));

    // New activity re-arms tracking for the next idle stretch.
    let active_at = after + Duration::from_secs(40);
    assert!(!policy.observe(true, active_at));
    assert!(!policy.observe(false, active_at + EXPLORER_IDLE_RELEASE_GRACE));
    assert!(policy.observe(
        false,
        active_at + EXPLORER_IDLE_RELEASE_GRACE + Duration::from_millis(1)
    ));
}

#[test]
fn idle_release_drops_probe_before_com_and_keeps_shared_com_for_taskbar() {
    use std::cell::RefCell;
    use std::rc::Rc;

    struct OrderedCom(Rc<RefCell<Vec<&'static str>>>);

    impl Drop for OrderedCom {
        fn drop(&mut self) {
            self.0.borrow_mut().push("com");
        }
    }

    let start = Instant::now();
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut policy = IdleProbePolicy::default();
    let mut com = Some(OrderedCom(log.clone()));
    assert!(!policy.observe(true, start));
    assert!(!policy.observe(false, start + EXPLORER_IDLE_RELEASE_GRACE));
    let due = policy.observe(
        false,
        start + EXPLORER_IDLE_RELEASE_GRACE + Duration::from_millis(1),
    );
    assert!(due);
    if due {
        release_idle_com(false, &mut com, || log.borrow_mut().push("probe"));
    }
    assert!(com.is_none());
    assert_eq!(&*log.borrow(), &["probe", "com"]);
    assert!(!policy.observe(false, start + Duration::from_secs(30)));
    assert_eq!(&*log.borrow(), &["probe", "com"]);

    // With taskbar hit testing enabled, the shared apartment stays alive.
    log.borrow_mut().clear();
    let mut com = Some(OrderedCom(log.clone()));
    release_idle_com(true, &mut com, || log.borrow_mut().push("probe"));
    assert!(com.is_some());
    assert_eq!(&*log.borrow(), &["probe"]);
    drop(com);
    assert_eq!(&*log.borrow(), &["probe", "com"]);
}

#[test]
fn released_com_and_probe_reinitialize_when_explorer_view_returns() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    struct OrderedCom(Rc<RefCell<Vec<&'static str>>>);

    impl Drop for OrderedCom {
        fn drop(&mut self) {
            self.0.borrow_mut().push("com");
        }
    }

    let view = ExplorerView {
        view: HWND(8 as _),
        root: HWND(9 as _),
        window: HWND(7 as _),
        pid: 10,
    };
    let start = Instant::now();
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut policy = IdleProbePolicy::default();
    let mut com = Some(OrderedCom(log.clone()));
    let mut probe = explorer::ExplorerProbe::default();
    assert!(!policy.observe(true, start));
    assert!(policy.observe(
        false,
        start + EXPLORER_IDLE_RELEASE_GRACE + Duration::from_millis(1)
    ));
    release_idle_com(false, &mut com, || {
        probe.release_idle_resources();
        log.borrow_mut().push("probe");
    });
    assert!(com.is_none());
    assert_eq!(&*log.borrow(), &["probe", "com"]);

    // Re-entering the Explorer view starts a fresh apartment before maintain.
    let started = Cell::new(false);
    let maintained = Cell::new(false);
    assert!(maintain_view(
        Some(view),
        &mut com,
        || {
            assert!(!maintained.get());
            started.set(true);
            Some(OrderedCom(log.clone()))
        },
        |current| {
            assert!(started.get());
            assert_eq!(current, Some(view.view));
            maintained.set(true);
        },
    ));
    assert!(com.is_some());
    assert!(maintained.get());
    assert!(!policy.observe(true, start + Duration::from_secs(10)));
}

#[test]
fn custom_open_reinitializes_released_com_and_rearms_idle_policy() {
    let start = Instant::now();
    let mut policy = IdleProbePolicy::default();
    let mut com: Option<u8> = Some(1);
    assert!(!policy.observe(true, start));
    let released_at = start + EXPLORER_IDLE_RELEASE_GRACE + Duration::from_millis(1);
    assert!(policy.observe(false, released_at));
    release_idle_com(false, &mut com, || {});
    assert!(com.is_none());

    let open_at = released_at + Duration::from_secs(2);
    assert!(ensure_com_for_custom_open(
        &mut com,
        &mut policy,
        open_at,
        || Some(2)
    ));
    assert_eq!(com, Some(2));
    // The idle timer must be re-armed so this apartment will also release later.
    assert!(!policy.observe(false, open_at + EXPLORER_IDLE_RELEASE_GRACE));
    assert!(policy.observe(
        false,
        open_at + EXPLORER_IDLE_RELEASE_GRACE + Duration::from_millis(1)
    ));
}

#[test]
fn disarm_posts_are_throttled_and_finish_after_press_grace() {
    let start = Instant::now();
    assert!(!disarm_post_due(None, None, start));
    assert!(disarm_post_due(
        Some(start),
        None,
        start + Duration::from_millis(1)
    ));
    let posted = start + Duration::from_millis(1);
    assert!(!disarm_post_due(
        Some(start),
        Some(posted),
        posted + DISARM_INTERVAL - Duration::from_millis(1)
    ));
    assert!(disarm_post_due(
        Some(start),
        Some(posted),
        posted + DISARM_INTERVAL
    ));
    let expired = start + DISARM_GRACE + Duration::from_millis(1);
    assert!(disarm_post_due(Some(start), Some(expired), expired));
}

#[test]
fn explorer_schedule_probes_on_landing_then_retries_once_when_still() {
    let start = Instant::now();
    let point = POINT { x: 120, y: 240 };
    let target = (11, 22, 33);
    let mut schedule = ExplorerSchedule::default();
    assert!(schedule.observe(Some(point), Some(target)));
    assert!(schedule.wants_probe(start));
    assert!(schedule.probe_allowed(start));
    schedule.begin(start);
    schedule.finish(start, false);
    assert!(!schedule.wants_probe(start + EXPLORER_RETRY - Duration::from_millis(1)));
    assert!(schedule.wants_probe(start + EXPLORER_RETRY));
    assert!(schedule.probe_allowed(start + EXPLORER_RETRY));
    schedule.begin(start + EXPLORER_RETRY);
    schedule.finish(start + EXPLORER_RETRY, false);
    assert!(!schedule.wants_probe(start + EXPLORER_RETRY + Duration::from_secs(10)));
    assert!(!schedule.observe(Some(point), Some(target)));
}

#[test]
fn explorer_schedule_rate_limits_continuous_moves_and_catches_up_stopped() {
    let start = Instant::now();
    let target = (7, 8, 9);
    let first = POINT { x: 300, y: 400 };
    let second = POINT { x: 301, y: 400 };
    let mut schedule = ExplorerSchedule::default();
    schedule.observe(Some(first), Some(target));
    schedule.begin(start);
    schedule.finish(start, false);

    let moved_at = start + Duration::from_millis(10);
    assert!(schedule.observe(Some(second), Some(target)));
    assert!(schedule.wants_probe(moved_at));
    assert!(!schedule.probe_allowed(moved_at));
    assert!(!schedule.probe_allowed(start + EXPLORER_PROBE_GAP - Duration::from_millis(1)));

    // Stopping does not consume the due probe; it runs as soon as the gap opens.
    assert!(!schedule.observe(Some(second), Some(target)));
    let caught_up = start + EXPLORER_PROBE_GAP;
    assert!(schedule.wants_probe(caught_up));
    assert!(schedule.probe_allowed(caught_up));
    schedule.begin(caught_up);
    assert!(!schedule.wants_probe(caught_up));
    schedule.finish(caught_up, false);
    assert!(!schedule.wants_probe(caught_up + EXPLORER_RETRY - Duration::from_millis(1)));
    assert!(schedule.wants_probe(caught_up + EXPLORER_RETRY));
}

#[test]
fn explorer_schedule_resets_on_move_and_cursor_loss() {
    let start = Instant::now();
    let point = POINT { x: 10, y: 20 };
    let target = (1, 2, 3);
    let mut schedule = ExplorerSchedule::default();
    schedule.observe(Some(point), Some(target));
    schedule.begin(start);
    schedule.finish(start, true);
    assert!(!schedule.wants_probe(start + Duration::from_secs(1)));
    let moved = schedule.observe(Some(POINT { x: 11, ..point }), Some(target));
    assert!(moved);
    assert!(schedule.wants_probe(start + Duration::from_millis(10)));
    assert!(!schedule.probe_allowed(start + Duration::from_millis(10)));
    assert!(schedule.probe_allowed(start + EXPLORER_PROBE_GAP));

    assert!(schedule.observe(None, None));
    assert!(!schedule.wants_probe(start + EXPLORER_PROBE_GAP));
    assert!(schedule.observe(Some(point), Some(target)));
    assert!(schedule.wants_probe(start + EXPLORER_PROBE_GAP));
}

#[test]
fn explorer_schedule_reports_probe_pending_until_resolved_or_attempts_exhausted() {
    let start = Instant::now();
    let point = POINT { x: 10, y: 20 };
    let target = (1, 2, 3);
    let mut schedule = ExplorerSchedule::default();
    assert!(!schedule.probe_pending());

    schedule.observe(Some(point), Some(target));
    assert!(schedule.probe_pending());
    schedule.begin(start);
    assert!(schedule.probe_pending());
    schedule.finish(start, false);
    // Waiting for the single retry still needs the fast wake interval.
    assert!(schedule.probe_pending());
    assert!(!schedule.wants_probe(start + EXPLORER_RETRY - Duration::from_millis(1)));
    assert!(schedule.wants_probe(start + EXPLORER_RETRY));
    schedule.begin(start + EXPLORER_RETRY);
    schedule.finish(start + EXPLORER_RETRY, false);
    // Both attempts are exhausted: the stationary target is settled.
    assert!(!schedule.probe_pending());
    assert!(!schedule.wants_probe(start + EXPLORER_RETRY + Duration::from_secs(1)));

    // A move resets the target back to pending.
    assert!(schedule.observe(Some(POINT { x: 11, ..point }), Some(target)));
    assert!(schedule.probe_pending());
    schedule.begin(start + Duration::from_secs(2));
    schedule.finish(start + Duration::from_secs(2), true);
    assert!(!schedule.probe_pending());
    assert!(!schedule.wants_probe(start + Duration::from_secs(3)));

    assert!(schedule.observe(None, None));
    assert!(!schedule.probe_pending());
    assert!(!schedule.wants_probe(start + Duration::from_secs(4)));
}

#[test]
fn explorer_schedule_does_not_block_a_new_window_on_old_probe_gap() {
    let start = Instant::now();
    let old = (1, 10, 10);
    let child = (2, 10, 10);
    let new_window = (3, 20, 20);
    let mut schedule = ExplorerSchedule::default();
    assert!(schedule.observe(Some(POINT { x: 1, y: 2 }), Some(old)));
    schedule.begin(start);
    schedule.finish(start, false);

    let soon = start + Duration::from_millis(10);
    // Another child of the same top-level window stays rate-limited.
    assert!(schedule.observe(Some(POINT { x: 2, y: 2 }), Some(child)));
    assert!(schedule.wants_probe(soon));
    assert!(!schedule.probe_allowed(soon));

    // Entering a different top-level window is not blocked by the old gap.
    assert!(schedule.observe(Some(POINT { x: 3, y: 2 }), Some(new_window)));
    assert!(schedule.wants_probe(soon));
    assert!(schedule.probe_allowed(soon));
    schedule.begin(soon);

    let continued = soon + Duration::from_millis(10);
    assert!(schedule.observe(Some(POINT { x: 4, y: 2 }), Some((4, 20, 20))));
    assert!(schedule.wants_probe(continued));
    assert!(!schedule.probe_allowed(continued));
    assert!(schedule.probe_allowed(soon + EXPLORER_PROBE_GAP));
}

#[test]
fn reject_ambiguous_taskbar_controls_movement_and_stale_hits() {
    let surface = Surface {
        pid: 55,
        window: 1,
        root: "Shell_SecondaryTrayWnd",
    };
    let mut frame = Element {
        class: "Taskbar.TaskbarFrameAutomationPeer".into(),
        id: "TaskbarFrame".into(),
        kind: UIA_PaneControlTypeId,
        pid: 55,
    };
    assert!(blank(&surface, &frame));
    frame.pid = 56;
    assert!(!blank(&surface, &frame));
    frame.pid = 55;
    frame.id.clear();
    assert!(!blank(&surface, &frame));
    frame.id = "TaskbarFrame".into();
    for class in [
        "Taskbar.TaskListButtonAutomationPeer",
        "SystemTray.OmniButton",
        "ToggleButton",
        "",
    ] {
        frame.class = class.into();
        assert!(!blank(&surface, &frame));
    }
    let point = POINT { x: -432, y: 1440 };
    let now = Instant::now();
    let hit = Hit {
        point,
        root: surface.root,
        window: 1,
        at: now,
    };
    assert!(hit.current(point, now));
    assert!(!hit.current(POINT { x: -431, ..point }, now));
    assert!(!hit.current(point, now + MAX_AGE + INTERVAL));
}

#[test]
fn gesture_respects_opt_in_and_bypass_combinations() {
    let mut behavior = BehaviorConfig::default();
    let mut keys = ModifierState::default();
    assert!(!accepts(&behavior, keys));
    behavior.taskbar_menu = TaskbarMode::RightClick;
    assert!(accepts(&behavior, keys));
    behavior.taskbar_menu = TaskbarMode::CtrlRightClick;
    assert!(!accepts(&behavior, keys));
    keys.ctrl = true;
    assert!(accepts(&behavior, keys));
    keys.shift = true;
    assert!(!accepts(&behavior, keys));
    keys.shift = false;
    keys.win = true;
    assert!(!accepts(&behavior, keys));
    keys.win = false;
    keys.alt = true;
    behavior.escape_key = EscapeKey::Alt;
    assert!(!accepts(&behavior, keys));
}

#[test]
#[ignore = "requires a visible Windows 11 taskbar"]
fn inspect_taskbar_hit_types() {
    let _pixels = PhysicalPixels::enter();
    let _apartment = Apartment::start_for(false).unwrap();
    let automation = client().unwrap();
    let hwnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.unwrap();
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.unwrap();
    let mut verified = 0;
    let mut passed = 0;
    let mut surfaces = 0;
    let mut errors = 0;
    let behavior = BehaviorConfig {
        taskbar_menu: TaskbarMode::RightClick,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let (hint, hints) = mpsc::channel();
    let mut input = Input {
        behavior: behavior.clone(),
        hit: None,
        custom: None,
        pressed: None,
        prepare: Box::new(move || hint.send(()).unwrap()),
        stopped: Arc::new(AtomicBool::new(false)),
        send: Box::new(move |ctx| tx.send(ctx).unwrap()),
        custom_queue: None,
    };
    for i in 0..64 {
        let pt = POINT {
            x: rect.left + (rect.right - rect.left) * (i * 2 + 1) / 128,
            y: rect.top + (rect.bottom - rect.top) / 2,
        };
        let Some(hit) = surface(pt) else { continue };
        surfaces += 1;
        let info = match element(&automation, pt) {
            Ok(info) => info,
            Err(err) => {
                if errors == 0 {
                    eprintln!("First taskbar UIA failure: {err}");
                }
                errors += 1;
                continue;
            }
        };
        input.hit = probe_at(&automation, &behavior, pt);
        if !blank(&hit, &info) {
            assert!(input.hit.is_none());
            assert!(!input.button(WM_RBUTTONDOWN, pt));
            assert!(hints.try_recv().is_err());
            assert!(!input.button(WM_RBUTTONUP, pt));
            passed += 1;
        } else if input.hit.is_some() {
            // Feed the press and release to the state machine only. No input
            // is synthesized and no user command is executed by this test.
            assert!(input.button(WM_RBUTTONDOWN, pt));
            hints.try_recv().unwrap();
            assert!(rx.try_recv().is_err());
            assert!(input.button(WM_RBUTTONUP, pt));
            let ctx = rx.try_recv().unwrap();
            assert_eq!(ctx.targets, [TargetKind::Taskbar]);
            assert!(ctx.paths.is_empty() && ctx.native_items.is_empty());
            assert_eq!(ctx.window_class, hit.root);
            let mut excluded = behavior.clone();
            excluded.excluded_window_classes.push(hit.root.into());
            assert!(probe_at(&automation, &excluded, pt).is_none());
            verified += 1;
        }
    }
    eprintln!("Taskbar {rect:?}, surface hits: {surfaces}, UIA failures: {errors}");
    eprintln!("Blank locations: {verified}, excluded controls: {passed}");
    assert!(verified > 0 && passed > 0 && rx.try_recv().is_err());
    drop(Listener::arm().expect("listener can be installed and removed"));
}

fn custom_context(path: &str, view: u64, class: &str) -> MenuContext {
    MenuContext {
        targets: vec![TargetKind::File],
        paths: vec![path.into()],
        directory: Some(r"C:\demo".into()),
        source_process: "explorer.exe".into(),
        window_class: class.into(),
        capture: Some(Box::new(arem_core::MenuCaptureStats {
            explorer_view: view,
            ..Default::default()
        })),
        ..Default::default()
    }
}

fn custom_hit(point: POINT) -> CustomHit {
    CustomHit {
        point,
        window: 7,
        view: 8,
        root: 9,
        pid: 10,
        context: custom_context(r"C:\demo\report.txt", 8, "CabinetWClass"),
    }
}

#[test]
fn custom_release_cancels_mismatched_presses_and_windows() {
    let point = POINT { x: 320, y: 240 };
    let now = Instant::now();
    let hit = custom_hit(point);
    let window = hit.window;
    let dragged = POINT {
        x: point.x + 5,
        ..point
    };

    assert!(custom_release(Box::new(hit.clone()), now, dragged, window, now).is_none());
    assert!(custom_release(Box::new(hit.clone()), now, point, window + 1, now).is_none());
    assert!(
        custom_release(
            Box::new(hit.clone()),
            now,
            point,
            window,
            now + Duration::from_secs(3)
        )
        .is_none()
    );

    let Some(request) = custom_release(Box::new(hit), now, point, window, now) else {
        panic!("matching custom press and release should open");
    };
    assert!(request.hit.point == point);
    assert!(request.release == point);
}

#[test]
fn custom_queue_keeps_prepare_once_before_open_and_leaves_release_room() {
    const { assert!(CUSTOM_QUEUE_CAPACITY >= 2) };
    let point = POINT { x: 320, y: 240 };
    let (tx, rx) = mpsc::sync_channel::<CustomMessage>(CUSTOM_QUEUE_CAPACITY);
    let mut queue = CustomQueue::new(tx);

    // The press queues Prepare once; a repeated press does not duplicate it.
    queue.prepare();
    queue.prepare();
    // The release must fit even while Prepare is still waiting for the worker.
    let request = CustomRequest {
        hit: Box::new(custom_hit(point)),
        release: point,
    };
    assert!(queue.open(request).is_ok());

    assert!(matches!(rx.try_recv(), Ok(CustomMessage::Prepare)));
    assert!(matches!(rx.try_recv(), Ok(CustomMessage::Open(_))));
    assert!(rx.try_recv().is_err());

    // Later presses only enqueue Open; Prepare is one-shot.
    queue.prepare();
    let request = CustomRequest {
        hit: Box::new(custom_hit(POINT { x: 330, y: 240 })),
        release: POINT { x: 330, y: 240 },
    };
    assert!(queue.open(request).is_ok());
    assert!(matches!(rx.try_recv(), Ok(CustomMessage::Open(_))));
    assert!(rx.try_recv().is_err());
}

#[test]
fn custom_first_is_opt_in_and_taskbar_off_is_skipped() {
    let mut behavior = BehaviorConfig::default();
    assert!(!custom_first_enabled(&behavior, true));
    assert!(!custom_first_enabled(&behavior, false));
    behavior.custom_first_extensions = vec![" .TXT ".into(), "md".into()];
    assert!(custom_first_enabled(&behavior, true));
    assert!(!custom_first_enabled(&behavior, false));
    assert!(behavior.custom_first_matches(std::path::Path::new(r"C:\demo\report.txt")));
    assert!(behavior.custom_first_matches(std::path::Path::new(r"C:\demo\README.MD")));
    assert!(!behavior.custom_first_matches(std::path::Path::new(r"C:\demo\image.png")));
    assert!(!behavior.custom_first_matches(std::path::Path::new(r"C:\demo\noext")));
    assert!(!taskbar_enabled(&behavior));
    behavior.taskbar_menu = TaskbarMode::CtrlRightClick;
    assert!(taskbar_enabled(&behavior));
}

#[test]
fn view_maintenance_initializes_com_lazily_before_maintain() {
    use std::cell::Cell;

    let view = ExplorerView {
        view: HWND(8 as _),
        root: HWND(9 as _),
        window: HWND(7 as _),
        pid: 10,
    };

    // No view: do not initialize COM; maintenance still clears state.
    let mut com: Option<u8> = None;
    let started = Cell::new(false);
    let maintained = Cell::new(false);
    assert!(maintain_view(
        None,
        &mut com,
        || {
            started.set(true);
            Some(0)
        },
        |current| {
            assert!(current.is_none());
            maintained.set(true);
        },
    ));
    assert!(!started.get());
    assert!(com.is_none());
    assert!(maintained.get());

    // A view initializes COM before maintain runs.
    let mut com: Option<u8> = None;
    let started = Cell::new(false);
    let maintained = Cell::new(false);
    assert!(maintain_view(
        Some(view),
        &mut com,
        || {
            assert!(!maintained.get());
            started.set(true);
            Some(42)
        },
        |current| {
            assert!(started.get());
            assert!(current == Some(view.view));
            maintained.set(true);
        },
    ));
    assert_eq!(com, Some(42));
    assert!(maintained.get());

    // An eager taskbar apartment is reused, never initialized twice.
    let mut com: Option<u8> = Some(7);
    let mut maintained = false;
    assert!(maintain_view(
        Some(view),
        &mut com,
        || panic!("existing COM apartment must be reused"),
        |current| {
            assert!(current == Some(view.view));
            maintained = true;
        },
    ));
    assert_eq!(com, Some(7));
    assert!(maintained);

    // Failed initialization fails closed and skips maintenance.
    let mut com: Option<u8> = None;
    let mut maintained = false;
    assert!(!maintain_view(
        Some(view),
        &mut com,
        || None,
        |_| maintained = true,
    ));
    assert!(com.is_none());
    assert!(!maintained);
}

#[test]
fn custom_hit_checks_kind_specific_opt_in() {
    let point = POINT { x: 320, y: 240 };
    let view = ExplorerView {
        view: HWND(8 as _),
        root: HWND(9 as _),
        window: HWND(7 as _),
        pid: 10,
    };
    let mut behavior = BehaviorConfig {
        custom_first_extensions: vec!["txt".into()],
        ..BehaviorConfig::default()
    };

    let file = custom_context(r"C:\demo\report.txt", 8, "CabinetWClass");
    assert!(CustomHit::new(&behavior, point, view, file).is_some());

    let folder = {
        let mut context = custom_context(r"C:\demo\Documents", 8, "CabinetWClass");
        context.targets = vec![TargetKind::Directory];
        context
    };
    assert!(CustomHit::new(&behavior, point, view, folder.clone()).is_none());

    let txt_folder = {
        let mut context = custom_context(r"C:\demo\notes.txt", 8, "CabinetWClass");
        context.targets = vec![TargetKind::Directory];
        context
    };
    assert!(CustomHit::new(&behavior, point, view, txt_folder.clone()).is_none());

    behavior.custom_first_extensions.push(":folders".into());
    assert!(CustomHit::new(&behavior, point, view, folder).is_some());
    assert!(CustomHit::new(&behavior, point, view, txt_folder).is_some());
}

#[test]
fn custom_hit_accepts_multi_only_with_explicit_opt_in_and_matching_targets() {
    let point = POINT { x: 320, y: 240 };
    let view = ExplorerView {
        view: HWND(8 as _),
        root: HWND(9 as _),
        window: HWND(7 as _),
        pid: 10,
    };
    let mut multi = custom_context(r"C:\demo\a.txt", 8, "CabinetWClass");
    multi.paths = vec![r"C:\demo\a.txt".into(), r"C:\demo\b.txt".into()];
    multi.targets = vec![TargetKind::File, TargetKind::Multiple];

    let mut behavior = BehaviorConfig::default();
    assert!(CustomHit::new(&behavior, point, view, multi.clone()).is_none());
    behavior.custom_first_extensions = vec![":multi".into()];
    assert!(CustomHit::new(&behavior, point, view, multi.clone()).is_some());

    let mut folders = multi.clone();
    folders.paths = vec![r"C:\demo\One".into(), r"C:\demo\Two".into()];
    folders.targets = vec![TargetKind::Directory, TargetKind::Multiple];
    assert!(CustomHit::new(&behavior, point, view, folders).is_some());

    let mut mixed = multi.clone();
    mixed.targets = vec![
        TargetKind::File,
        TargetKind::Directory,
        TargetKind::Multiple,
    ];
    assert!(CustomHit::new(&behavior, point, view, mixed).is_some());

    let mut missing_multiple = multi.clone();
    missing_multiple.targets = vec![TargetKind::File];
    assert!(CustomHit::new(&behavior, point, view, missing_multiple).is_none());

    let mut unsupported_target = multi.clone();
    unsupported_target.targets = vec![
        TargetKind::File,
        TargetKind::Background,
        TargetKind::Multiple,
    ];
    assert!(CustomHit::new(&behavior, point, view, unsupported_target).is_none());

    let mut blank_path = multi.clone();
    blank_path.paths[1] = "  ".into();
    assert!(CustomHit::new(&behavior, point, view, blank_path).is_none());

    let mut too_many = multi.clone();
    too_many.paths = (0..65)
        .map(|index| format!(r"C:\demo\f{index}.txt"))
        .collect();
    assert!(CustomHit::new(&behavior, point, view, too_many).is_none());

    let mut single_with_multi_targets = multi.clone();
    single_with_multi_targets.paths.truncate(1);
    assert!(CustomHit::new(&behavior, point, view, single_with_multi_targets).is_none());

    let mut different_dirs = multi.clone();
    different_dirs.paths[1] = r"C:\other\b.txt".into();
    assert!(CustomHit::new(&behavior, point, view, different_dirs).is_none());

    // `:multi` never enables the single-file custom-first path.
    let single = custom_context(r"C:\demo\a.txt", 8, "CabinetWClass");
    assert!(CustomHit::new(&behavior, point, view, single).is_none());
}

#[test]
fn custom_first_accepts_only_unmodified_matching_hits() {
    let none = ModifierState::default();
    assert!(accepts_custom(none));
    for keys in [
        ModifierState { ctrl: true, ..none },
        ModifierState {
            shift: true,
            ..none
        },
        ModifierState { alt: true, ..none },
        ModifierState { win: true, ..none },
    ] {
        assert!(!accepts_custom(keys));
    }
    let point = POINT { x: 320, y: 240 };
    let now = Instant::now();
    let hit = CustomHit {
        point,
        window: 7,
        view: 8,
        root: 9,
        pid: 10,
        context: custom_context(r"C:\demo\report.txt", 8, "CabinetWClass"),
    };
    assert!(hit.current(point));
    for jittered in [
        POINT {
            x: point.x + 4,
            y: point.y,
        },
        POINT {
            x: point.x - 4,
            y: point.y,
        },
        POINT {
            x: point.x,
            y: point.y + 4,
        },
        POINT {
            x: point.x,
            y: point.y - 4,
        },
        POINT {
            x: point.x + 4,
            y: point.y - 4,
        },
    ] {
        assert!(hit.current(jittered), "{jittered:?}");
    }
    for jittered in [
        POINT {
            x: point.x + 5,
            y: point.y,
        },
        POINT {
            x: point.x - 5,
            y: point.y,
        },
        POINT {
            x: point.x,
            y: point.y + 5,
        },
        POINT {
            x: point.x,
            y: point.y - 5,
        },
        POINT {
            x: point.x + 4,
            y: point.y + 5,
        },
    ] {
        assert!(!hit.current(jittered), "{jittered:?}");
    }
    assert!(within_pair(
        point,
        now,
        point,
        now + Duration::from_millis(100)
    ));
    assert!(within_pair(
        point,
        now,
        POINT {
            x: point.x + 4,
            y: point.y - 4
        },
        now + Duration::from_millis(100)
    ));
    assert!(!within_pair(
        point,
        now,
        POINT {
            x: point.x + 5,
            ..point
        },
        now + Duration::from_millis(100)
    ));
    assert!(!within_pair(
        point,
        now,
        point,
        now + Duration::from_secs(3)
    ));
}

#[test]
fn custom_hit_jitter_tolerance_is_shared_and_overflow_safe() {
    let min = POINT {
        x: i32::MIN,
        y: i32::MIN,
    };
    let max = POINT {
        x: i32::MAX,
        y: i32::MAX,
    };
    assert!(within_jitter(min, min));
    assert!(within_jitter(max, max));
    assert!(!within_jitter(min, max));
    let hit = CustomHit {
        point: min,
        ..custom_hit(min)
    };
    assert!(hit.current(POINT {
        x: i32::MIN + 4,
        y: i32::MIN + 4,
    }));
    assert!(!hit.current(POINT {
        x: i32::MIN + 5,
        y: i32::MIN,
    }));
}

#[test]
fn custom_revalidation_requires_same_file_and_view_identity() {
    let expected = custom_context(r"C:\Demo\Report.TXT", 21, "CabinetWClass");
    let actual = custom_context(r"c:\demo\report.txt", 21, "CabinetWClass");
    assert!(same_selection(&expected, &actual));
    let mut changed = actual.clone();
    changed.paths = vec![r"C:\demo\other.txt".into()];
    assert!(!same_selection(&expected, &changed));
    let mut changed_kind = actual.clone();
    changed_kind.targets = vec![TargetKind::Directory];
    assert!(!same_selection(&expected, &changed_kind));
    let mut multi = actual.clone();
    multi.paths.push(r"C:\demo\other.txt".into());
    assert!(!same_selection(&expected, &multi));
    let mut other_view = actual.clone();
    other_view.capture = Some(Box::new(arem_core::MenuCaptureStats {
        explorer_view: 22,
        ..Default::default()
    }));
    assert!(!same_selection(&expected, &other_view));
    let mut other_class = actual.clone();
    other_class.window_class = "ExploreWClass".into();
    assert!(!same_selection(&expected, &other_class));
    let mut other_process = actual.clone();
    other_process.source_process = "other.exe".into();
    assert!(!same_selection(&expected, &other_process));
}

#[test]
fn custom_revalidation_requires_the_full_multi_selection_set() {
    let mut expected = custom_context(r"C:\demo\a.txt", 21, "CabinetWClass");
    expected.paths = vec![r"C:\Demo\A.TXT".into(), r"C:\Demo\b.md".into()];
    expected.targets = vec![TargetKind::File, TargetKind::Multiple];
    let mut actual = expected.clone();
    actual.paths = vec![r"c:\demo\b.md".into(), r"c:\demo\a.txt".into()];
    assert!(same_selection(&expected, &actual));

    let mut missing = actual.clone();
    missing.paths.pop();
    assert!(!same_selection(&expected, &missing));

    let mut changed = actual.clone();
    changed.paths[1] = r"c:\demo\c.txt".into();
    assert!(!same_selection(&expected, &changed));

    let mut changed_targets = actual.clone();
    changed_targets.targets = vec![
        TargetKind::File,
        TargetKind::Directory,
        TargetKind::Multiple,
    ];
    assert!(!same_selection(&expected, &changed_targets));

    let mut other_view = actual.clone();
    other_view.capture = Some(Box::new(arem_core::MenuCaptureStats {
        explorer_view: 22,
        ..Default::default()
    }));
    assert!(!same_selection(&expected, &other_view));

    let mut other_directory = actual.clone();
    other_directory.directory = Some(r"C:\Other".into());
    assert!(!same_selection(&expected, &other_directory));
}

#[test]
fn context_menu_fallback_packs_signed_screen_coordinates() {
    for point in [
        POINT { x: 1920, y: 1080 },
        POINT { x: -10, y: -20 },
        POINT {
            x: -32768,
            y: 32767,
        },
    ] {
        let raw = context_menu_lparam(point).0 as usize;
        assert_eq!((raw & 0xffff) as u16 as i16, point.x as i16);
        assert_eq!(((raw >> 16) & 0xffff) as u16 as i16, point.y as i16);
    }
}
