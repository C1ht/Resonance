//! The "find something for your playlist" panel under a playlist: search the
//! whole library, or pick from recommendations (based on your listening when
//! the playlist is empty, on its songs once it has some). Every song can be
//! previewed before adding. Recommendations never repeat what was shown
//! before (per playlist, this session) until nothing fresher is left.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, ElementId, Entity, IntoElement, MouseButton, ParentElement, Render, Styled, Task, Window, div, prelude::*, px, relative,
};

use crate::api::Song;
use crate::preview;
use crate::recommend;
use crate::state::{self, Loadable, fetch};
use crate::theme::theme;
use crate::ui::dialogs;
use crate::ui::kit::{cover, fmt_time, icon, icon_btn, pill, section_head};
use crate::ui::text_input::{InputEvent, TextInput};

/// Songs already recommended per server|playlist, so revisits and refreshes bring new ones.
static SHOWN: LazyLock<Mutex<HashMap<String, HashSet<String>>>> = LazyLock::new(Default::default);

const PAGE: u32 = 20;

pub struct PlaylistAdder {
    id: String,
    name: String,
    songs: Arc<Vec<Song>>,
    search: Entity<TextInput>,
    query: String,
    pages: u32,
    results: Loadable<Vec<Song>>,
    search_task: Option<Task<()>>,
    recs: Loadable<Vec<Song>>,
    just_added: HashSet<String>,
}

