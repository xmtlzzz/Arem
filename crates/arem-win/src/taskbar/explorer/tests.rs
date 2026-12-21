use super::*;

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn hwnd(raw: usize) -> HWND {
    HWND(raw as _)
}

fn view_key(root: usize, view: usize, pid: u32) -> ViewKey {
    ViewKey {
        root: hwnd(root),
        view: hwnd(view),
        pid,
    }
}

#[test]
fn browser_lease_expires_without_renewal() {
    assert!(!BROWSER_TTL.is_zero());
    assert!(BROWSER_TTL <= Duration::from_secs(1));
    let start = Instant::now();
    let key = view_key(1, 2, 3);
    let lease = BrowserLease::start(key, start);
    assert_eq!(
        cache_decision(Some(lease), key, start),
        CacheDecision::Reuse
    );
    assert_eq!(
        cache_decision(
            Some(lease),
            key,
            start + BROWSER_TTL - Duration::from_millis(1)
        ),
        CacheDecision::Reuse
    );
    assert!(!lease.expired(start + BROWSER_TTL - Duration::from_millis(1)));
    assert!(lease.expired(start + BROWSER_TTL));
    assert_eq!(
        cache_decision(Some(lease), key, start + BROWSER_TTL),
        CacheDecision::Rediscover
    );
    // Reusing the lease never pushes its fixed deadline back.
    assert_eq!(
        cache_decision(Some(lease), key, start + BROWSER_TTL + BROWSER_TTL),
        CacheDecision::Rediscover
    );
}

#[test]
fn browser_lease_rejects_root_view_or_pid_switch() {
    let now = Instant::now();
    let key = view_key(1, 2, 3);
    let lease = BrowserLease::start(key, now);
    assert_eq!(cache_decision(Some(lease), key, now), CacheDecision::Reuse);
    for switched in [view_key(9, 2, 3), view_key(1, 9, 3), view_key(1, 2, 9)] {
        assert_eq!(
            cache_decision(Some(lease), switched, now),
            CacheDecision::Rediscover
        );
    }
}

#[test]
fn invalid_browser_read_requests_full_rediscovery() {
    assert_eq!(SelectionRead::NoSelection.cached(), Some(None));
    assert_eq!(
        SelectionRead::Single(SelectedItem {
            path: r"C:\demo\a.txt".into(),
            kind: SelectedKind::File,
            display_name: None,
        })
        .cached(),
        Some(Some(vec![SelectedItem {
            path: r"C:\demo\a.txt".into(),
            kind: SelectedKind::File,
            display_name: None,
        }]))
    );
    assert_eq!(
        SelectionRead::Multiple(vec![
            SelectedItem {
                path: r"C:\demo\a.txt".into(),
                kind: SelectedKind::File,
                display_name: None,
            },
            SelectedItem {
                path: r"C:\demo\b.txt".into(),
                kind: SelectedKind::File,
                display_name: None,
            },
        ])
        .cached()
        .map(|value| value.map(|items| items.len())),
        Some(Some(2))
    );
    assert_eq!(SelectionRead::InvalidBrowser.cached(), None);
    assert_eq!(
        cache_decision(None, view_key(1, 2, 3), Instant::now()),
        CacheDecision::Rediscover
    );
}

#[test]
fn release_idle_resources_clears_probe_state_and_is_idempotent() {
    let mut probe = ExplorerProbe {
        viewed: Some(view_key(1, 2, 3)),
        ..ExplorerProbe::default()
    };
    probe.release_idle_resources();
    assert!(probe.viewed.is_none());
    assert!(probe.cached.is_none());
    assert!(probe.list_item.is_none());

    // Releasing an already clean probe is harmless, and later maintenance
    // without a view keeps it clean.
    probe.release_idle_resources();
    probe.maintain(None);
    assert!(probe.viewed.is_none());
    assert!(probe.cached.is_none());
    assert!(probe.list_item.is_none());
}

fn browser_identity(root: usize, view: usize, pid: u32) -> BrowserIdentity {
    BrowserIdentity {
        root: hwnd(root),
        view: hwnd(view),
        pid,
    }
}

