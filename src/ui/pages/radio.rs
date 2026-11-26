//! Internet radio stations stored on the server: play, add, edit, delete.

use gpui::{App, AppContext, Context, ElementId, Entity, IntoElement, MouseButton, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::api::RadioStation;
use crate::player::PlayerEvent;
use crate::state::{self, Loadable, load_into};
use crate::theme::theme;
use crate::ui::dialogs::ConfirmDialog;
use crate::ui::kit::{SmoothScroll, failed, icon, icon_btn, loading, pill};
use crate::ui::menu::MenuItem;
use crate::ui::pages::{Sticky, pad, page_scroll, page_title};
use crate::ui::text_input::{InputEvent, TextInput};

pub struct RadioPage {
    data: Loadable<Vec<RadioStation>>,
    scroll: SmoothScroll,
}

impl RadioPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        let mut p = Self { data: Loadable::Loading, scroll: SmoothScroll::new() };
        p.reload(cx);
        p
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        load_into(cx, |c| c.radio_stations(), |v: &mut Self| &mut v.data);
    }
}

impl Render for RadioPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let player = state::player(cx);
        let (cur, playing) = {
            let p = player.read(cx);
            (p.radio.as_ref().map(|r| r.id.clone()), p.playing)
        };
        let me = cx.entity().downgrade();
        let body = match &self.data {
            Loadable::Loading => loading(&t),
            Loadable::Failed(e) => failed(e, &t),
            Loadable::Ready(list) if list.is_empty() => div()
                .text_color(t.text_2)
                .child("No stations yet. Add one with its stream address (for example an Icecast or Shoutcast URL).")
                .into_any_element(),
            Loadable::Ready(list) => div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(list.iter().enumerate().map(|(i, st)| {
                    let is_cur = cur.as_deref() == Some(st.id.as_str());
                    let station = st.clone();
                    let (edit, del) = (st.clone(), st.clone());
                    let me = me.clone();
                    let hover = t.hover;
                    div()
                        .id(ElementId::Name(format!("radio-{i}").into()))
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .h(px(64.))
                        .px(px(9.))
                        .rounded(px(16.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .when(is_cur, |d| d.bg(t.active))
                        .on_click(move |_, _, cx| {
                            let p = state::player(cx);
                            if is_cur {
                                p.update(cx, |p, cx| p.toggle(cx));
                            } else {
                                let s = station.clone();
                                p.update(cx, |p, cx| p.play_radio(s, cx));
                            }
                        })
                        .child(div().size(px(46.)).flex_none().rounded(px(7.)).bg(t.panel_2).flex().items_center().justify_center().child(
                            if is_cur && playing {
                                crate::ui::kit::playing_bars(format!("radio-{i}"), 22., t.accent, true)
                            } else {
                                icon("radio", 22., if is_cur { t.accent } else { t.text_2 }).into_any_element()
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(if is_cur { t.accent } else { t.text })
                                        .truncate()
                                        .child(st.name.clone()),
                                )
                                .child(div().text_size(px(12.5)).text_color(t.text_3).truncate().child(st.stream_url.clone())),
                        )
                        .child(icon_btn(ElementId::Name(format!("radio-more-{i}").into()), "more", 18., t.text_2, &t, |_, _, _| {}).on_mouse_down(
                            MouseButton::Left,
                            move |ev, _, cx| {
                                cx.stop_propagation();
                                let (e, d) = (edit.clone(), del.clone());
                                let (me1, me2) = (me.clone(), me.clone());
                                let mut items = vec![
                                    MenuItem::new("edit", "Edit", move |window, cx| RadioDialog::open(Some(e.clone()), me1.clone(), window, cx)),
                                    MenuItem::new("trash", "Delete", move |_, cx| {
                                        let (id, me) = (d.id.clone(), me2.clone());
                                        ConfirmDialog::open(
                                            "Delete station?",
                                            &format!("“{}” will be removed from your server.", d.name),
                                            "Delete",
                                            move |cx| {
                                                let (id, me) = (id.clone(), me.clone());
                                                state::spawn_app(
                                                    cx,
                                                    move |c| c.delete_radio(&id),
                                                    move |_, cx| {
                                                        let _ = me.update(cx, |p, cx| p.reload(cx));
                                                    },
                                                );
                                            },
                                            cx,
                                        );
                                    }),
                                ];
                                // the station's website, when it has one
                                if let Some(url) = edit.home_page_url.clone().filter(|u| !u.trim().is_empty()) {
                                    items.insert(0, MenuItem::new("external", "Open homepage", move |_, cx| cx.open_url(url.trim())));
                                    items.insert(1, MenuItem::Separator);
                                }
                                state::open_menu(ev.position, items, cx);
                            },
                        ))
                        .into_any_element()
                }))
                .into_any_element(),
        };
        let me2 = cx.entity().downgrade();
        let sticky = Sticky::titled("Radio");
        page_scroll(
            sticky,
            "radio-scroll",
            &self.scroll,
            div()
                .px(px(pad()))
                .pb(px(40.))
                .child(
                    div().flex().flex_wrap().items_center().justify_between().gap(px(12.)).child(page_title("Radio", &t)).child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(pill("radio-find", Some("search"), "Find stations", false, &t, {
                                let page = me2.clone();
                                move |_, window, cx| RadioFinder::open(page.clone(), window, cx)
                            }))
                            .child(pill("radio-add", Some("plus"), "Add station", false, &t, move |_, window, cx| {
                                RadioDialog::open(None, me2.clone(), window, cx)
                            })),
                    ),
                )
                .child(body),
            cx,
        )
    }
}

