//! Modal dialogs: name prompt (new / rename playlist), confirmation, and the
//! "Add to playlist" picker. Plus the playlist actions built on them.

use std::rc::Rc;

use gpui::{App, AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::api::{Playlist, Song};
use crate::state::{self, AppState, Loadable, Route, load_into};
use crate::theme::{Theme, theme};
use crate::ui::kit::{SmoothScroll, cover, icon, pill, plural, scroll_page};
use crate::ui::text_input::{InputEvent, TextInput};

/// App-wide notifications that open pages react to.
pub enum BusEvent {
    PlaylistChanged(String),
}

pub struct Bus;

impl EventEmitter<BusEvent> for Bus {}

pub fn emit(ev: BusEvent, cx: &mut App) {
    let bus = cx.global::<AppState>().bus.clone();
    bus.update(cx, |_, cx| cx.emit(ev));
}

fn panel(t: &Theme, w: f32) -> gpui::Div {
    div()
        .w(px(w))
        .max_w_full()
        .p(px(24.))
        .rounded(px(18.))
        .bg(t.menu_bg)
        .border_1()
        .border_color(t.border_hi)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(16.))
}

fn title(text: &str) -> impl IntoElement {
    div().text_size(px(20.)).font_weight(gpui::FontWeight::BOLD).child(text.to_string())
}

// ---------------------------------------------------------------------------
// Name prompt
// ---------------------------------------------------------------------------

pub struct NameDialog {
    title: String,
    confirm: String,
    input: Entity<TextInput>,
    on_confirm: Rc<dyn Fn(String, &mut App)>,
}

impl NameDialog {
    pub fn open(title: &str, confirm: &str, initial: &str, on_confirm: impl Fn(String, &mut App) + 'static, window: &mut Window, cx: &mut App) {
        let view = cx.new(|cx| {
            let input = cx.new(|cx| {
                let mut i = TextInput::new("Playlist name", false, cx);
                i.set_text(initial, cx);
                i
            });
            cx.subscribe(&input, |this: &mut Self, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Submit) {
                    this.submit(cx);
                }
            })
            .detach();
            NameDialog { title: title.into(), confirm: confirm.into(), input, on_confirm: Rc::new(on_confirm) }
        });
        let focus = view.read(cx).input.read(cx).focus_handle.clone();
        state::open_dialog(view.into(), cx);
        window.focus(&focus, cx);
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.input.read(cx).content.trim().to_string();
        if name.is_empty() {
            return;
        }
        state::close_dialog(cx);
        (self.on_confirm)(name, cx);
    }
}

impl Render for NameDialog {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        panel(&t, 420.)
            .child(title(&self.title))
            .child(div().h(px(42.)).px(px(14.)).flex().items_center().rounded(px(10.)).bg(t.input_bg).child(self.input.clone()))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(pill("dlg-cancel", None, "Cancel", false, &t, |_, _, cx| state::close_dialog(cx)))
                    .child(pill("dlg-ok", None, &self.confirm, true, &t, cx.listener(|this, _, _, cx| this.submit(cx)))),
            )
    }
}

// ---------------------------------------------------------------------------
// Confirmation
// ---------------------------------------------------------------------------

pub struct ConfirmDialog {
    title: String,
    body: String,
    confirm: String,
    on_confirm: Rc<dyn Fn(&mut App)>,
}

impl ConfirmDialog {
    pub fn open(title: &str, body: &str, confirm: &str, on_confirm: impl Fn(&mut App) + 'static, cx: &mut App) {
        let view = cx.new(|_| ConfirmDialog { title: title.into(), body: body.into(), confirm: confirm.into(), on_confirm: Rc::new(on_confirm) });
        state::open_dialog(view.into(), cx);
    }
}

