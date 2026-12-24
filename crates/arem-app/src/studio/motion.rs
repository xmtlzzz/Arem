//! Small, reusable motion primitives shared by Studio surfaces.
//!
//! Everything here is built on GPUI's stateful motion elements or on
//! `gpui_base::spring`, so animations keep velocity across retargets, stop
//! requesting frames once settled, and collapse to their end state when
//! `cx.reduce_motion()` is enabled.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::animation::{Lerp, ease_out_cubic};
use gpui_kit::base::spring;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

/// Default entrance duration for tab / sub-tab content swaps.
pub(super) const ENTER_DURATION: Duration = Duration::from_millis(150);
/// Default hover tint fade duration.
pub(super) const HOVER_DURATION: Duration = Duration::from_millis(120);
/// Selection text-color fade duration.
pub(super) const SELECTION_FADE_DURATION: Duration = Duration::from_millis(180);
/// Default distance a switching surface travels into place.
pub(super) const ENTER_DISTANCE: Pixels = px(5.0);
/// Default starting opacity for content entrances.
pub(super) const ENTER_OPACITY_FROM: f32 = 0.72;

// ── Spring-sliding selection pill ───────────────────────────────────────────

/// One measured placement relative to the sliding track's container.
#[derive(Clone, Copy, PartialEq, Default)]
pub(super) struct PillPlacement {
    pub left: Pixels,
    pub top: Pixels,
    pub width: Pixels,
    pub height: Pixels,
}

impl PillPlacement {
    fn is_visible(self) -> bool {
        self.width > px(0.0) && self.height > px(0.0)
    }
}

/// Bounds captured during prepaint for a container and its selectable items.
pub(super) struct SlideTrack {
    pub container: Bounds<Pixels>,
    pub items: Vec<Bounds<Pixels>>,
    /// The placement the last render used, compared during prepaint so a
    /// measured (or re-measured) item schedules one follow-up render.
    placed: Option<PillPlacement>,
}

impl SlideTrack {
    pub(super) fn new(count: usize) -> Self {
        Self {
            container: Bounds::default(),
            items: vec![Bounds::default(); count],
            placed: None,
        }
    }

    pub(super) fn resize(&mut self, count: usize) {
        self.items.resize(count, Bounds::default());
    }

    fn placement(&self, index: usize) -> Option<PillPlacement> {
        if self.container.size.width <= px(0.0) || self.container.size.height <= px(0.0) {
            return None;
        }
        let item = *self.items.get(index)?;
        if item.size.width <= px(0.0) || item.size.height <= px(0.0) {
            return None;
        }
        Some(PillPlacement {
            left: item.left() - self.container.left(),
            top: item.top() - self.container.top(),
            width: item.size.width,
            height: item.size.height,
        })
    }
}

/// Keyed state holding a [`SlideTrack`] for one pill bar.
pub(super) fn slide_track(
    key: impl Into<SharedString>,
    count: usize,
    window: &mut Window,
    cx: &mut App,
) -> Rc<RefCell<SlideTrack>> {
    let base: SharedString = key.into();
    let state = window.use_keyed_state(ElementId::NamedInteger(base, 0), cx, |_, _| {
        Rc::new(RefCell::new(SlideTrack::new(count)))
    });
    let track = state.read(cx).clone();
    if track.borrow().items.len() != count {
        track.borrow_mut().resize(count);
    }
    track
}

/// `on_prepaint` callback capturing the sliding track's container bounds.
pub(super) fn capture_container(
    track: Rc<RefCell<SlideTrack>>,
) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static {
    move |bounds, _, _| {
        track.borrow_mut().container = bounds;
    }
}

/// `on_prepaint` callback capturing one item's bounds. When the selected item
/// is measured somewhere other than where the last render placed the pill, ask
/// for one follow-up frame so the pill lands on the fresh geometry.
pub(super) fn capture_item(
    track: Rc<RefCell<SlideTrack>>,
    index: usize,
    selected: bool,
    view: EntityId,
) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static {
    move |bounds, window, _| {
        let mut track = track.borrow_mut();
        if let Some(slot) = track.items.get_mut(index) {
            *slot = bounds;
        }
        if selected
            && let Some(target) = track.placement(index)
            && track.placed != Some(target)
        {
            window.on_next_frame(move |_, cx| cx.notify(view));
        }
    }
}

/// The spring-resolved geometry of the active pill plus its selection epoch.
#[derive(Clone, Copy)]
pub(super) struct SlidingPill {
    pub left: Pixels,
    pub top: Pixels,
    pub width: Pixels,
    pub height: Pixels,
    /// Increments whenever the selected item changes. Zero on first placement.
    pub epoch: u64,
}