impl PlaylistAdder {
    pub fn new(id: String, name: String, songs: Arc<Vec<Song>>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search for songs to add", false, cx));
        cx.subscribe(&search, |this: &mut Self, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Changed | InputEvent::Submit) {
                cx.notify(); // the clear button shows while there's text
                let q = input.read(cx).content.trim().to_string();
                let wait = if matches!(ev, InputEvent::Submit) { 0 } else { 220 };
                this.search_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(wait)).await;
                    let _ = this.update(cx, |this, cx| this.run_search(q, 1, cx));
                }));
            }
        })
        .detach();
        let p = preview::preview(cx);
        cx.observe(&p, |_, _, cx| cx.notify()).detach();
        let mut a = Self {
            id,
            name,
            songs,
            search,
            query: String::new(),
            pages: 1,
            results: Loadable::Ready(vec![]),
            search_task: None,
            recs: Loadable::Loading,
            just_added: HashSet::new(),
        };
        a.load_recs(cx);
        a
    }

    pub fn set_songs(&mut self, songs: Arc<Vec<Song>>, cx: &mut Context<Self>) {
        self.songs = songs;
        cx.notify();
    }

    fn key(&self, cx: &App) -> String {
        format!("{}|{}", state::client(cx).map(|c| c.server.id.clone()).unwrap_or_default(), self.id)
    }

    fn load_recs(&mut self, cx: &mut Context<Self>) {
        self.recs = Loadable::Loading;
        let key = self.key(cx);
        let avoid = SHOWN.lock().unwrap().get(&key).cloned().unwrap_or_default();
        let songs = self.songs.clone();
        fetch(
            cx,
            move |c| {
                Ok(if songs.is_empty() {
                    recommend::history_suggestions(c, 20, &avoid)
                } else {
                    recommend::playlist_suggestions(c, &songs, 20, &avoid)
                })
            },
            move |this: &mut Self, res, _| {
                if let Ok(list) = &res {
                    SHOWN.lock().unwrap().entry(key).or_default().extend(list.iter().take(10).map(|s| s.id.clone()));
                }
                this.recs = match res {
                    Ok(l) => Loadable::Ready(l),
                    Err(e) => Loadable::Failed(e.to_string()),
                };
            },
        );
        cx.notify();
    }

    fn run_search(&mut self, q: String, pages: u32, cx: &mut Context<Self>) {
        self.query = q.clone();
        self.pages = pages;
        if q.is_empty() {
            self.results = Loadable::Ready(vec![]);
            return cx.notify();
        }
        if pages == 1 {
            self.results = Loadable::Loading;
        }
        fetch(
            cx,
            move |c| c.search_songs(&q, PAGE * pages),
            |this: &mut Self, res, _| {
                this.results = match res {
                    Ok(l) => Loadable::Ready(l),
                    Err(e) => Loadable::Failed(e.to_string()),
                };
            },
        );
        cx.notify();
    }

    fn row(&self, prefix: &str, i: usize, s: &Song, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let pv = preview::preview(cx);
        let (pv_on, pv_loading, pv_progress) = {
            let p = pv.read(cx);
            let on = p.song.as_deref() == Some(s.id.as_str());
            (on, on && p.loading, if on { p.progress() } else { 0. })
        };
        let added = self.just_added.contains(&s.id) || self.songs.iter().any(|x| x.id == s.id);
        let hover = t.hover;
        let song = s.clone();
        let song2 = s.clone();
        let menu_song = s.clone();
        let (pid, pname) = (self.id.clone(), self.name.clone());
        let group = format!("{prefix}-row-{i}");
        div()
            .id(ElementId::Name(format!("{prefix}-{i}").into()))
            .group(group.clone())
            .flex()
            .items_center()
            .gap(px(14.))
            .h(px(56.))
            .px(px(10.))
            .rounded(px(12.))
            .hover(move |st| st.bg(hover))
            .when(pv_on, |d| d.bg(t.active))
            .on_mouse_down(MouseButton::Right, move |ev, _, cx| {
                let items = crate::ui::menu::song_items(&menu_song, cx);
                state::open_menu(ev.position, items, cx);
            })
            .on_click(move |ev, _, cx| {
                if ev.click_count() >= 2 {
                    let s = song2.clone();
                    preview::preview(cx).update(cx, |p, cx| p.toggle(&s, cx));
                }
            })
            .child(
                // cover doubles as the preview button
                div()
                    .id(ElementId::Name(format!("{prefix}-pv-{i}").into()))
                    .relative()
                    .size(px(42.))
                    .flex_none()
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let s = song.clone();
                        preview::preview(cx).update(cx, |p, cx| p.toggle(&s, cx));
                    })
                    .child(cover(s.cover_art.as_deref(), 90, 5., cx))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(5.))
                            .bg(gpui::black().opacity(0.45))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!pv_on, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
                            .child(crate::ui::kit::swap_icon(
                                &format!("{prefix}-pvi-{}", s.id),
                                if pv_loading {
                                    "refresh"
                                } else if pv_on {
                                    "pause"
                                } else {
                                    "play"
                                },
                                16.,
                                gpui::white(),
                            )),
                    )
                    .when(pv_on, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(4.))
                                .right(px(4.))
                                .bottom(px(4.))
                                .h(px(3.))
                                .rounded_full()
                                .bg(gpui::white().opacity(0.3))
                                .child(div().h_full().w(relative(pv_progress)).rounded_full().bg(gpui::white())),
                        )
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(crate::ui::kit::title_link(
                        format!("rec-ti-{}", s.id),
                        s.album_id.as_deref(),
                        div().text_size(px(14.5)).font_weight(gpui::FontWeight::MEDIUM).truncate().child(s.title.clone()),
                    ))
                    .child(crate::ui::kit::artist_links(&format!("rec-ar-{}", s.id), s, 13., t.text_2)),
            )
            .child(div().flex_1().min_w_0().text_size(px(13.5)).text_color(t.text_2).truncate().child(s.album.clone().unwrap_or_default()))
            .child(div().w(px(48.)).text_right().text_size(px(13.)).text_color(t.text_3).child(fmt_time(s.dur())))
            .child(div().w(px(96.)).flex().justify_end().child(if added {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(13.5))
                    .text_color(t.text_2)
                    .child(icon("check", 15., t.text_2))
                    .child("Added")
                    .into_any_element()
            } else {
                let s = s.clone();
                pill(
                    ElementId::Name(format!("{prefix}-add-{i}").into()),
                    None,
                    "Add",
                    false,
                    &t,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.just_added.insert(s.id.clone());
                        dialogs::add_songs(pid.clone(), pname.clone(), vec![s.clone()], cx);
                        cx.notify();
                    }),
                )
                .h(px(32.))
                .px(px(16.))
                .into_any_element()
            }))
            .into_any_element()
    }
}

