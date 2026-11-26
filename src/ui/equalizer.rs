//! The equalizer panel (Settings): presets and ten vertical band sliders.
//! Changes are heard while dragging (`Player::set_equalizer`, applied in the
//! audio callback) and saved when the drag ends.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ElementId, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Styled, canvas, div,
    prelude::*, px,
};

use crate::audio::eq::{BANDS, MAX_DB, PRESETS};
use crate::state;
use crate::theme::Theme;

/// Drag state of one vertical band slider.
#[derive(Clone, Default)]
pub struct BandState {
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Some(dB) while dragging
    drag: Rc<Cell<Option<f32>>>,
}

impl BandState {
    fn db_at(&self, y: Pixels) -> f32 {
        match self.bounds.get() {
            Some(b) if b.size.height > px(0.) => {
                let f = 1. - ((y - b.origin.y) / b.size.height).clamp(0., 1.);
                // whole dB steps feel right for a graphic EQ
                ((f * 2. - 1.) * MAX_DB).round()
            }
            _ => 0.,
        }
    }
}

fn band_label(f: f32) -> String {
    if f >= 1000. { format!("{}k", (f / 1000.) as u32) } else { format!("{}", f as u32) }
}

fn apply(gains: [f32; 10], save: bool, cx: &mut App) {
    state::player(cx).update(cx, |p, cx| p.set_equalizer(true, gains, save, cx));
    cx.refresh_windows();
}

/// One band: dB readout, a vertical track filled from the 0 dB line, frequency.
fn band(i: usize, db: f32, st: &BandState, gains: [f32; 10], on: bool, t: &Theme) -> AnyElement {
    const H: f32 = 132.;
    let shown = st.drag.get().unwrap_or(db);
    let frac = (shown / MAX_DB + 1.) / 2.; // 0 bottom … 1 top
    let fill = if on { t.accent } else { t.text_3 };
    let (s_down, s_paint) = (st.clone(), st.clone());
    let zero_y = H / 2.;
    let knob_y = H * (1. - frac);
    let (top, height) = if knob_y < zero_y { (knob_y, zero_y - knob_y) } else { (zero_y, knob_y - zero_y) };
    div()
        .flex_1()
        .min_w(px(26.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if shown.abs() > 0.05 { t.text } else { t.text_3 })
                .child(if shown > 0.05 { format!("+{shown:.0}") } else { format!("{shown:.0}") }),
        )
        .child(
            div()
                .id(ElementId::Name(format!("eq-band-{i}").into()))
                .group("eq-band")
                .relative()
                .w(px(24.))
                .h(px(H))
                .flex()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    let d = s_down.db_at(ev.position.y);
                    s_down.drag.set(Some(d));
                    let mut g = gains;
                    g[i] = d;
                    apply(g, false, cx);
                    window.refresh();
                    cx.stop_propagation();
                })
                // double-click puts the band back at 0 dB
                .on_click(move |ev, _, cx| {
                    if ev.click_count() >= 2 {
                        let mut g = gains;
                        g[i] = 0.;
                        apply(g, true, cx);
                    }
                })
                .child(div().absolute().top_0().w(px(4.)).h_full().rounded_full().bg(t.track))
                // the 0 dB line
                .child(div().absolute().top(px(zero_y - 0.5)).w(px(12.)).h(px(1.)).bg(t.text_3.opacity(0.6)))
                .child(div().absolute().top(px(top)).w(px(4.)).h(px(height)).rounded_full().bg(fill))
                .child(
                    div()
                        .absolute()
                        .top(px(knob_y - 7.))
                        .size(px(14.))
                        .rounded_full()
                        .bg(if on { t.text } else { t.text_2 })
                        .border_2()
                        .border_color(fill),
                )
                .child(
                    canvas(
                        {
                            let s = s_paint.clone();
                            move |b, _, _| s.bounds.set(Some(b))
                        },
                        move |_, _, window, _| {
                            // follow the pointer anywhere while dragging
                            let s = s_paint.clone();
                            window.on_mouse_event(move |ev: &MouseMoveEvent, _, window, cx| {
                                if s.drag.get().is_some() {
                                    let d = s.db_at(ev.position.y);
                                    if s.drag.get() != Some(d) {
                                        s.drag.set(Some(d));
                                        let mut g = gains;
                                        g[i] = d;
                                        apply(g, false, cx);
                                    }
                                    window.refresh();
                                }
                            });
                            let s = s_paint.clone();
                            window.on_mouse_event(move |ev: &MouseUpEvent, _, window, cx| {
                                if s.drag.get().is_some() {
                                    let d = s.db_at(ev.position.y);
                                    s.drag.set(None);
                                    let mut g = gains;
                                    g[i] = d;
                                    apply(g, true, cx);
                                    window.refresh();
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                ),
        )
        .child(div().text_size(px(11.5)).text_color(t.text_2).child(band_label(BANDS[i])))
        .into_any_element()
}

/// Presets plus the ten bands. `bands` keeps the drag state between frames.
pub fn panel(bands: &[BandState; 10], t: &Theme, cx: &App) -> AnyElement {
    let s = &state::player(cx).read(cx).settings;
    let (on, gains) = (s.eq_enabled, s.eq_gains);
    let current = PRESETS.iter().position(|(_, g)| g.iter().zip(gains.iter()).all(|(a, b)| (a - b).abs() < 0.05));
    let hover = t.hover;
    div()
        .px(px(14.))
        .pb(px(14.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(div().flex().flex_wrap().gap(px(6.)).children(PRESETS.iter().enumerate().map(|(k, (name, g))| {
            let sel = current == Some(k);
            let g = *g;
            div()
                .id(("eq-preset", k))
                .px(px(12.))
                .h(px(30.))
                .flex()
                .items_center()
                .rounded_full()
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .border_1()
                .border_color(if sel { gpui::transparent_black() } else { t.border })
                .when(sel, |d| d.bg(t.secondary_hover).text_color(t.text))
                .when(!sel, |d| d.text_color(t.text_2).hover(move |s| s.bg(hover)))
                .on_click(move |_, _, cx| apply(g, true, cx))
                .child(name.to_string())
        })))
        .child(
            div()
                .flex()
                .gap(px(4.))
                .max_w(px(620.))
                .when(!on, |d| d.opacity(0.55))
                .children((0..10).map(|i| band(i, gains[i], &bands[i], gains, on, t))),
        )
        .into_any_element()
}