#[test]
fn browser_identity_requires_exact_root_pid_and_view() {
    let key = view_key(1, 2, 3);
    assert!(browser_identity(1, 2, 3).matches(key));
    for candidate in [
        browser_identity(9, 2, 3),
        browser_identity(1, 9, 3),
        browser_identity(1, 2, 9),
    ] {
        assert!(!candidate.matches(key), "{candidate:?}");
    }
}

#[test]
fn browser_match_accepts_single_tab_and_unique_view_among_shared_root_tabs() {
    let key = view_key(10, 20, 7);
    let single = [browser_identity(10, 20, 7)];
    assert_eq!(unique_browser_match(&single, key), Some(0));
    assert_eq!(unique_browser_match(&[], key), None);

    // Windows 11 tabs share one CabinetWClass root and process, but each
    // tab's active shell view is a distinct SHELLDLL_DefView window.
    let tabs = [
        browser_identity(10, 21, 7),
        browser_identity(10, 20, 7),
        browser_identity(10, 22, 7),
    ];
    assert_eq!(unique_browser_match(&tabs, key), Some(1));
    assert_eq!(unique_browser_match(&tabs, view_key(10, 22, 7)), Some(2));
    assert_eq!(unique_browser_match(&tabs, view_key(10, 99, 7)), None);
    let non_matching = [
        browser_identity(11, 20, 7),
        browser_identity(10, 20, 8),
        browser_identity(10, 21, 7),
    ];
    assert_eq!(unique_browser_match(&non_matching, key), None);
}

#[test]
fn browser_match_rejects_duplicate_exact_view_ambiguity() {
    let key = view_key(10, 20, 7);
    let duplicated = [
        browser_identity(10, 20, 7),
        browser_identity(10, 21, 7),
        browser_identity(10, 20, 7),
    ];
    assert_eq!(unique_browser_match(&duplicated, key), None);
    // Duplicates of a different view never affect a unique exact hit.
    assert_eq!(
        unique_browser_match(&duplicated, view_key(10, 21, 7)),
        Some(1)
    );
    // A matching view under a different root or process is not a match,
    // and so cannot create ambiguity for the real candidate.
    let cross_root = [
        browser_identity(10, 20, 7),
        browser_identity(11, 20, 7),
        browser_identity(10, 20, 8),
    ];
    assert_eq!(unique_browser_match(&cross_root, key), Some(0));
}

#[test]
fn child_target_requires_i4_self_or_positive_child() {
    let self_child = VARIANT::from(CHILDID_SELF as i32);
    assert_eq!(variant_i32(&self_child), Some(0));
    assert_eq!(child_target(&self_child), Some(ChildTarget::SelfObject));

    let child = VARIANT::from(9i32);
    assert_eq!(variant_i32(&child), Some(9));
    assert_eq!(child_target(&child), Some(ChildTarget::Child(9)));

    assert_eq!(child_target(&VARIANT::from(-1i32)), None);
    assert_eq!(child_target(&VARIANT::default()), None);
    assert_eq!(variant_i32(&VARIANT::from(9i16)), None);
    assert_eq!(child_target(&VARIANT::from(9i16)), None);
}

#[test]
fn role_state_and_parent_stop_are_strict() {
    assert!(is_list_item_role(ROLE_SYSTEM_LISTITEM as i32));
    assert!(!is_list_item_role(ROLE_SYSTEM_LIST as i32));
    assert!(is_selected_state(STATE_SYSTEM_SELECTED as i32));
    assert!(is_selected_state((STATE_SYSTEM_SELECTED | 0x20) as i32));
    assert!(!is_selected_state(0));
    assert!(!is_selected_state(-1));
    assert!(parent_walk_stops(ROLE_SYSTEM_LIST as i32));
    assert!(parent_walk_stops(ROLE_SYSTEM_WINDOW as i32));
    assert!(!parent_walk_stops(ROLE_SYSTEM_LISTITEM as i32));
}

#[test]
fn names_match_shell_file_names_and_stems() {
    assert!(matches_file_name(
        &wide("report.txt"),
        r"C:\demo\report.txt"
    ));
    assert!(matches_file_name(&wide("REPORT"), r"C:\demo\report.txt"));
    assert!(matches_file_name(
        &wide("report.txt"),
        r"C:\demo\Report.TXT"
    ));
    assert!(matches_file_name(
        &wide("ångström"),
        r"C:\demo\ÅNGSTRÖM.txt"
    ));
    assert!(matches_file_name(
        &wide("Ångström"),
        r"C:\demo\ångström.txt"
    ));
    assert!(!matches_file_name(&[], r"C:\demo\report.txt"));
    assert!(!matches_file_name(
        &wide("other.txt"),
        r"C:\demo\report.txt"
    ));
    assert!(!matches_file_name(&wide("report"), r"C:\demo"));
}

