//! Standalone Win32 native popup menu preview powered by `arem_win::native_menu`.
//!
//! No arguments or `--smoke` runs strictly offscreen verification across Dark, Light, and
//! High-Contrast themes at 96 / 120 / 144 / 192 DPI plus lazy submenu generation rejection,
//! session caching, and single-shot dispatch checks (zero visible windows, zero focus steal).
//! Only `--show` opens a live interactive popup at the cursor.

use std::error::Error;
use std::thread;
use std::time::Duration;

use arem_core::{
    MenuContext, MenuEngine, MenuIconData, MenuView, MenuViewItem, NativeMenuItem, ResolvedAction,
    ResolvedEntry, ResolvedOrigin, ThemeConfig, ThemePreset, UiLocale, default_nilesoft_config_for,
};
use arem_win::cursor_pos;
use arem_win::native_menu::{
    ActiveSelection, DeliverOutcome, ExpandDispatch, MenuKey, NativeBranchSession,
    NativeDispatchGuard, NativeMenuPalette, NativeMenuState, NativePopupOutcome, NativePopupWindow,
    NativeRendererSupport, StateOutcome, enable_per_monitor_dpi_v2, native_renderer_support,
    run_offscreen_smoke,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const SMOKE_DPIS: [u32; 4] = [96, 120, 144, 192];

struct SampleMenu {
    view: MenuView,
    theme: ThemeConfig,
    zip_deferred_index: usize,
    git_deferred_index: usize,
}

fn sample_menu(preset: ThemePreset) -> SampleMenu {
    let mut config = default_nilesoft_config_for(UiLocale::ZhCn);
    config.behavior.show_quick_actions = true;
    config.theme = ThemeConfig::from_preset(preset);

    let mut context = MenuContext::sample_file_for(UiLocale::ZhCn);
    // Attach a semi-transparent RGBA icon to verify real alpha blending in the preview.
    let mut badge = vec![0u8; 16 * 16 * 4];
    for y in 2..14 {
        for x in 2..14 {
            let idx = (y * 16 + x) * 4;
            badge[idx] = 0x38;
            badge[idx + 1] = 0xB6;
            badge[idx + 2] = 0xFF;
            badge[idx + 3] = 0xC0;
        }
    }
    if let Some(first) = context.native_items.first_mut() {
        first.icon_rgba = MenuIconData::from_rgba(16, 16, &badge);
    }

    let zip_deferred_index = context.native_items.len();
    context.native_items.push(NativeMenuItem {
        deferred: true,
        command_id: 0,
        title: "7-Zip".into(),
        raw_title: "7-Zip".into(),
        enabled: true,
        ..Default::default()
    });

    let git_deferred_index = context.native_items.len();
    context.native_items.push(NativeMenuItem {
        deferred: true,
        command_id: 0,
        title: "Git".into(),
        raw_title: "Git".into(),
        enabled: true,
        ..Default::default()
    });

    let resolved = MenuEngine::resolve(&config, &context, None);
    SampleMenu {
        view: MenuView::from_resolved(&resolved),
        theme: config.theme,
        zip_deferred_index,
        git_deferred_index,
    }
}

fn sample_raw_branch(deferred_index: usize, zip_idx: usize, git_idx: usize) -> Vec<NativeMenuItem> {
    if deferred_index == zip_idx {
        vec![
            NativeMenuItem {
                command_id: 6101,
                title: "解压到当前文件夹".into(),
                raw_title: "解压到当前文件夹".into(),
                enabled: true,
                ..Default::default()
            },
            NativeMenuItem {
                command_id: 6102,
                title: "添加到压缩包…".into(),
                raw_title: "添加到压缩包…".into(),
                enabled: true,
                ..Default::default()
            },
        ]
    } else if deferred_index == git_idx {
        vec![
            NativeMenuItem {
                command_id: 6201,
                title: "Git Status".into(),
                raw_title: "Git Status".into(),
                enabled: true,
                ..Default::default()
            },
            NativeMenuItem {
                command_id: 6202,
                title: "Git Diff".into(),
                raw_title: "Git Diff".into(),
                enabled: true,
                ..Default::default()
            },
        ]
    } else {
        Vec::new()
    }
}

fn project_native_branch(raw_items: Vec<NativeMenuItem>) -> Vec<ResolvedEntry> {
    raw_items
        .into_iter()
        .map(|item| {
            ResolvedEntry::Action(ResolvedAction {
                id: format!("native:{}", item.command_id),
                title: item.title,
                icon: None,
                native_icon: item.icon_rgba,
                enabled: item.enabled,
                checked: item.checked,
                origin: ResolvedOrigin::Native {
                    command_id: item.command_id,
                    verb: item.verb,
                },
                breadcrumb: Vec::new(),
            })
        })
        .collect()
}

struct DeferredSmokeSummary {
    stale_dropped: usize,
    cache_hits: usize,
    applied: usize,
}

/// Strictly offscreen verification of B-03 lazy submenu generation rejection, session caching,
/// cancellation on close, and single-shot activation. Never creates a visible window.
fn verify_deferred_smoke(sample: &SampleMenu) -> Result<DeferredSmokeSummary> {
    let zip_idx = sample.zip_deferred_index;
    let git_idx = sample.git_deferred_index;
    let session = NativeBranchSession::new(|_index, raw| project_native_branch(raw));
    let palette = NativeMenuPalette::from_theme(&sample.theme);
    let mut state = NativeMenuState::new(sample.view.clone(), palette, Some((1280.0, 720.0)));

    let find_deferred_row = |state: &NativeMenuState, target: usize| -> Result<usize> {
        state
            .visible_items()
            .iter()
            .position(
                |item| matches!(item, MenuViewItem::SubMenu(s) if s.deferred_index == Some(target)),
            )
            .ok_or_else(|| format!("missing deferred submenu row {target}").into())
    };

    // 1. Enter deferred branch A (7-Zip) -> request generation 1.
    let zip_row = find_deferred_row(&state, zip_idx)?;
    state.set_selection(Some(ActiveSelection::Item(zip_row)));
    let StateOutcome::RequestExpand(req_zip) = state.on_key(MenuKey::Right) else {
        return Err("expected RequestExpand for 7-Zip".into());
    };
    let ExpandDispatch::Pending(fetch_zip) = session.submit_request(&req_zip) else {
        return Err("expected Pending dispatch for 7-Zip".into());
    };
    let _ = session.take_next_fetch();

    // 2. Rapidly ascend and switch to deferred branch B (Git) before 7-Zip replies!
    if state.on_key(MenuKey::Left) != StateOutcome::Changed {
        return Err("expected Left to ascend from 7-Zip".into());
    }
    session.cancel_active_expand();

    let git_row = find_deferred_row(&state, git_idx)?;
    state.set_selection(Some(ActiveSelection::Item(git_row)));
    let StateOutcome::RequestExpand(req_git) = state.on_key(MenuKey::Right) else {
        return Err("expected RequestExpand for Git".into());
    };
    let ExpandDispatch::Pending(fetch_git) = session.submit_request(&req_git) else {
        return Err("expected Pending dispatch for Git".into());
    };
    let _ = session.take_next_fetch();

    // 3. Late reply for 7-Zip arrives -> MUST be rejected as stale without overwriting Git!
    let stale_status = session.deliver_reply(
        fetch_zip.generation,
        fetch_zip.deferred_index,
        sample_raw_branch(zip_idx, zip_idx, git_idx),
    );
    if !matches!(stale_status, DeliverOutcome::Stale { .. }) {
        return Err(format!("expected stale rejection for 7-Zip, got {stale_status:?}").into());
    }
    if state.apply_deferred_branch(
        fetch_zip.generation,
        fetch_zip.deferred_index,
        &project_native_branch(sample_raw_branch(zip_idx, zip_idx, git_idx)),
    ) {
        return Err("state accepted stale 7-Zip generation".into());
    }

    // 4. Active reply for Git arrives -> applied cleanly and projects Git children!
    if session.deliver_reply(
        fetch_git.generation,
        fetch_git.deferred_index,
        sample_raw_branch(git_idx, zip_idx, git_idx),
    ) != DeliverOutcome::Applied
    {
        return Err("expected Git reply to apply".into());
    }
    let ready = session.take_ready_updates();
    if ready.len() != 1
        || !state.apply_deferred_branch(
            ready[0].generation,
            ready[0].deferred_index,
            &ready[0].entries,
        )
    {
        return Err("failed to apply resolved Git branch to NativeMenuState".into());
    }
    if !matches!(
        state.visible_items().first(),
        Some(MenuViewItem::Action(row)) if row.title == "Git Status"
    ) {
        return Err("expected first Git child row to be 'Git Status'".into());
    }

    // 5. Re-requesting Git on the session hits the session cache (no duplicate pipe fetch).
    if !matches!(session.request_expand(git_idx), ExpandDispatch::Cached(_)) {
        return Err("expected cached dispatch on re-requesting Git".into());
    }

    // 6. Single-shot dispatch + cancel on activation.
    let guard = NativeDispatchGuard::new();
    let activated = guard.accept_outcome(state.on_key(MenuKey::Enter));
    if !matches!(activated, Some(NativePopupOutcome::Activated(_))) {
        return Err("expected single-shot activation of Git Status".into());
    }
    if guard.accept_outcome(StateOutcome::Dismissed).is_some() || guard.execution_count() != 1 {
        return Err("single-shot guard violated".into());
    }
    session.cancel();
    if !session.is_cancelled() || session.request_expand(zip_idx) != ExpandDispatch::Cancelled {
        return Err("session accepted fetch after cancel".into());
    }

    let stats = session.stats();
    Ok(DeferredSmokeSummary {
        stale_dropped: stats.stale_dropped,
        cache_hits: stats.cache_hits,
        applied: stats.applied,
    })
}

fn parse_theme(arg: Option<&str>) -> ThemePreset {
    match arg {
        Some("light") => ThemePreset::LightFluent,
        Some("nilesoft") => ThemePreset::NilesoftDark,
        Some("midnight") => ThemePreset::MidnightGlass,
        _ => ThemePreset::DarkFluent,
    }
}

fn run_smoke() -> Result<()> {
    let sample = sample_menu(ThemePreset::DarkFluent);
    let report = run_offscreen_smoke(&sample.view, &SMOKE_DPIS)?;
    let deferred = verify_deferred_smoke(&sample)?;
    let sizes: Vec<String> = report
        .surface_sizes
        .iter()
        .map(|(dpi, w, h)| format!("{dpi}dpi={w}x{h}"))
        .collect();
    println!(
        "native_popup smoke ok quick={} root_items={} actions={} themes={} deferred_applied={} stale_dropped={} cache_hits={} {}",
        report.quick_actions,
        report.root_items,
        report.total_actions,
        report.themes_verified,
        deferred.applied,
        deferred.stale_dropped,
        deferred.cache_hits,
        sizes.join(" ")
    );
    Ok(())
}

fn run_show(preset: ThemePreset) -> Result<()> {
    enable_per_monitor_dpi_v2();
    let sample = sample_menu(preset);
    if let NativeRendererSupport::FallbackToGpui(reason) = native_renderer_support(&sample.theme) {
        println!("native renderer fallback recommended: {reason:?}");
    }
    let session = NativeBranchSession::new(|_index, raw| project_native_branch(raw));
    let worker_session = session.clone();
    let zip_idx = sample.zip_deferred_index;
    let git_idx = sample.git_deferred_index;
    let worker = thread::spawn(move || {
        while !worker_session.is_cancelled() {
            if let Some(fetch) = worker_session.wait_next_fetch(Duration::from_millis(25)) {
                let raw = sample_raw_branch(fetch.deferred_index, zip_idx, git_idx);
                let _ = worker_session.deliver_reply(fetch.generation, fetch.deferred_index, raw);
            }
        }
    });
    let cursor = cursor_pos();
    let outcome =
        NativePopupWindow::show_with_session(sample.view, &sample.theme, cursor, Some(session))?;
    let _ = worker.join();
    match outcome {
        NativePopupOutcome::Activated(binding) => println!(
            "selected {} {:?} {} (quick_bar={})",
            binding.id, binding.command, binding.title, binding.from_quick_bar
        ),
        NativePopupOutcome::Dismissed => println!("no selection"),
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("--smoke") => run_smoke(),
        Some("--show") => {
            let preset = parse_theme(args.get(1).map(String::as_str));
            run_show(preset)
        }
        _ => Err("usage: native_popup [--smoke | --show [dark|light|nilesoft|midnight]]".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::MenuCommandRef;

    #[test]
    fn offscreen_smoke_covers_themes_all_four_dpis_and_deferred_generation_rejection() -> Result<()>
    {
        let sample = sample_menu(ThemePreset::DarkFluent);
        assert!(!sample.view.quick_actions.is_empty());
        let report = run_offscreen_smoke(&sample.view, &SMOKE_DPIS)?;
        assert_eq!(report.themes_verified, 3);
        assert_eq!(report.dpis_verified, SMOKE_DPIS);
        assert_eq!(report.surface_sizes.len(), 4);

        let deferred = verify_deferred_smoke(&sample)?;
        assert_eq!(deferred.applied, 1);
        assert!(deferred.stale_dropped >= 1);
        assert_eq!(deferred.cache_hits, 1);
        Ok(())
    }

    #[test]
    fn sample_view_preserves_quick_bar_native_and_custom_bindings() {
        let sample = sample_menu(ThemePreset::DarkFluent);
        let view = &sample.view;
        assert!(view.binding(0).is_none());
        assert!(
            view.quick_actions
                .iter()
                .any(|q| q.enabled && q.binding_index.is_some())
        );

        let custom = view
            .find_by_action_id("copy-full-path")
            .expect("custom copy-full-path binding");
        assert_eq!(
            custom.command,
            MenuCommandRef::Custom {
                rule_id: "copy-full-path".into()
            }
        );
        let native = view
            .find_by_action_id("native:4097")
            .expect("native 4097 binding");
        assert!(matches!(
            native.command,
            MenuCommandRef::Native {
                command_id: 4097,
                ..
            }
        ));
        assert_eq!(view.deferred_submenus().len(), 2);
    }
}
