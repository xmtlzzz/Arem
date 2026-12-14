//! Opt-in Windows regression exercise. No system clicks, services or user files.
use crate::menu_view::{ContextMenuSurface, MenuModel, SurfaceMode};
use arem_core::{IpcRequest, MenuContext, MenuIconData, read_frame, write_frame};
use arem_runtime::settings::Settings;
use gpui_kit::{AppContext, WindowOptions, px, size};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

pub(super) fn resources() -> (usize, u32) {
    let mut info = PROCESS_MEMORY_COUNTERS_EX::default();
    let mut handles = 0;
    unsafe {
        let process = GetCurrentProcess();
        GetProcessMemoryInfo(process, (&raw mut info).cast(), size_of_val(&info) as u32).unwrap();
        GetProcessHandleCount(process, &mut handles).unwrap();
    }
    (info.PrivateUsage, handles)
}

fn mode() -> SurfaceMode {
    SurfaceMode::Popup(Rc::new(|_, _| {}))
}

pub(super) fn run_isolated() -> bool {
    // GPUI + AccessKit own process-global state. Isolate both the metrics
    // and the HWND lifetime when running all ignored tests together.
    const CHILD: &str = "AREM_TEST_ISOLATED_FRAMES";
    if std::env::var_os(CHILD).is_none() {
        let thread = std::thread::current();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                thread.name().unwrap(),
                "--nocapture",
            ])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success(), "isolated graphics test failed: {status}");
        return true;
    }
    false
}

#[test]
#[ignore = "requires a Windows graphics device"]
fn stress_hidden_menu_frames() {
    if run_isolated() {
        return;
    }
    let done = Rc::new(Cell::new(false));
    let passed = done.clone();
    gpui_kit::application()
        .with_assets(crate::assets::AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let settings = Settings::default();
            let mut context = MenuContext::sample_file();
            let model = MenuModel::from_shell(&settings, &context);
            let open = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    cx.new(|cx| ContextMenuSurface::new(model, mode(), |_, _, _| {}, window, cx))
                },
            );
            cx.spawn(async move |cx| {
                let (handle, view) = open.await.unwrap();
                handle
                    .update(cx, |_, w, _| w.resize(size(px(420.), px(720.))))
                    .unwrap();
                for _ in 0..100 {
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                    if handle
                        .update(cx, |_, w, _| w.viewport_size().height > px(600.))
                        .unwrap()
                    {
                        break;
                    }
                }
                let start = Instant::now();
                let mut baseline = None;
                for i in 1..=1000 {
                    // Rotate more than a full cache of different pixel values.
                    let rgba = [i as u8, 64, 95, 255].repeat(24 * 24);
                    context.native_items[0].icon_rgba = MenuIconData::from_rgba(24, 24, &rgba);
                    let request = IpcRequest::ShowContextMenu {
                        request_id: i,
                        context,
                    };
                    let mut frame = Vec::new();
                    write_frame(&mut frame, &request).unwrap();
                    let IpcRequest::ShowContextMenu {
                        context: decoded, ..
                    } = read_frame(frame.as_slice()).unwrap()
                    else {
                        unreachable!()
                    };
                    context = decoded;
                    let mut model = MenuModel::from_shell(&settings, &context);
                    model.work_size = Some((420., 720.));
                    handle
                        .update(cx, |_, w, cx| {
                            assert!(w.viewport_size().height > px(600.));
                            view.update(cx, |surface, cx| {
                                surface.reset_popup(model, mode(), |_, _, _| {}, w, cx)
                            });
                            w.refresh();
                            w.draw(cx).clear(cx);
                        })
                        .unwrap();
                    if matches!(i, 100 | 500 | 1000) {
                        let (bytes, handles) = resources();
                        eprintln!(
                            "{i} frames, {} KiB private, {handles} handles, {:?} elapsed",
                            bytes / 1024,
                            start.elapsed()
                        );
                        if let Some((prior, count)) = baseline {
                            assert!(handles < count + 64, "possible handle leak");
                            assert!(bytes < prior + 32 * 1024 * 1024, "possible retained frames");
                        }
                        baseline = Some((bytes, handles));
                    }
                    if i % 25 == 0 {
                        cx.background_executor()
                            .timer(Duration::from_millis(1))
                            .await;
                    }
                }
                passed.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    assert!(done.get());
}