#[test]
fn custom_first_folders_requires_explicit_token_and_never_matches_files() {
    let mut behavior = BehaviorConfig::default();
    assert!(!custom_first_folders_enabled(&behavior));
    for (value, expected) in [
        (":folders", true),
        (" \t:FoLdErS ", true),
        (":images", false),
        (":archives", false),
        ("folders", false),
        (":folder", false),
        (":folders.zip", false),
        (".folders", false),
        ("", false),
    ] {
        behavior.custom_first_extensions = vec![value.into()];
        assert_eq!(
            custom_first_folders_enabled(&behavior),
            expected,
            "{value:?}"
        );
    }
    behavior.custom_first_extensions = vec![":folders".into()];
    assert!(!behavior.custom_first_matches(Path::new(r"C:\demo\report.txt")));
    behavior.custom_first_extensions = vec!["txt".into(), ":FOLDERS".into()];
    assert!(custom_first_folders_enabled(&behavior));
    assert!(behavior.custom_first_matches(Path::new(r"C:\demo\report.txt")));
    assert!(matches!(
        selected_kind_allowed(
            r"C:\demo\report.txt",
            &behavior,
            SFGAO_FILESYSTEM.0,
            || panic!("ordinary files must not query extra attributes")
        ),
        Some(SelectedKind::File)
    ));
}

#[test]
fn selected_kind_maps_to_matching_target_kind() {
    assert_eq!(SelectedKind::File.target_kind(), TargetKind::File);
    assert_eq!(SelectedKind::Folder.target_kind(), TargetKind::Directory);
    assert_eq!(
        selection_directory(r"C:\Users\Alex\Projects\Arem Studio").as_deref(),
        Some(r"C:\Users\Alex\Projects")
    );
    assert_eq!(
        selection_directory(r"C:\Users\Alex\Projects\notes.txt").as_deref(),
        Some(r"C:\Users\Alex\Projects")
    );
}

#[test]
fn folder_name_matching_does_not_share_file_stem_fallback() {
    assert!(matches_selected_name(
        &wide("Arem Studio"),
        r"C:\Projects\Arem Studio",
        SelectedKind::Folder,
        None
    ));
    assert!(matches_selected_name(
        &wide("arem studio"),
        r"C:\Projects\Arem Studio",
        SelectedKind::Folder,
        None
    ));
    assert!(!matches_selected_name(
        &wide("bundle"),
        r"C:\Projects\bundle.zip",
        SelectedKind::Folder,
        None
    ));
    assert!(matches_selected_name(
        &wide("bundle.zip"),
        r"C:\Projects\bundle.zip",
        SelectedKind::Folder,
        None
    ));
    assert!(matches_selected_name(
        &wide("bundle"),
        r"C:\Projects\bundle.zip",
        SelectedKind::File,
        None
    ));
}

