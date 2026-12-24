//! Reusable Win32 native menu engine consuming `arem_core::MenuView` and `arem_core::ThemeConfig`.
//!
//! Architecture & design rationale: see `docs/native-menu-architecture.md`.

pub mod icon_pack;
pub mod icons;
pub mod layout;
pub mod render;
pub mod session;
pub mod state;
pub mod theme;
pub mod window;

#[cfg(test)]
mod tests;

pub use icon_pack::{
    DEFAULT_NATIVE_ICON_SIZE, ICON_PACK_SVG_SIZE, MAX_ICON_PACK_BYTES,
    MAX_ICON_PACK_DIRECTORY_ENTRIES, MAX_ICON_PACK_FILE_BYTES, MAX_ICON_PACK_ICO_FRAMES,
    MAX_ICON_PACK_KEYS, MAX_ICON_PACK_NAME_BYTES, MAX_ICON_PACK_PNG_DIMENSION,
    MAX_NATIVE_ICON_SIZE, MIN_NATIVE_ICON_SIZE, NativeIconPack, NativeIconPackImages,
    default_icon_pack_root, load_native_icon_pack, load_native_icon_pack_in, valid_icon_pack_name,
};
pub use icons::{
    CUSTOM_ICON_FILE_MAX_BYTES, DecodedRgba, IconCacheStats, MAX_DECODED_ICON_DIMENSION,
    NativeIconCache, ResolvedIconSource, SHARED_GLYPH_BYTES, SHARED_GLYPH_CAP,
    SHARED_ICON_CACHE_MAX_BYTES, SHARED_ICON_PACK_BYTES, SHARED_ICON_PACK_CAP,
    SHARED_NATIVE_DECODED_BYTES, SHARED_NATIVE_DECODED_CAP, SHARED_PROGRAM_EXTRACTED_BYTES,
    SHARED_PROGRAM_EXTRACTED_CAP, SemanticGlyph, SharedIconCache, classify_native_icon_resolution,
    composite_rgba_icon, composite_rgba_icon_clipped, custom_icon_file_is_usable, rasterize_glyph,
    shared_icon_cache,
};
pub use layout::{
    BREADCRUMB_HEIGHT, COLUMN_GAP, EDGE_SCROLL_STEP, EDGE_SCROLL_ZONE, LayoutSpec,
    NativeMenuLayout, Navigation, PANEL_PADDING, QUICK_ACTION_GAP, QUICK_ACTION_HEIGHT,
    QUICK_ACTION_MAX_PER_ROW, RectF, SEARCH_BAR_HEIGHT, SEPARATOR_HEIGHT, breadcrumb_height,
    breadcrumb_total_height, breadcrumb_total_height_for_font, dpi_scale, edge_step, item_enabled,
    scale_px, search_bar_height, search_bar_total_height, search_bar_total_height_for_font,
};
pub use render::{
    NativeMenuRenderer, OffscreenSurface, SystemMenuFontInfo, logical_font_size_from_lf_height,
    system_menu_font_info,
};
pub use session::{
    BranchResolver, BranchSessionStats, DeliverOutcome, ExpandDispatch, FocusRestorer,
    NativeBranchFetch, NativeBranchSession, NativeDispatchGuard, NativePopupOutcome, ReadyNotifier,
    ResolvedBranchUpdate, Win32FocusRestorer, finalize_popup_outcome, restore_menu_origin,
};
pub use state::{
    ActiveSelection, DeferredExpandRequest, FilteredRow, HitTarget, HoverMoveOutcome, MenuKey,
    NativeMenuState, NativeMenuText, StateOutcome, SubmenuLevel,
};
pub use theme::{
    Color, DEFAULT_ROW_GAP, HIGH_CONTRAST_MIN_ITEM_HEIGHT, HIGH_CONTRAST_MIN_ROW_GAP, MAX_ROW_GAP,
    MIN_ROW_GAP, NativeMenuPalette, NativePaletteOverrides, is_system_high_contrast,
};
pub use window::{
    HOVER_EXPAND_DELAY_MS, MAX_HOVER_EXPAND_DELAY_MS, MIN_HOVER_EXPAND_DELAY_MS,
    NativePopupCancelHandle, NativePopupOptions, NativePopupWindow, NativeRendererFallbackReason,
    NativeRendererSupport, NoopFocusRestorer, OffscreenSmokeReport, WM_APP_BRANCH_READY,
    clamp_hover_expand_delay, enable_per_monitor_dpi_v2, is_screen_reader_active,
    native_renderer_support, native_renderer_support_with, prewarm_popup_host,
    prewarm_popup_host_for_locale, prewarm_popup_host_with_theme, run_offscreen_smoke,
    shutdown_warm_popup_host,
};
