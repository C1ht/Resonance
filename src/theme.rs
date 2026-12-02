//! Design tokens, mirroring the CSS variables of the original app. Defined in
//! OKLCH (see `color`), borders and washes are alpha so they sit on any
//! surface. In dark mode depth comes from lighter surfaces (shadows barely
//! show on near-black): bg < panel < panel_2 < elev < menu_bg (overlays).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, Global, Hsla};

use crate::color::{oklch, oklcha};
use crate::config::ThemePref;

#[derive(Clone, Copy, Debug)]
#[allow(dead_code)] // full token set, mirroring the CSS variables
pub struct Theme {
    pub dark: bool,
    pub bg: Hsla,
    pub panel: Hsla,
    pub panel_2: Hsla,
    /// hairline border, alpha
    pub border: Hsla,
    /// border of raised surfaces (menus, popovers, dialogs), alpha; a touch
    /// brighter in dark mode so they read as lifted
    pub border_hi: Hsla,
    pub elev: Hsla,
    pub hover: Hsla,
    pub active: Hsla,
    pub line: Hsla,
    pub text: Hsla,
    pub text_2: Hsla,
    pub text_3: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub primary_bg: Hsla,
    pub primary_fg: Hsla,
    pub secondary_bg: Hsla,
    pub secondary_hover: Hsla,
    pub track: Hsla,
    pub fill: Hsla,
    /// overlays: menus, popovers, dialogs
    pub menu_bg: Hsla,
    pub input_bg: Hsla,
    pub shadow: Hsla,
}

impl Global for Theme {}

impl Theme {
    pub fn dark() -> Self {
        let white = |a: f32| oklcha(1., 0., 0., a);
        Self {
            dark: true,
            bg: oklch(0.159, 0., 0.),
            panel: oklch(0.205, 0., 0.),
            panel_2: oklch(0.235, 0., 0.),
            border: white(0.065),
            border_hi: white(0.1),
            elev: oklch(0.258, 0., 0.),
            hover: white(0.045),
            active: white(0.085),
            line: white(0.075),
            text: oklch(0.967, 0.001, 106.),
            text_2: oklch(0.715, 0.003, 106.),
            text_3: oklch(0.534, 0.003, 106.),
            accent: oklch(0.707, 0.186, 32.6),
            accent_soft: oklcha(0.707, 0.186, 32.6, 0.14),
            primary_bg: oklch(1., 0., 0.),
            primary_fg: oklch(0.182, 0., 0.),
            secondary_bg: white(0.1),
            secondary_hover: white(0.15),
            track: white(0.14),
            fill: oklch(0.93, 0.003, 106.),
            // lifted surfaces are lighter, not just shadowed
            menu_bg: oklch(0.292, 0., 0.),
            input_bg: white(0.06),
            shadow: oklcha(0., 0., 0., 0.55),
        }
    }

    pub fn light() -> Self {
        let black = |a: f32| oklcha(0., 0., 0., a);
        Self {
            dark: false,
            bg: oklch(0.973, 0.004, 91.4),
            panel: oklch(0.949, 0.004, 91.4),
            panel_2: oklch(0.931, 0.004, 91.4),
            border: black(0.06),
            border_hi: black(0.08),
            elev: oklch(1., 0., 0.),
            hover: black(0.035),
            active: black(0.065),
            line: black(0.08),
            text: oklch(0.205, 0., 0.),
            text_2: oklch(0.524, 0.005, 91.5),
            text_3: oklch(0.686, 0.006, 95.),
            accent: oklch(0.578, 0.193, 33.2),
            accent_soft: oklcha(0.578, 0.193, 33.2, 0.1),
            primary_bg: oklch(0.205, 0., 0.),
            primary_fg: oklch(1., 0., 0.),
            secondary_bg: black(0.065),
            secondary_hover: black(0.1),
            track: black(0.1),
            fill: oklch(0.348, 0.002, 106.),
            menu_bg: oklch(1., 0., 0.),
            input_bg: black(0.05),
            shadow: oklcha(0.216, 0.02, 84.3, 0.16),
        }
    }

    pub fn for_pref(pref: ThemePref, cx: &App) -> Self {
        let dark = match pref {
            ThemePref::Dark => true,
            ThemePref::Light => false,
            ThemePref::System => system_dark(cx),
        };
        if dark { Self::dark() } else { Self::light() }
    }

    /// Re-reads the preference and applies it (also when the desktop switches, for System).
    pub fn apply(cx: &mut App) {
        let pref = crate::config::load::<crate::config::Settings>("settings.json").theme;
        let t = Self::for_pref(pref, cx);
        cx.set_global(t);
        cx.refresh_windows();
    }
}

/// Whether the desktop asks for dark mode (on Linux GPUI reads the
/// xdg-desktop-portal `color-scheme` setting and follows its changes).
/// Until GPUI's first report arrives, the value read at startup (see `portal`) stands in.
pub fn system_dark(cx: &App) -> bool {
    if SYNCED.load(Ordering::Relaxed) {
        return is_dark(cx.window_appearance()); // live, also while no window is open
    }
    match SYSTEM_DARK.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => is_dark(cx.window_appearance()),
    }
}

/// 0 unknown, 1 dark, 2 light.
static SYSTEM_DARK: AtomicU8 = AtomicU8::new(0);
/// GPUI's reports can be trusted (it has heard from the portal).
static SYNCED: AtomicBool = AtomicBool::new(false);
static STARTED: OnceLock<Instant> = OnceLock::new();

/// The value read from the portal at startup.
pub fn set_system_dark(dark: bool) {
    STARTED.get_or_init(Instant::now);
    SYSTEM_DARK.store(if dark { 1 } else { 2 }, Ordering::Relaxed);
}

/// A light/dark report from GPUI; false if it should be ignored. Before GPUI
/// hears from the portal it reports its default (light), so reports only count
/// once one agrees with the startup read (or after a few seconds, in case the
/// desktop switched in between).
pub fn system_report(dark: bool) -> bool {
    let known = SYSTEM_DARK.load(Ordering::Relaxed);
    let agrees = known == 0 || (known == 1) == dark;
    let late = STARTED.get().is_none_or(|t| t.elapsed() > Duration::from_secs(3));
    if !SYNCED.load(Ordering::Relaxed) && !agrees && !late {
        return false;
    }
    SYNCED.store(true, Ordering::Relaxed);
    SYSTEM_DARK.store(if dark { 1 } else { 2 }, Ordering::Relaxed);
    true
}

pub fn is_dark(a: gpui::WindowAppearance) -> bool {
    matches!(a, gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
}

/// The current theme.
pub fn theme(cx: &App) -> Theme {
    *cx.global::<Theme>()
}