#[test]
fn localized_folder_display_name_matches_without_weakening_file_rules() {
    // A localized desktop.ini name (e.g. "文档") matches even though the
    // on-disk directory name is still "Documents".
    assert!(matches_selected_name(
        &wide("文档"),
        r"C:\Users\Alex\Documents",
        SelectedKind::Folder,
        Some("文档")
    ));
    assert!(matches_selected_name(
        &wide("Documents"),
        r"C:\Users\Alex\Documents",
        SelectedKind::Folder,
        Some("文档")
    ));
    assert!(matches_selected_name(
        &wide("my downloads"),
        r"C:\Users\Alex\Downloads",
        SelectedKind::Folder,
        Some("My Downloads")
    ));
    assert!(matches_selected_name(
        &wide("MY DOWNLOADS"),
        r"C:\Users\Alex\Downloads",
        SelectedKind::Folder,
        Some("My Downloads")
    ));
    assert!(!matches_selected_name(
        &wide("下载"),
        r"C:\Users\Alex\Documents",
        SelectedKind::Folder,
        Some("文档")
    ));
    // Empty and NUL-bearing names never match.
    assert!(!matches_selected_name(
        &wide("文档"),
        r"C:\Users\Alex\Documents",
        SelectedKind::Folder,
        Some("")
    ));
    assert!(!matches_selected_name(
        &[],
        r"C:\Users\Alex\Documents",
        SelectedKind::Folder,
        Some("文档")
    ));
    assert!(!matches_selected_name(
        &wide("文档\0"),
        r"C:\Users\Alex\Documents",
        SelectedKind::Folder,
        Some("文档")
    ));
    assert!(!matches_selected_name(
        &wide("文档"),
        r"C:\Users\Alex\Documents",
        SelectedKind::Folder,
        Some("文档\0")
    ));
    // File matching is unchanged and never falls back to a display name.
    assert!(matches_selected_name(
        &wide("report"),
        r"C:\demo\report.txt",
        SelectedKind::File,
        Some("报告")
    ));
    assert!(matches_selected_name(
        &wide("report.txt"),
        r"C:\demo\report.txt",
        SelectedKind::File,
        None
    ));
    assert!(!matches_selected_name(
        &wide("报告"),
        r"C:\demo\report.txt",
        SelectedKind::File,
        Some("报告")
    ));
}

