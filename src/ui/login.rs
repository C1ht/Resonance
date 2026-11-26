//! First-run screen: connect to a Subsonic / Navidrome server.

use gpui::{Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::api::{self, Client, Server};
use crate::theme::theme;
use crate::ui::kit::{icon, pill};
use crate::ui::text_input::{InputEvent, TextInput};

pub enum LoginEvent {
    Connected(Server),
}

impl gpui::EventEmitter<LoginEvent> for Login {}

pub struct Login {
    url: Entity<TextInput>,
    user: Entity<TextInput>,
    pass: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
    focus: FocusHandle,
}

impl Login {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| TextInput::new("https://music.example.com", false, cx));
        let user = cx.new(|cx| TextInput::new("Username", false, cx));
        let pass = cx.new(|cx| TextInput::new("Password", true, cx));
        for input in [&url, &user, &pass] {
            cx.subscribe(input, |this: &mut Self, _, ev: &InputEvent, cx| match ev {
                InputEvent::Submit => this.connect(cx),
                InputEvent::Changed => {
                    if this.error.take().is_some() {
                        cx.notify();
                    }
                }
            })
            .detach();
        }
        let focus = url.read(cx).focus_handle.clone();
        window.focus(&focus, cx);
        Self { url, user, pass, busy: false, error: None, focus: cx.focus_handle() }
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let url = api::normalize_url(&self.url.read(cx).content);
        let username = self.user.read(cx).content.trim().to_string();
        let password = self.pass.read(cx).content.to_string();
        if url.is_empty() || username.is_empty() {
            self.error = Some("Enter the server address and your username".into());
            return cx.notify();
        }
        let salt = api::make_salt();
        let server = Server {
            id: format!("{:x}", md5::compute(format!("{url}|{username}"))),
            name: url.trim_start_matches("https://").trim_start_matches("http://").to_string(),
            url,
            username,
            token: api::make_token(&password, &salt),
            salt,
        };
        self.busy = true;
        cx.notify();
        let probe = server.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { Client::new(probe).ping() }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match res {
                    Ok(()) => cx.emit(LoginEvent::Connected(server)),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Focusable for Login {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Login {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let field = |label: &str, input: &Entity<TextInput>| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_size(px(13.)).text_color(t.text_2).font_weight(gpui::FontWeight::MEDIUM).child(label.to_string()))
                .child(div().flex().items_center().h(px(42.)).px(px(14.)).rounded(px(10.)).bg(t.input_bg).child(input.clone()))
        };
        div().size_full().bg(t.bg).flex().items_center().justify_center().child(
            div()
                .w(px(400.))
                .p(px(32.))
                .rounded(px(20.))
                .bg(t.panel)
                .border_1()
                .border_color(t.border)
                .flex()
                .flex_col()
                .gap(px(18.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(icon("album", 26., t.accent))
                        .child(div().text_size(px(24.)).font_weight(gpui::FontWeight::EXTRA_BOLD).text_color(t.text).child("Resonance")),
                )
                .child(div().text_color(t.text_2).text_size(px(14.)).child("Connect to your Navidrome or Subsonic server."))
                .child(field("Server address", &self.url))
                .child(field("Username", &self.user))
                .child(field("Password", &self.pass))
                .when_some(self.error.clone(), |d, e| d.child(div().text_color(t.accent).text_size(px(13.5)).child(e)))
                .child(
                    pill(
                        "connect",
                        None,
                        if self.busy { "Connecting…" } else { "Connect" },
                        true,
                        &t,
                        cx.listener(|this, _, _, cx| this.connect(cx)),
                    )
                    .justify_center()
                    .w_full(),
                )
                .child(div().text_color(t.text_3).text_size(px(12.)).child("Your password is never stored, only a salted token.")),
        )
    }
}