impl Render for ConfirmDialog {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let f = self.on_confirm.clone();
        panel(&t, 420.).child(title(&self.title)).child(div().text_color(t.text_2).text_size(px(14.5)).child(self.body.clone())).child(
            div().flex().justify_end().gap(px(10.)).child(pill("dlg-cancel", None, "Cancel", false, &t, |_, _, cx| state::close_dialog(cx))).child(
                pill("dlg-ok", None, &self.confirm, true, &t, move |_, _, cx| {
                    state::close_dialog(cx);
                    f(cx);
                })
                .bg(t.accent)
                .text_color(gpui::white()),
            ),
        )
    }
}

// ---------------------------------------------------------------------------
// Playlist actions
// ---------------------------------------------------------------------------

/// Creates a playlist (optionally with songs) and opens it.
pub fn new_playlist(songs: Vec<Song>, window: &mut Window, cx: &mut App) {
    NameDialog::open(
        "New playlist",
        "Create",
        "",
        move |name, cx| {
            let ids: Vec<String> = songs.iter().map(|s| s.id.clone()).collect();
            state::spawn_app(
                cx,
                move |c| c.create_playlist(&name, &ids),
                |p, cx| {
                    state::refresh_playlists(cx);
                    if !p.id.is_empty() {
                        state::navigate(Route::Playlist(p.id), cx);
                    }
                },
            );
        },
        window,
        cx,
    );
}

pub fn rename_playlist(id: String, current: String, window: &mut Window, cx: &mut App) {
    NameDialog::open(
        "Rename playlist",
        "Save",
        &current,
        move |name, cx| {
            let id = id.clone();
            state::spawn_app(
                cx,
                move |c| c.rename_playlist(&id, &name).map(|_| id),
                |id, cx| {
                    state::refresh_playlists(cx);
                    emit(BusEvent::PlaylistChanged(id), cx);
                },
            );
        },
        window,
        cx,
    );
}

pub fn delete_playlist(id: String, name: String, cx: &mut App) {
    ConfirmDialog::open(
        "Delete playlist?",
        &format!("“{name}” will be deleted from your server. This can't be undone."),
        "Delete",
        move |cx| {
            let id = id.clone();
            state::spawn_app(
                cx,
                move |c| c.delete_playlist(&id).map(|_| id),
                |id, cx| {
                    state::refresh_playlists(cx);
                    let _ = id;
                    state::navigate(Route::Playlists, cx);
                    state::toast("Playlist deleted", cx);
                },
            );
        },
        cx,
    );
}

/// Adds songs to a playlist and tells the user.
pub fn add_songs(pl_id: String, pl_name: String, songs: Vec<Song>, cx: &mut App) {
    let ids: Vec<String> = songs.iter().map(|s| s.id.clone()).collect();
    let n = ids.len() as u32;
    let first = songs.first().map(|s| s.title.clone()).unwrap_or_default();
    state::spawn_app(
        cx,
        move |c| c.add_to_playlist(&pl_id, &ids).map(|_| pl_id),
        move |id, cx| {
            emit(BusEvent::PlaylistChanged(id), cx);
            state::refresh_playlists(cx);
            state::toast(if n == 1 { format!("Added “{first}” to {pl_name}") } else { format!("Added {} to {pl_name}", plural(n, "song")) }, cx);
        },
    );
}

// ---------------------------------------------------------------------------
// "Add to playlist" picker
// ---------------------------------------------------------------------------

pub struct PlaylistPicker {
    songs: Vec<Song>,
    playlists: Loadable<Vec<Playlist>>,
    filter: Entity<TextInput>,
    scroll: SmoothScroll,
}

impl PlaylistPicker {
    pub fn open(songs: Vec<Song>, window: &mut Window, cx: &mut App) {
        let view = cx.new(|cx| {
            let filter = cx.new(|cx| TextInput::new("Find a playlist", false, cx));
            cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify()).detach();
            let p = PlaylistPicker { songs, playlists: Loadable::Loading, filter, scroll: SmoothScroll::new() };
            load_into(cx, |c| c.playlists(), |v: &mut Self| &mut v.playlists);
            p
        });
        let focus = view.read(cx).filter.read(cx).focus_handle.clone();
        state::open_dialog(view.into(), cx);
        window.focus(&focus, cx);
    }
}