/// Add / edit a station.
pub struct RadioDialog {
    id: Option<String>,
    name: Entity<TextInput>,
    url: Entity<TextInput>,
    home: Entity<TextInput>,
    page: gpui::WeakEntity<RadioPage>,
    error: Option<String>,
}

impl RadioDialog {
    pub fn open(station: Option<RadioStation>, page: gpui::WeakEntity<RadioPage>, window: &mut Window, cx: &mut App) {
        let view = cx.new(|cx| {
            let mk = |p: &str, v: &str, cx: &mut Context<Self>| {
                let e = cx.new(|cx| {
                    let mut i = TextInput::new(p, false, cx);
                    i.set_text(v, cx);
                    i
                });
                cx.subscribe(&e, |this: &mut Self, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Submit) {
                        this.save(cx);
                    }
                })
                .detach();
                e
            };
            let s = station.clone().unwrap_or_default();
            RadioDialog {
                id: station.map(|s| s.id),
                name: mk("Station name", &s.name, cx),
                url: mk("Stream address (http://…)", &s.stream_url, cx),
                home: mk("Homepage (optional)", s.home_page_url.as_deref().unwrap_or(""), cx),
                page,
                error: None,
            }
        });
        let focus = view.read(cx).name.read(cx).focus_handle.clone();
        state::open_dialog(view.into(), cx);
        window.focus(&focus, cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).content.trim().to_string();
        let url = self.url.read(cx).content.trim().to_string();
        let home = self.home.read(cx).content.trim().to_string();
        if name.is_empty() || !(url.starts_with("http://") || url.starts_with("https://")) {
            self.error = Some("Enter a name and an http(s) stream address".into());
            return cx.notify();
        }
        let id = self.id.clone();
        let page = self.page.clone();
        state::close_dialog(cx);
        state::spawn_app(
            cx,
            move |c| c.save_radio(id.as_deref(), &name, &url, &home),
            move |_, cx| {
                let _ = page.update(cx, |p, cx| p.reload(cx));
            },
        );
    }
}

impl Render for RadioDialog {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let input = |e: &Entity<TextInput>| div().h(px(40.)).px(px(12.)).flex().items_center().rounded(px(9.)).bg(t.input_bg).child(e.clone());
        div()
            .w(px(460.))
            .p(px(24.))
            .rounded(px(18.))
            .bg(t.menu_bg)
            .border_1()
            .border_color(t.border_hi)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_size(px(20.)).font_weight(gpui::FontWeight::BOLD).child(if self.id.is_some() { "Edit station" } else { "Add station" }))
            .child(input(&self.name))
            .child(input(&self.url))
            .child(input(&self.home))
            .when_some(self.error.clone(), |d, e| d.child(div().text_color(t.accent).text_size(px(13.5)).child(e)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .mt(px(4.))
                    .child(pill("rd-cancel", None, "Cancel", false, &t, |_, _, cx| state::close_dialog(cx)))
                    .child(pill("rd-save", None, "Save", true, &t, cx.listener(|this, _, _, cx| this.save(cx)))),
            )
    }
}

/// Search the radio-browser.info directory: preview a station, add it to
/// the server's list with one click.
pub struct RadioFinder {
    query: Entity<TextInput>,
    results: Loadable<Vec<crate::radio_browser::Found>>,
    /// stations added this time (by directory id)
    added: Vec<String>,
    page: gpui::WeakEntity<RadioPage>,
    search_task: Option<gpui::Task<()>>,
    /// bumps per search so a slow older reply can't overwrite a newer one
    generation: u64,
    scroll: gpui::ScrollHandle,
}