#[test]
fn local_file_drive_requires_absolute_clean_leaf_path() {
    assert_eq!(local_file_drive(r"C:\demo\report.txt"), Some('C'));
    assert_eq!(local_file_drive(r"D:/demo/file.md"), Some('D'));
    assert_eq!(local_file_drive(r"C:\demo\..\report.txt"), None);
    assert_eq!(local_file_drive(r"C:\demo\.\report.txt"), None);
    assert_eq!(local_file_drive(r"C:\demo\"), None);
    assert_eq!(local_file_drive(r"C:demo\report.txt"), None);
    assert_eq!(local_file_drive(r"\\server\share\report.txt"), None);
    assert_eq!(local_file_drive(r"C:\demo\bad:name.txt"), None);
    assert_eq!(local_file_drive("C:"), None);
}

#[test]
fn process_path_helpers_compare_only_file_name() {
    let path = wide(r"C:\Windows\explorer.exe");
    let expected = wide("explorer.exe");
    assert_eq!(file_name_component(&path), expected.as_slice());
    assert!(ascii_eq(file_name_component(&path), "explorer.exe", true));
    assert!(ascii_eq(
        file_name_component(&wide(r"C:\Windows\EXPLORER.EXE")),
        "explorer.exe",
        true
    ));
    assert!(!ascii_eq(
        file_name_component(&wide(r"C:\Windows\notexplorer.exe")),
        "explorer.exe",
        true
    ));
    assert!(!ascii_eq(
        file_name_component(&wide(r"C:\Windows\explorer.exe.bak")),
        "explorer.exe",
        true
    ));
    assert!(!ascii_eq(file_name_component(&[]), "explorer.exe", true));
    assert!(ascii_eq(&wide("CabinetWClass"), "CabinetWClass", false));
    assert!(!ascii_eq(&wide("cabinetwclass"), "CabinetWClass", false));
}

#[test]
fn accessible_point_requires_inside_non_empty_rect() {
    let point = POINT { x: 10, y: 20 };
    assert!(point_in_rect(point, 10, 20, 1, 1));
    assert!(point_in_rect(POINT { x: 19, y: 29 }, 10, 20, 10, 10));
    assert!(!point_in_rect(POINT { x: 9, y: 20 }, 10, 20, 10, 10));
    assert!(!point_in_rect(POINT { x: 10, y: 19 }, 10, 20, 10, 10));
    assert!(!point_in_rect(POINT { x: 20, y: 20 }, 10, 20, 10, 10));
    assert!(!point_in_rect(POINT { x: 10, y: 30 }, 10, 20, 10, 10));
    assert!(!point_in_rect(point, 10, 20, 0, 10));
    assert!(!point_in_rect(point, 10, 20, 10, 0));
    assert!(!point_in_rect(point, 10, 20, -1, 10));
    assert!(!point_in_rect(point, 10, 20, 10, -1));
    assert!(point_in_rect(
        POINT { x: -50, y: -25 },
        i32::MIN,
        i32::MIN,
        i32::MAX,
        i32::MAX
    ));
    assert!(!point_in_rect(
        POINT { x: -1, y: -1 },
        i32::MIN,
        i32::MIN,
        i32::MAX,
        i32::MAX
    ));
    assert!(point_in_rect(
        POINT {
            x: i32::MAX,
            y: i32::MAX
        },
        i32::MAX,
        i32::MAX,
        i32::MAX,
        i32::MAX
    ));
    // Jitter tolerance on the lease never bypasses the live item
    // rectangle: a point four pixels past the edge is still outside.
    assert!(!point_in_rect(POINT { x: 104, y: 20 }, 10, 20, 90, 10));
}

#[test]
fn list_item_lease_tolerates_micro_jitter_and_expires_without_renewal() {
    assert!(!LIST_ITEM_TTL.is_zero());
    assert!(LIST_ITEM_TTL <= Duration::from_secs(1));
    let start = Instant::now();
    let key = view_key(1, 2, 3);
    let point = POINT { x: 100, y: 200 };
    let lease = ListItemLease::start(key, point, start);
    assert!(lease.usable(key, point, start));
    assert!(!lease.expired(start + LIST_ITEM_TTL - Duration::from_millis(1)));
    assert!(lease.usable(key, point, start + LIST_ITEM_TTL - Duration::from_millis(1)));
    assert!(lease.expired(start + LIST_ITEM_TTL));
    assert!(!lease.usable(key, point, start + LIST_ITEM_TTL));
    // Checking a live hit never extends the fixed one-second deadline.
    assert!(!lease.usable(key, point, start + LIST_ITEM_TTL + Duration::from_secs(1)));
    for switched in [view_key(9, 2, 3), view_key(1, 9, 3), view_key(1, 2, 9)] {
        assert!(!lease.usable(switched, point, start));
    }
    // High-DPI press jitter of up to four pixels keeps the cached hover
    // item; the release point is still checked against live MSAA bounds.
    for jittered in [
        POINT { x: 104, y: 200 },
        POINT { x: 96, y: 200 },
        POINT { x: 100, y: 204 },
        POINT { x: 100, y: 196 },
        POINT { x: 104, y: 196 },
        POINT { x: 96, y: 204 },
    ] {
        assert!(lease.usable(key, jittered, start), "{jittered:?}");
    }
    for jittered in [
        POINT { x: 105, y: 200 },
        POINT { x: 95, y: 200 },
        POINT { x: 100, y: 205 },
        POINT { x: 100, y: 195 },
        POINT { x: 104, y: 205 },
        POINT { x: 105, y: 204 },
    ] {
        assert!(!lease.usable(key, jittered, start), "{jittered:?}");
    }
}

#[test]
fn cached_list_item_state_must_be_selected_visible_and_onscreen() {
    assert!(is_visible_selected_state(STATE_SYSTEM_SELECTED as i32));
    assert!(is_visible_selected_state(
        (STATE_SYSTEM_SELECTED | 0x20) as i32
    ));
    assert!(!is_visible_selected_state(0));
    assert!(!is_visible_selected_state(-1));
    assert!(!is_visible_selected_state(
        (STATE_SYSTEM_SELECTED | STATE_SYSTEM_INVISIBLE) as i32
    ));
    assert!(!is_visible_selected_state(
        (STATE_SYSTEM_SELECTED | STATE_SYSTEM_OFFSCREEN) as i32
    ));
    assert!(!is_visible_selected_state(STATE_SYSTEM_INVISIBLE as i32));
    assert!(!is_visible_selected_state(STATE_SYSTEM_OFFSCREEN as i32));
}

#[test]
fn archive_folder_exception_accepts_zip_with_regular_file_attributes() {
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

    let behavior = BehaviorConfig {
        custom_first_extensions: vec![":archives".into()],
        ..BehaviorConfig::default()
    };
    assert!(selected_attributes_allowed(
        r"C:\demo\bundle.ZIP",
        &behavior,
        SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0,
        || FILE_ATTRIBUTE_ARCHIVE.0,
    ));
}

#[test]
fn archive_folder_exception_rejects_directory_masquerade() {
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

    let behavior = BehaviorConfig {
        custom_first_extensions: vec![":archives".into()],
        ..BehaviorConfig::default()
    };
    for attributes in [
        FILE_ATTRIBUTE_DIRECTORY.0,
        FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_ARCHIVE.0,
    ] {
        assert!(!selected_attributes_allowed(
            r"C:\demo\fake.zip",
            &behavior,
            SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0,
            || attributes,
        ));
    }
}

#[test]
fn archive_folder_exception_rejects_abnormal_file_attributes() {
    let behavior = BehaviorConfig {
        custom_first_extensions: vec![":archives".into()],
        ..BehaviorConfig::default()
    };
    for attributes in [
        INVALID_FILE_ATTRIBUTES,
        FILE_ATTRIBUTE_REPARSE_POINT.0,
        FILE_ATTRIBUTE_OFFLINE.0,
        FILE_ATTRIBUTE_DEVICE.0,
    ] {
        assert!(!selected_attributes_allowed(
            r"C:\demo\bundle.zip",
            &behavior,
            SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0,
            || attributes,
        ));
    }
}

#[test]
fn archive_folder_exception_queries_zero_times_without_config_match() {
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

    let path = r"C:\demo\bundle.zip";
    let folder = SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0;
    let mut queries = 0usize;

    let unconfigured = BehaviorConfig::default();
    assert!(!selected_attributes_allowed(
        path,
        &unconfigured,
        folder,
        || {
            queries += 1;
            FILE_ATTRIBUTE_ARCHIVE.0
        }
    ));
    assert_eq!(queries, 0);

    let text_only = BehaviorConfig {
        custom_first_extensions: vec![".txt".into()],
        ..BehaviorConfig::default()
    };
    assert!(!selected_attributes_allowed(
        path,
        &text_only,
        folder,
        || {
            queries += 1;
            FILE_ATTRIBUTE_ARCHIVE.0
        }
    ));
    assert_eq!(queries, 0);

    let documents = BehaviorConfig {
        custom_first_extensions: vec![":documents".into()],
        ..BehaviorConfig::default()
    };
    assert!(!selected_attributes_allowed(
        r"C:\demo\notes.txt",
        &documents,
        folder,
        || {
            queries += 1;
            FILE_ATTRIBUTE_ARCHIVE.0
        }
    ));
    assert_eq!(queries, 0);

    let archives = BehaviorConfig {
        custom_first_extensions: vec![":archives".into()],
        ..BehaviorConfig::default()
    };
    assert!(selected_attributes_allowed(path, &archives, folder, || {
        queries += 1;
        FILE_ATTRIBUTE_ARCHIVE.0
    }));
    assert_eq!(queries, 1);
}

#[test]
fn regular_folders_require_explicit_opt_in_and_verified_attributes() {
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

    let folder_shell = SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0;
    let folders = BehaviorConfig {
        custom_first_extensions: vec![":folders".into()],
        ..BehaviorConfig::default()
    };
    let text = BehaviorConfig {
        custom_first_extensions: vec!["txt".into()],
        ..BehaviorConfig::default()
    };
    let mut directory_queries = 0usize;
    assert_eq!(
        selected_kind_allowed(r"C:\Projects\Arem Studio", &folders, folder_shell, || {
            directory_queries += 1;
            FILE_ATTRIBUTE_DIRECTORY.0
        }),
        Some(SelectedKind::Folder)
    );
    assert_eq!(directory_queries, 1);
    let mut archive_flag_queries = 0usize;
    assert_eq!(
        selected_kind_allowed(r"C:\Projects\Arem Studio", &folders, folder_shell, || {
            archive_flag_queries += 1;
            FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_ARCHIVE.0
        }),
        Some(SelectedKind::Folder)
    );
    assert_eq!(archive_flag_queries, 1);
    let mut unconfigured_queries = 0usize;
    assert_eq!(
        selected_kind_allowed(r"C:\Projects\Arem Studio", &text, folder_shell, || {
            unconfigured_queries += 1;
            FILE_ATTRIBUTE_DIRECTORY.0
        }),
        None
    );
    assert_eq!(
        selected_kind_allowed(
            r"C:\Projects\Arem Studio",
            &BehaviorConfig::default(),
            folder_shell,
            || {
                unconfigured_queries += 1;
                FILE_ATTRIBUTE_DIRECTORY.0
            }
        ),
        None
    );
    assert_eq!(
        unconfigured_queries, 0,
        "non-opted folders must not query disk"
    );
}

#[test]
fn regular_folders_reject_reparse_offline_device_and_non_directory_attributes() {
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

    let folders = BehaviorConfig {
        custom_first_extensions: vec![":folders".into()],
        ..BehaviorConfig::default()
    };
    let folder_shell = SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0;
    for attributes in [
        INVALID_FILE_ATTRIBUTES,
        FILE_ATTRIBUTE_REPARSE_POINT.0,
        FILE_ATTRIBUTE_OFFLINE.0,
        FILE_ATTRIBUTE_DEVICE.0,
        FILE_ATTRIBUTE_ARCHIVE.0,
        FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0,
        FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_OFFLINE.0,
        FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_DEVICE.0,
    ] {
        let mut queries = 0usize;
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\Arem Studio", &folders, folder_shell, || {
                queries += 1;
                attributes
            }),
            None,
            "{attributes:#x}"
        );
        assert_eq!(queries, 1);
    }
    for attributes in [
        SFGAO_FOLDER.0,
        SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0 | SFGAO_LINK.0,
    ] {
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\Arem Studio", &folders, attributes, || {
                panic!("rejected shell flags must not query disk")
            }),
            None
        );
    }
}

