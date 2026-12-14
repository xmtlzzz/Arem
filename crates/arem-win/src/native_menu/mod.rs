//! Reusable Win32 native menu engine consuming `arem_core::MenuView` and `arem_core::ThemeConfig`.
//!
//! Architecture & design rationale: see `docs/native-menu-architecture.md`.

pub mod icons;
pub mod layout;
pub mod render;
pub mod session;
pub mod state;
pub mod theme;
pub mod window;

#[cfg(test)]
mod tests;

pub use icons::{
    DecodedRgba, IconCacheStats, NativeIconCache, SHARED_GLYPH_BYTES, SHARED_GLYPH_CAP,
    SHARED_ICON_CACHE_MAX_BYTES, SHARED_NATIVE_DECODED_BYTES, SHARED_NATIVE_DECODED_CAP,
    SHARED_PROGRAM_EXTRACTED_BYTES, SHARED_PROGRAM_EXTRACTED_CAP, SemanticGlyph, SharedIconCache,
    composite_rgba_icon, composite_rgba_icon_clipped, rasterize_glyph, shared_icon_cache,
};
pub use layout::{
    BREADCRUMB_HEIGHT, COLUMN_GAP, EDGE_SCROLL_STEP, EDGE_SCROLL_ZONE, LayoutSpec,
    NativeMenuLayout, Navigation, PANEL_PADDING, QUICK_ACTION_GAP, QUICK_ACTION_HEIGHT,
    QUICK_ACTION_MAX_PER_ROW, RectF, SEARCH_BAR_HEIGHT, SEPARATOR_HEIGHT, dpi_scale, edge_step,
    item_enabled, scale_px,
};
pub use render::{NativeMenuRenderer, OffscreenSurface};
pub use session::{
    BranchResolver, BranchSessionStats, DeliverOutcome, ExpandDispatch, FocusRestorer,
    NativeBranchFetch, NativeBranchSession, NativeDispatchGuard, NativePopupOutcome, ReadyNotifier,
    ResolvedBranchUpdate, Win32FocusRestorer, finalize_popup_outcome, restore_menu_origin,
};
pub use state::{
    ActiveSelection, DeferredExpandRequest, FilteredRow, HitTarget, HoverMoveOutcome, MenuKey,
    NativeMenuState, StateOutcome, SubmenuLevel,
};
pub use theme::{Color, NativeMenuPalette, is_system_high_contrast};
pub use window::{
    NativePaletteOverrides, NativePopupCancelHandle, NativePopupOptions, NativePopupWindow,
    NativeRendererFallbackReason, NativeRendererSupport, NoopFocusRestorer, OffscreenSmokeReport,
    WM_APP_BRANCH_READY, enable_per_monitor_dpi_v2, is_screen_reader_active,
    native_renderer_support, native_renderer_support_with, run_offscreen_smoke,
    shutdown_warm_popup_host,
};