impl Render for PlaylistAdder {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let heading = if self.songs.is_empty() { "Let's find something for your playlist" } else { "Find more" };

        let mut search_rows: Vec<AnyElement> = Vec::new();
        let mut more = None;
        if !self.query.is_empty() {
            match &self.results {
                Loadable::Loading => search_rows.push(div().p(px(12.)).text_color(t.text_3).child("Searching…").into_any_element()),
                Loadable::Failed(e) => search_rows.push(div().p(px(12.)).text_color(t.accent).child(e.clone()).into_any_element()),
                Loadable::Ready(list) if list.is_empty() => {
                    search_rows.push(div().p(px(12.)).text_color(t.text_2).child(format!("No songs match “{}”", self.query)).into_any_element())
                }
                Loadable::Ready(list) => {
                    let list = list.clone();
                    for (i, s) in list.iter().enumerate() {
                        search_rows.push(self.row("srch", i, s, cx));
                    }
                    if list.len() as u32 >= PAGE * self.pages {
                        more = Some(pill(
                            "srch-more",
                            None,
                            "Show more",
                            false,
                            &t,
                            cx.listener(|this, _, _, cx| {
                                let (q, p) = (this.query.clone(), this.pages + 1);
                                this.run_search(q, p, cx);
                            }),
                        ));
                    }
                }
            }
        }

        let rec_rows: Vec<AnyElement> = match &self.recs {
            Loadable::Loading => vec![div().p(px(12.)).text_color(t.text_3).child("Finding songs…").into_any_element()],
            Loadable::Failed(e) => vec![div().p(px(12.)).text_color(t.accent).child(e.clone()).into_any_element()],
            Loadable::Ready(list) if list.is_empty() => {
                vec![div().p(px(12.)).text_color(t.text_2).child("No recommendations yet.").into_any_element()]
            }
            Loadable::Ready(list) => {
                let list = list.clone();
                list.iter().enumerate().map(|(i, s)| self.row("rec", i, s, cx)).collect()
            }
        };

        let refresh = icon_btn("rec-refresh", "refresh", 17., t.text_2, &t, cx.listener(|this, _, _, cx| this.load_recs(cx))).into_any_element();
        div()
            .mt(px(40.))
            .pt(px(24.))
            .border_t_1()
            .border_color(t.line)
            .child(div().text_size(px(22.)).font_weight(gpui::FontWeight::BOLD).mb(px(14.)).child(heading))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(42.))
                    .px(px(14.))
                    .mb(px(14.))
                    .max_w(px(520.))
                    .rounded(px(10.))
                    .bg(t.input_bg)
                    .child(icon("search", 16., t.text_3))
                    .child(div().flex_1().min_w_0().child(self.search.clone()))
                    .when(!self.search.read(cx).content.is_empty(), |d| {
                        d.mr(px(-8.)).child(
                            crate::ui::kit::icon_btn(
                                "adder-clear",
                                "x",
                                13.,
                                t.text_3,
                                &t,
                                cx.listener(|this, _, window, cx| {
                                    this.search.update(cx, |s, cx| s.set_text("", cx));
                                    this.search_task = None;
                                    this.run_search(String::new(), 1, cx);
                                    let f = this.search.read(cx).focus_handle.clone();
                                    window.focus(&f, cx);
                                }),
                            )
                            .size(px(26.)),
                        )
                    }),
            )
            .children(search_rows)
            .when_some(more, |d, m| d.child(div().flex().justify_center().py(px(10.)).child(m)))
            .child(div().mt(px(26.)).child(section_head("Recommended songs", &t, Some(refresh))))
            .child(div().text_size(px(13.)).text_color(t.text_2).mt(px(-8.)).mb(px(8.)).child(if self.songs.is_empty() {
                "Based on what you usually listen to"
            } else {
                "Based on the songs in this playlist"
            }))
            .children(rec_rows)
    }
}