#[test]
fn folders_and_archive_exceptions_remain_separate() {
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

    let folders = BehaviorConfig {
        custom_first_extensions: vec![":folders".into()],
        ..BehaviorConfig::default()
    };
    let archives = BehaviorConfig {
        custom_first_extensions: vec![":archives".into()],
        ..BehaviorConfig::default()
    };
    let both = BehaviorConfig {
        custom_first_extensions: vec![":folders".into(), ":archives".into()],
        ..BehaviorConfig::default()
    };
    let folder_shell = SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0;

    assert_eq!(
        selected_kind_allowed(r"C:\Projects\bundle.zip", &archives, folder_shell, || {
            FILE_ATTRIBUTE_ARCHIVE.0
        }),
        Some(SelectedKind::File)
    );
    assert_eq!(
        selected_kind_allowed(r"C:\Projects\bundle.zip", &archives, folder_shell, || {
            FILE_ATTRIBUTE_DIRECTORY.0
        }),
        None
    );
    assert_eq!(
        selected_kind_allowed(r"C:\Projects\bundle.zip", &folders, folder_shell, || {
            FILE_ATTRIBUTE_ARCHIVE.0
        }),
        None
    );
    assert_eq!(
        selected_kind_allowed(r"C:\Projects\bundle.zip", &folders, folder_shell, || {
            FILE_ATTRIBUTE_DIRECTORY.0
        }),
        Some(SelectedKind::Folder)
    );
    assert_eq!(
        selected_kind_allowed(r"C:\Projects\bundle.zip", &both, folder_shell, || {
            FILE_ATTRIBUTE_ARCHIVE.0
        }),
        Some(SelectedKind::File)
    );
    assert_eq!(
        selected_kind_allowed(r"C:\Projects\bundle.zip", &both, folder_shell, || {
            FILE_ATTRIBUTE_DIRECTORY.0
        }),
        Some(SelectedKind::Folder)
    );
    assert_eq!(
        selected_kind_allowed(r"C:\Projects\notes.txt", &folders, folder_shell, || {
            FILE_ATTRIBUTE_ARCHIVE.0
        }),
        None
    );
}