impl Render for PlaylistPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let q = self.filter.read(cx).content.to_lowercase();
        let what = if self.songs.len() == 1 { format!("“{}”", self.songs[0].title) } else { plural(self.songs.len() as u32, "song") };
        let hover = t.hover;
        let songs = self.songs.clone();
        let new_row = div()
            .id("pick-new")
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(52.))
            .px(px(8.))
            .rounded(px(12.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(move |_, window, cx| new_playlist(songs.clone(), window, cx))
            .child(div().size(px(40.)).rounded(px(6.)).bg(t.secondary_bg).flex().items_center().justify_center().child(icon("plus", 18., t.text)))
            .child(div().font_weight(gpui::FontWeight::MEDIUM).child("New playlist"));
        let rows: Vec<_> = match &self.playlists {
            Loadable::Ready(list) => list
                .iter()
                .filter(|p| !p.readonly && (q.is_empty() || p.name.to_lowercase().contains(&q)))
                .map(|p| {
                    let (id, name, songs) = (p.id.clone(), p.name.clone(), self.songs.clone());
                    div()
                        .id(gpui::ElementId::Name(format!("pick-{}", p.id).into()))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .h(px(52.))
                        .px(px(8.))
                        .rounded(px(12.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(move |_, _, cx| {
                            state::close_dialog(cx);
                            add_songs(id.clone(), name.clone(), songs.clone(), cx);
                        })
                        .child(div().size(px(40.)).flex_none().child(cover(p.cover_art.as_deref(), 80, 6., cx)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_weight(gpui::FontWeight::MEDIUM).truncate().child(p.name.clone()))
                                .child(div().text_size(px(12.5)).text_color(t.text_2).child(plural(p.song_count, "song"))),
                        )
                        .into_any_element()
                })
                .collect(),
            _ => vec![div().p(px(12.)).text_color(t.text_3).child("Loading…").into_any_element()],
        };
        panel(&t, 440.)
            .child(div().child(title("Add to playlist")).child(div().text_size(px(13.5)).text_color(t.text_2).truncate().child(what)))
            .child(
                div()
                    .h(px(38.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(9.))
                    .bg(t.input_bg)
                    .child(icon("search", 15., t.text_3))
                    .child(self.filter.clone()),
            )
            .child(div().h(px(360.)).child(scroll_page("pick-scroll", &self.scroll, div().flex().flex_col().child(new_row).children(rows))))
    }
}

// ---------------------------------------------------------------------------
// Song info
// ---------------------------------------------------------------------------

/// Five clickable stars; clicking the current rating clears it.
pub fn stars(song: &Song, t: &Theme, cx: &App) -> gpui::AnyElement {
    let r = state::rating(&song.id, song.user_rating, cx);
    div()
        .flex()
        .gap(px(2.))
        .children((1..=5u8).map(|n| {
            let id = song.id.clone();
            div()
                .id(gpui::ElementId::Name(format!("star-{}-{n}", song.id).into()))
                .cursor_pointer()
                .on_click(move |_, _, cx| state::set_rating(id.clone(), if n == r { 0 } else { n }, cx))
                .child(crate::ui::kit::swap_icon(
                    &format!("info-star-{n}"),
                    if n <= r { "star-fill" } else { "star" },
                    17.,
                    if n <= r { t.accent } else { t.text_3 },
                ))
        }))
        .into_any_element()
}

pub struct SongInfo {
    song: Song,
    scroll: SmoothScroll,
}

impl SongInfo {
    pub fn open(song: Song, cx: &mut App) {
        let view = cx.new(|_| SongInfo { song, scroll: SmoothScroll::new() });
        state::open_dialog(view.into(), cx);
    }
}

fn fmt_rel_date(iso: &str) -> String {
    iso.get(..10).unwrap_or(iso).to_string()
}

impl Render for SongInfo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let s = &self.song;
        let rg = s.replay_gain.as_ref().filter(|r| r.track_gain.is_some() || r.album_gain.is_some()).map(|r| {
            let f = |g: Option<f32>| g.map(|g| format!("{g:.2}")).unwrap_or_else(|| "—".into());
            format!("track {} dB · album {} dB", f(r.track_gain), f(r.album_gain))
        });
        let rows: Vec<(&str, Option<gpui::AnyElement>)> = vec![
            ("Title", Some(crate::ui::kit::title_link("info-title", s.album_id.as_deref(), div().truncate().child(s.title.clone())))),
            ("Artist", Some(crate::ui::kit::artist_links("info-artist", s, 14., t.text))),
            ("Album", s.album.clone().map(|a| div().child(a).into_any_element())),
            (
                "Track",
                s.track.map(|n| div().child(format!("{n}{}", s.disc_number.map(|d| format!(" · disc {d}")).unwrap_or_default())).into_any_element()),
            ),
            ("Year", s.year.map(|y| div().child(y.to_string()).into_any_element())),
            ("Genre", s.genre.clone().map(|g| div().child(g).into_any_element())),
            ("Duration", s.duration.map(|d| div().child(crate::ui::kit::fmt_time(d as f64)).into_any_element())),
            ("Rating", Some(stars(s, &t, cx))),
            ("Format", s.suffix.clone().map(|x| div().child(x.to_uppercase()).into_any_element())),
            ("Bit rate", s.bit_rate.map(|b| div().child(format!("{b} kbps")).into_any_element())),
            ("Sample rate", s.sampling_rate.map(|r| div().child(format!("{} kHz", r as f64 / 1000.)).into_any_element())),
            ("Bit depth", s.bit_depth.map(|b| div().child(format!("{b}-bit")).into_any_element())),
            (
                "Channels",
                s.channel_count.map(|c| {
                    div()
                        .child(match c {
                            1 => "Mono".to_string(),
                            2 => "Stereo".to_string(),
                            n => n.to_string(),
                        })
                        .into_any_element()
                }),
            ),
            ("File size", s.size.map(|b| div().child(crate::offline::fmt_bytes(b)).into_any_element())),
            ("BPM", s.bpm.filter(|b| *b > 0).map(|b| div().child(b.to_string()).into_any_element())),
            ("ReplayGain", rg.map(|r| div().child(r).into_any_element())),
            ("Plays", s.play_count.map(|p| div().child(p.to_string()).into_any_element())),
            ("Last played", s.played.as_deref().map(|p| div().child(fmt_rel_date(p)).into_any_element())),
            ("Added", s.created.as_deref().map(|p| div().child(fmt_rel_date(p)).into_any_element())),
            ("Comment", s.comment.clone().filter(|c| !c.is_empty()).map(|c| div().child(c).into_any_element())),
            ("Path", s.path.clone().map(|p| div().child(p).into_any_element())),
            ("MusicBrainz ID", s.music_brainz_id.clone().filter(|m| !m.is_empty()).map(|m| div().child(m).into_any_element())),
            ("Offline", crate::offline::is_downloaded(&s.id).then(|| div().child("Downloaded").into_any_element())),
        ];
        let body = div().flex().flex_col().gap(px(8.)).children(rows.into_iter().filter_map(|(k, v)| {
            v.map(|v| {
                div().flex().gap(px(16.)).child(div().w(px(120.)).flex_none().text_color(t.text_2).child(k)).child(div().flex_1().min_w_0().child(v))
            })
        }));
        panel(&t, 560.)
            .child(div().child(title(&s.title)).child(div().text_size(px(13.5)).text_color(t.text_2).child(format!(
                "{}{}",
                s.artist_name(),
                s.album.as_deref().map(|a| format!(" — {a}")).unwrap_or_default()
            ))))
            .child(div().h(px(420.)).text_size(px(14.)).child(scroll_page("songinfo-scroll", &self.scroll, body)))
            .child(div().flex().justify_end().child(pill("songinfo-done", None, "Done", true, &t, |_, _, cx| state::close_dialog(cx))))
    }
}