impl RadioFinder {
    pub fn open(page: gpui::WeakEntity<RadioPage>, window: &mut Window, cx: &mut App) {
        let view = cx.new(|cx| {
            let player = state::player(cx);
            cx.observe(&player, |_, _, cx| cx.notify()).detach(); // play/pause icons
            let query = cx.new(|cx| TextInput::new("Search by name or genre (jazz, lofi, news…)", false, cx));
            cx.subscribe(&query, |this: &mut Self, input, ev: &InputEvent, cx| {
                let q = input.read(cx).content.to_string();
                let wait = if matches!(ev, InputEvent::Submit) { 0 } else { 400 };
                this.search_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(wait)).await;
                    let _ = this.update(cx, |this, cx| this.search(q, cx));
                }));
            })
            .detach();
            let mut f = RadioFinder {
                query,
                results: Loadable::Loading,
                added: vec![],
                page,
                search_task: None,
                generation: 0,
                scroll: gpui::ScrollHandle::new(),
            };
            f.search(String::new(), cx);
            f
        });
        let focus = view.read(cx).query.read(cx).focus_handle.clone();
        state::open_dialog(view.into(), cx);
        window.focus(&focus, cx);
    }

    fn search(&mut self, q: String, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.results = Loadable::Loading;
        cx.notify();
        let task = cx.background_executor().spawn(async move { crate::radio_browser::search(&q) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.results = match res {
                    Ok(list) => Loadable::Ready(list),
                    Err(e) => Loadable::Failed(format!("Couldn't reach the station directory ({e})")),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for RadioFinder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let vh = f32::from(window.viewport_size().height);
        let playing_url = {
            let p = state::player(cx).read(cx);
            p.radio.as_ref().filter(|_| p.playing).map(|r| r.stream_url.clone())
        };
        let hover = t.hover;
        let list: gpui::AnyElement = match &self.results {
            Loadable::Loading => div().py(px(30.)).flex().justify_center().text_color(t.text_3).child("Searching…").into_any_element(),
            Loadable::Failed(e) => div().py(px(30.)).text_color(t.text_2).child(e.clone()).into_any_element(),
            Loadable::Ready(list) if list.is_empty() => div().py(px(30.)).text_color(t.text_2).child("No stations found").into_any_element(),
            Loadable::Ready(list) => div()
                .flex()
                .flex_col()
                .children(list.iter().enumerate().map(|(i, s)| {
                    let added = self.added.contains(&s.stationuuid);
                    let live = playing_url.as_deref() == Some(s.stream());
                    let st = RadioStation {
                        id: format!("rb-{}", s.stationuuid),
                        name: s.name.trim().to_string(),
                        stream_url: s.stream().to_string(),
                        home_page_url: Some(s.homepage.clone()).filter(|h| !h.is_empty()),
                    };
                    let (st2, uuid) = (st.clone(), s.stationuuid.clone());
                    let page = self.page.clone();
                    // r12 card, 6px in -> r6 rows
                    div()
                        .id(gpui::ElementId::Name(format!("rb-{i}").into()))
                        .h(px(54.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(6.))
                        .hover(move |s| s.bg(hover))
                        .child(
                            icon_btn(
                                gpui::ElementId::Name(format!("rb-play-{i}").into()),
                                if live { "pause" } else { "play" },
                                15.,
                                if live { t.accent } else { t.text },
                                &t,
                                move |_, _, cx| {
                                    let st = st.clone();
                                    state::player(cx).update(cx, |p, cx| if live { p.pause(cx) } else { p.play_radio(st, cx) });
                                },
                            )
                            .size(px(32.)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(s.name.trim().to_string()))
                                .child(div().text_size(px(12.5)).text_color(t.text_2).truncate().child(s.summary())),
                        )
                        .child(if added {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .px(px(10.))
                                .text_size(px(13.))
                                .text_color(t.text_2)
                                .child(icon("check", 14., t.accent))
                                .child("Added")
                                .into_any_element()
                        } else {
                            pill(
                                gpui::ElementId::Name(format!("rb-add-{i}").into()),
                                Some("plus"),
                                "Add",
                                false,
                                &t,
                                cx.listener(move |this, _, _, cx| {
                                    this.added.push(uuid.clone());
                                    cx.notify();
                                    let (st, page) = (st2.clone(), page.clone());
                                    state::spawn_app(
                                        cx,
                                        move |c| {
                                            c.save_radio(None, &st.name, &st.stream_url, st.home_page_url.as_deref().unwrap_or("")).map(|_| st.name)
                                        },
                                        move |name, cx| {
                                            state::toast(format!("Added {name}"), cx);
                                            let _ = page.update(cx, |p, cx| p.reload(cx));
                                        },
                                    );
                                }),
                            )
                            .into_any_element()
                        })
                }))
                .into_any_element(),
        };
        div()
            .w(px(580.))
            .max_w(px(f32::from(window.viewport_size().width) - 32.))
            .h(px((vh * 0.75).clamp(320., 720.)))
            .p(px(6.))
            .rounded(px(18.))
            .bg(t.menu_bg)
            .border_1()
            .border_color(t.border_hi)
            .shadow_lg()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(18.))
                    .pt(px(18.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_size(px(20.)).font_weight(gpui::FontWeight::BOLD).child("Find stations"))
                            .child(icon_btn("rb-close", "x", 16., t.text_2, &t, |_, _, cx| state::close_dialog(cx))),
                    )
                    .child(div().text_size(px(13.)).text_color(t.text_2).child("From the community directory at radio-browser.info"))
                    .child(div().mt(px(10.)).h(px(40.)).px(px(12.)).flex().items_center().rounded(px(9.)).bg(t.input_bg).child(self.query.clone())),
            )
            .child(div().id("rb-results").flex_1().min_h_0().px(px(4.)).overflow_y_scroll().track_scroll(&self.scroll).child(list))
    }
}