#[test]
fn folder_path_validation_rejects_unc_and_shortcuts() {
    for path in [
        r"\\server\share\Projects",
        r"C:\Projects\folder.lnk",
        r"C:\Projects\folder.url",
        r"C:\Projects\folder.pif",
    ] {
        assert!(local_file_drive(path).is_none() || shortcut(path), "{path}");
    }
    assert_eq!(local_file_drive(r"C:\Projects\Arem Studio"), Some('C'));
    assert_eq!(local_file_drive(r"\\server\share\Projects"), None);
    assert!(shortcut(r"C:\Projects\folder.LNK"));
    assert!(!shortcut(r"C:\Projects\Arem Studio"));
}

#[test]
fn multi_selection_paths_and_targets_fail_closed() {
    assert_eq!(multi_path_drive(r"C:\demo\a.txt"), Some('C'));
    assert_eq!(multi_path_drive(r"C:\demo\Projects"), Some('C'));
    for path in [
        r"\\server\share\a.txt",
        r"C:\",
        r"C:\demo\",
        r"C:\demo\..\a.txt",
        r"C:\demo\link.lnk",
        r"C:\demo\link.url",
        r"C:\demo\link.pif",
        r"C:relative.txt",
        "",
    ] {
        assert_eq!(multi_path_drive(path), None, "{path}");
    }

    let files = vec![
        SelectedItem {
            path: r"C:\demo\a.txt".into(),
            kind: SelectedKind::File,
            display_name: None,
        },
        SelectedItem {
            path: r"C:\demo\b.md".into(),
            kind: SelectedKind::File,
            display_name: None,
        },
    ];
    assert_eq!(
        multi_selection_targets(&files),
        [TargetKind::File, TargetKind::Multiple]
    );
    let folders = vec![
        SelectedItem {
            path: r"C:\demo\One".into(),
            kind: SelectedKind::Folder,
            display_name: None,
        },
        SelectedItem {
            path: r"C:\demo\Two".into(),
            kind: SelectedKind::Folder,
            display_name: None,
        },
    ];
    assert_eq!(
        multi_selection_targets(&folders),
        [TargetKind::Directory, TargetKind::Multiple]
    );
    let mut mixed = files.clone();
    mixed.push(folders[0].clone());
    assert_eq!(
        multi_selection_targets(&mixed),
        [
            TargetKind::File,
            TargetKind::Directory,
            TargetKind::Multiple
        ]
    );
    assert!(matches_any_selected_name(&wide("b.md"), &files));
    assert!(matches_any_selected_name(&wide("A"), &files));
    assert!(!matches_any_selected_name(&wide("other.txt"), &files));
    assert!(!matches_any_selected_name(&[], &files));
}