/// Resolves the active pill's spring state for `selected`.
///
/// Returns `None` until prepaint has measured the track and the selected item;
/// callers paint their fallback active style during that first frame.
pub(super) fn sliding_pill(
    key: impl Into<SharedString>,
    selected: usize,
    track: &Rc<RefCell<SlideTrack>>,
    window: &mut Window,
    cx: &mut App,
) -> Option<SlidingPill> {
    let base: SharedString = key.into();

    let prev = window.use_keyed_state(ElementId::NamedInteger(base.clone(), 1), cx, |_, _| {
        selected
    });
    let anim = window.use_keyed_state(ElementId::NamedInteger(base.clone(), 2), cx, |_, _| {
        (PillPlacement::default(), 0u64)
    });
    let initialized =
        window.use_keyed_state(ElementId::NamedInteger(base.clone(), 3), cx, |_, _| false);

    // The first frame has no measured bounds yet. Ask for exactly one more
    // frame so prepaint can capture them, mirroring `TabBar`'s indicator.
    if !*initialized.read(cx) {
        initialized.update(cx, |initialized, _| *initialized = true);
        let view = window.current_view();
        window.on_next_frame(move |_, cx| cx.notify(view));
    }

    let prev_ix = *prev.read(cx);
    let target = { track.borrow().placement(selected) };

    let Some(target) = target else {
        // Keep the remembered selection in sync while unmeasured so the first
        // measured frame places the pill immediately without a slide.
        if prev_ix != selected {
            prev.update(cx, |prev, _| *prev = selected);
        }
        return None;
    };

    if prev_ix != selected {
        let epoch = {
            let (_, epoch) = *anim.read(cx);
            let had_previous = track.borrow().items.get(prev_ix).is_some();
            if had_previous { epoch + 1 } else { epoch }
        };
        anim.update(cx, |anim, _| *anim = (target, epoch));
        prev.update(cx, |prev, _| *prev = selected);
    } else {
        let (current_target, _) = *anim.read(cx);
        if current_target != target {
            anim.update(cx, |anim, _| anim.0 = target);
        }
    }

    let (target, epoch) = *anim.read(cx);
    track.borrow_mut().placed = Some(target);
    if !target.is_visible() {
        return None;
    }

    let policy = cx.theme().motion_tokens().spring_move;
    let left = spring((base.clone(), "pill-left"), target.left, policy, window, cx);
    let top = spring((base.clone(), "pill-top"), target.top, policy, window, cx);
    let width = spring(
        (base.clone(), "pill-width"),
        target.width,
        policy,
        window,
        cx,
    );
    let height = spring(
        (base.clone(), "pill-height"),
        target.height,
        policy,
        window,
        cx,
    );

    Some(SlidingPill {
        left,
        top,
        width,
        height,
        epoch,
    })
}

// ── Hover tracking ──────────────────────────────────────────────────────────

/// Tracks which item in a small set the pointer is over.
///
/// Hover fades are mounted only while an item is hovered, so they replay every
/// time the pointer enters and cost nothing while idle.
pub(super) struct HoverTracker {
    state: Entity<Option<usize>>,
}

impl HoverTracker {
    pub(super) fn new(key: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Self {
        let base: SharedString = key.into();
        let state =
            window.use_keyed_state(ElementId::NamedInteger(base, 0), cx, |_, _| None::<usize>);
        Self { state }
    }

    /// Binds this index to an element's `on_hover` listener.
    pub(super) fn bind(&self, index: usize) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let state = self.state.clone();
        move |hovered, _, cx| {
            let hovered = *hovered;
            state.update(cx, |state, cx| {
                if hovered {
                    if *state != Some(index) {
                        *state = Some(index);
                        cx.notify();
                    }
                } else if *state == Some(index) {
                    *state = None;
                    cx.notify();
                }
            });
        }
    }

    /// The item index the pointer is over in the current frame.
    pub(super) fn hovered(&self, cx: &App) -> Option<usize> {
        *self.state.read(cx)
    }
}

/// An absolutely positioned rounded tint that fades in while mounted.
pub(super) fn hover_layer(key: impl Into<SharedString>, color: Hsla, radius: Pixels) -> AnyElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(radius)
        .with_animation(
            ElementId::NamedInteger(key.into(), 0),
            Animation::new(HOVER_DURATION).with_easing(ease_out_cubic),
            move |layer, delta| layer.bg(color.opacity(delta)),
        )
        .into_any_element()
}

