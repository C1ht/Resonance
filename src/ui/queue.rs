//! The "Up next" panel.

use gpui::{AppContext as _, Context, ElementId, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::player::PlayerEvent;
use crate::state;
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, cover, icon, scroll_page};
use crate::ui::pages::{GridGeometry, virtual_grid};

#[derive(Clone)]
struct QueueDrag {
    ix: usize,
    title: String,
}

struct QueueDragPreview(String);

impl Render for QueueDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px(px(14.))
            .py(px(8.))
            .rounded(px(9.))
            .bg(t.menu_bg)
            .border_1()
            .border_color(t.border_hi)
            .shadow_lg()
            .text_size(px(14.))
            .child(self.0.clone())
    }
}

/// Docked queue width: a bit wider on big screens.
pub fn queue_width(window_w: f32) -> f32 {
    if window_w >= 2200. { 340. } else { 292. }
}

pub struct QueuePanel {
    scroll: SmoothScroll,
    geo: GridGeometry,
    /// Inside Now Playing: no panel chrome, fills its parent.
    embedded: bool,
}

impl QueuePanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        Self { scroll: SmoothScroll::new(), geo: GridGeometry::default(), embedded: false }
    }

    pub fn embedded(cx: &mut Context<Self>) -> Self {
        Self { embedded: true, ..Self::new(cx) }
    }
}

impl Render for QueuePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let player = state::player(cx);
        let p = player.read(cx);
        let queue = p.queue.clone();
        let cur = p.index;
        let source = p.source.clone();
        let has_upcoming = cur.is_some_and(|c| c + 1 < queue.len());
        let queue_empty = queue.is_empty();

        let list = if queue.is_empty() {
            div().pt(px(40.)).text_center().text_color(t.text_3).text_size(px(14.)).child("The queue is empty").into_any_element()
        } else {
            virtual_grid(queue.len(), 1, 58., &self.scroll, &self.geo, |i| {
                let s = &queue[i];
                let is_cur = Some(i) == cur;
                let past = cur.is_some_and(|c| i < c);
                let hover = t.hover;
                div()
                    .id(ElementId::Name(format!("q-{i}").into()))
                    .group("qrow")
                    .flex_1()
                    .h(px(54.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(14.))
                    .rounded(px(12.))
                    .cursor_pointer()
                    .when(is_cur, |d| d.bg(t.active))
                    .when(past, |d| d.opacity(0.5))
                    .hover(move |s| s.bg(hover))
                    .on_mouse_down(gpui::MouseButton::Right, {
                        let s = s.clone();
                        move |ev, _, cx| {
                            let items = crate::ui::menu::queue_items(i, &s, cx);
                            state::open_menu(ev.position, items, cx);
                        }
                    })
                    .on_click(move |ev, _, cx| {
                        if ev.click_count() >= 2 || !is_cur {
                            state::player(cx).update(cx, |p, cx| p.jump(i, cx));
                        }
                    })
                    .on_drag(QueueDrag { ix: i, title: s.title.clone() }, |d, _, _, cx| cx.new(|_| QueueDragPreview(d.title.clone())))
                    .drag_over::<QueueDrag>({
                        let accent = t.accent;
                        move |st, _, _, _| st.border_t_2().border_color(accent)
                    })
                    .on_drop(move |d: &QueueDrag, _, cx| state::player(cx).update(cx, |p, cx| p.move_item(d.ix, i, cx)))
                    .child(div().size(px(40.)).flex_none().rounded(px(5.)).overflow_hidden().child(cover(s.cover_art.as_deref(), 80, 5., cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(crate::ui::kit::title_link(
                                format!("q-ti-{i}"),
                                s.album_id.as_deref(),
                                div()
                                    .text_size(px(14.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if is_cur { t.accent } else { t.text })
                                    .truncate()
                                    .child(s.title.clone()),
                            ))
                            .child(crate::ui::kit::artist_links(&format!("q-ar-{i}"), s, 12.5, t.text_2)),
                    )
                    .child(
                        div()
                            .id(ElementId::Name(format!("q-x-{i}").into()))
                            .invisible()
                            .group_hover("qrow", |s| s.visible())
                            .p(px(4.))
                            .rounded_full()
                            .hover(move |s| s.bg(hover))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                crate::ui::queue::remove_with_undo(i, cx);
                            })
                            .child(icon("x", 15., t.text_2)),
                    )
                    .into_any_element()
            })
        };

        let embedded = self.embedded;
        div()
            .when(!embedded, |d| {
                d.w(px(queue_width(f32::from(window.viewport_size().width)))).rounded(px(16.)).bg(t.panel).border_1().border_color(t.border)
            })
            .when(embedded, |d| d.w_full())
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .px(px(18.))
                    .pt(px(16.))
                    .pb(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(if embedded { 22. } else { 17. })).font_weight(gpui::FontWeight::BOLD).child("Up next"))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(14.))
                                    .text_size(px(13.5))
                                    .text_color(t.text_2)
                                    // the whole queue (played, current and upcoming) as a new playlist
                                    .when(!queue_empty, |d| {
                                        d.child(
                                            div()
                                                .id("queue-save")
                                                .cursor_pointer()
                                                .hover(|s| s.text_color(t.text))
                                                .on_click(|_, window, cx| {
                                                    let songs = state::player(cx).read(cx).queue.clone();
                                                    crate::ui::dialogs::new_playlist(songs, window, cx)
                                                })
                                                .child("Save as playlist"),
                                        )
                                    })
                                    .when(has_upcoming, |d| {
                                        d.child(
                                            div()
                                                .id("queue-clear")
                                                .cursor_pointer()
                                                .hover(|s| s.text_color(t.text))
                                                .on_click(|_, _, cx| crate::ui::queue::clear_with_undo(cx))
                                                .child("Clear"),
                                        )
                                    }),
                            ),
                    )
                    .when_some(source, |d, s| d.child(div().text_size(px(12.5)).text_color(t.text_2).truncate().child(format!("Playing from {s}")))),
            )
            .child(div().flex_1().min_h_0().child(scroll_page(
                if embedded { "np-queue-scroll" } else { "queue-scroll" },
                &self.scroll,
                div().px(px(4.)).pb(px(4.)).child(list),
            )))
    }
}