#[test]
fn multi_selection_requires_verified_regular_file_or_folder_attributes() {
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

    let file_flags = SFGAO_FILESYSTEM.0;
    let folder_flags = SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0;
    assert_eq!(
        multi_selected_kind(file_flags, || FILE_ATTRIBUTE_ARCHIVE.0),
        Some(SelectedKind::File)
    );
    assert_eq!(
        multi_selected_kind(folder_flags, || FILE_ATTRIBUTE_DIRECTORY.0),
        Some(SelectedKind::Folder)
    );
    for shell in [
        SFGAO_FOLDER.0,
        SFGAO_FILESYSTEM.0 | SFGAO_LINK.0,
        SFGAO_LINK.0,
    ] {
        assert_eq!(
            multi_selected_kind(shell, || panic!("rejected shell flags must not query disk")),
            None
        );
    }
    for attributes in [
        INVALID_FILE_ATTRIBUTES,
        FILE_ATTRIBUTE_REPARSE_POINT.0,
        FILE_ATTRIBUTE_OFFLINE.0,
        FILE_ATTRIBUTE_DEVICE.0,
        FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0,
        FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_OFFLINE.0,
        FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_DEVICE.0,
    ] {
        assert_eq!(
            multi_selected_kind(file_flags, || attributes),
            None,
            "{attributes:#x}"
        );
        assert_eq!(
            multi_selected_kind(folder_flags, || attributes),
            None,
            "{attributes:#x}"
        );
    }
}

#[test]
fn ordinary_files_and_shell_rejections_skip_file_attribute_queries() {
    let behavior = BehaviorConfig {
        custom_first_extensions: vec![":archives".into()],
        ..BehaviorConfig::default()
    };
    assert!(selected_attributes_allowed(
        r"C:\demo\bundle.zip",
        &behavior,
        SFGAO_FILESYSTEM.0,
        || panic!("ordinary files must not query extra attributes"),
    ));
    assert!(!selected_attributes_allowed(
        r"C:\demo\bundle.zip",
        &behavior,
        SFGAO_FOLDER.0,
        || panic!("missing filesystem attribute must not query extra attributes"),
    ));
    assert!(!selected_attributes_allowed(
        r"C:\demo\bundle.zip",
        &behavior,
        SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0 | SFGAO_LINK.0,
        || panic!("links must not query extra attributes"),
    ));
}