/// Fades text color from `from` to `to`, replaying each time it mounts.
pub(super) fn hover_text_color<E>(
    element: E,
    key: impl Into<SharedString>,
    from: Hsla,
    to: Hsla,
) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    element
        .text_color(to)
        .with_animation(
            ElementId::NamedInteger(key.into(), 0),
            Animation::new(HOVER_DURATION).with_easing(ease_out_cubic),
            move |element, delta| element.text_color(Lerp::lerp(&from, &to, delta)),
        )
        .into_any_element()
}

// ── Text color & entrance transitions ───────────────────────────────────────

/// Fades text color from `from` to `to`, restarting when `epoch` changes.
///
/// The element's resting color is set to `to`, so `epoch == 0` renders static.
pub(super) fn animated_text_color<E>(
    element: E,
    key: impl Into<SharedString>,
    epoch: u64,
    from: Hsla,
    to: Hsla,
) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    let element = element.text_color(to);
    if epoch == 0 {
        return element.into_any_element();
    }
    element
        .with_animation(
            ElementId::NamedInteger(key.into(), epoch),
            Animation::new(SELECTION_FADE_DURATION).with_easing(ease_out_cubic),
            move |element, delta| element.text_color(Lerp::lerp(&from, &to, delta)),
        )
        .into_any_element()
}

/// Direction an entering surface travels from.
#[allow(dead_code)] // horizontal directions are kept for onboarding's reuse.
#[derive(Clone, Copy)]
pub(super) enum EnterFrom {
    Top,
    Bottom,
    Left,
    Right,
}

impl EnterFrom {
    fn point(self, distance: Pixels) -> Point<Pixels> {
        match self {
            Self::Top => point(px(0.0), -distance),
            Self::Bottom => point(px(0.0), distance),
            Self::Left => point(-distance, px(0.0)),
            Self::Right => point(distance, px(0.0)),
        }
    }
}

/// Fades and slides a surface in from `offset`, keyed by `epoch`.
///
/// `epoch == 0` renders the element untouched (no entrance on initial mount).
/// `with_animation` automatically collapses to the end state under reduced
/// motion.
pub(super) fn enter_slide_fade<E>(
    element: E,
    key: impl Into<SharedString>,
    epoch: u64,
    offset: Point<Pixels>,
    opacity_from: f32,
) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    if epoch == 0 {
        return element.into_any_element();
    }
    let opacity_from = opacity_from.clamp(0.0, 1.0);
    let key: SharedString = key.into();
    element
        .relative()
        .with_animation(
            ElementId::NamedInteger(key, epoch),
            Animation::new(ENTER_DURATION).with_easing(ease_out_cubic),
            move |element, delta| {
                let x = Lerp::lerp(&offset.x, &px(0.0), delta);
                let y = Lerp::lerp(&offset.y, &px(0.0), delta);
                let opacity = Lerp::lerp(&opacity_from, &1.0_f32, delta);
                element.opacity(opacity).top(y).left(x)
            },
        )
        .into_any_element()
}

/// Tracks a keyed state value and increments an epoch counter whenever it changes.
///
/// Returns `0` on the initial mount so callers can skip entrance animations on first draw.
pub(super) fn change_epoch<K: Copy + PartialEq + 'static>(
    key: impl Into<SharedString>,
    value: K,
    window: &mut Window,
    cx: &mut App,
) -> u64 {
    let key: SharedString = key.into();
    let state = window.use_keyed_state(key, cx, move |_, _| (value, 0u64));
    let (stored, epoch) = *state.read(cx);
    if stored != value {
        let next = epoch.wrapping_add(1);
        state.update(cx, |state, _| {
            state.0 = value;
            state.1 = next;
        });
        next
    } else {
        epoch
    }
}

/// Standard subtle content entrance (~5px slide, 0.72 → 1.0 opacity).
pub(super) fn enter_on_epoch<E>(
    element: E,
    key: impl Into<SharedString>,
    epoch: u64,
    from: EnterFrom,
) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    enter_slide_fade(
        element,
        key,
        epoch,
        from.point(ENTER_DISTANCE),
        ENTER_OPACITY_FROM,
    )
}

/// Animates a surface in whenever the keyed element mounts (e.g. a disclosure
/// body that leaves the tree while closed).
pub(super) fn enter_appear<E>(
    element: E,
    key: impl Into<SharedString>,
    from: EnterFrom,
) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    enter_on_epoch(element, key, 1, from)
}