/// Clears what's coming up, with an Undo toast.
pub fn clear_with_undo(cx: &mut gpui::App) {
    let current = state::player(cx).read(cx).current().map(|s| s.id.clone());
    let removed = state::player(cx).update(cx, |p, cx| p.clear_upcoming(cx));
    let (Some(current), false) = (current, removed.is_empty()) else { return };
    let n = removed.len();
    state::toast_undo(
        if n == 1 { "Removed 1 song from the queue".to_string() } else { format!("Removed {n} songs from the queue") },
        move |cx| {
            let (cur, songs) = (current.clone(), removed.clone());
            if !state::player(cx).update(cx, |p, cx| p.restore_upcoming(&cur, songs, cx)) {
                state::toast("The song changed, so the queue can't be restored", cx);
            }
        },
        cx,
    );
}

/// Removes one queued song, with an Undo toast (not for the song playing now).
pub fn remove_with_undo(i: usize, cx: &mut gpui::App) {
    let (song, is_current) = {
        let p = state::player(cx).read(cx);
        (p.queue.get(i).cloned(), p.index == Some(i))
    };
    state::player(cx).update(cx, |p, cx| p.remove_at(i, cx));
    if let (Some(song), false) = (song, is_current) {
        let title = song.title.clone();
        state::toast_undo(
            format!("Removed “{title}” from the queue"),
            move |cx| {
                let s = song.clone();
                state::player(cx).update(cx, |p, cx| p.reinsert(i, s, cx));
            },
            cx,
        );
    }
}
