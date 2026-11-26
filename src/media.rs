//! OS media integration: MPRIS on Linux (media keys, desktop widgets),
//! SMTC on Windows, Now Playing on macOS.

use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig, SeekDirection};

#[derive(Debug, Clone, Copy)]
pub enum Control {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    SeekBy(f64),
    SeekTo(f64),
    Volume(f64),
}

pub struct Media {
    controls: Option<MediaControls>,
}

impl Media {
    pub fn start() -> (Self, UnboundedReceiver<Control>) {
        let (tx, rx) = unbounded();
        // test runs: don't register with the desktop (it would grab the user's media keys)
        if std::env::var_os("RESONANCE_NO_MPRIS").is_some() {
            return (Self { controls: None }, rx);
        }
        let config = PlatformConfig { dbus_name: "resonance_rust", display_name: "Resonance", hwnd: None };
        let controls = match MediaControls::new(config) {
            Ok(mut c) => {
                let attached = c.attach(move |ev: MediaControlEvent| {
                    let ctl = match ev {
                        MediaControlEvent::Play => Control::Play,
                        MediaControlEvent::Pause | MediaControlEvent::Stop => Control::Pause,
                        MediaControlEvent::Toggle => Control::Toggle,
                        MediaControlEvent::Next => Control::Next,
                        MediaControlEvent::Previous => Control::Previous,
                        MediaControlEvent::Seek(SeekDirection::Forward) => Control::SeekBy(10.0),
                        MediaControlEvent::Seek(SeekDirection::Backward) => Control::SeekBy(-10.0),
                        MediaControlEvent::SeekBy(SeekDirection::Forward, d) => Control::SeekBy(d.as_secs_f64()),
                        MediaControlEvent::SeekBy(SeekDirection::Backward, d) => Control::SeekBy(-d.as_secs_f64()),
                        MediaControlEvent::SetPosition(MediaPosition(p)) => Control::SeekTo(p.as_secs_f64()),
                        MediaControlEvent::SetVolume(v) => Control::Volume(v),
                        _ => return,
                    };
                    let _ = tx.unbounded_send(ctl);
                });
                match attached {
                    Ok(()) => Some(c),
                    Err(e) => {
                        eprintln!("[resonance] media controls unavailable: {e:?}");
                        None
                    }
                }
            }
            Err(e) => {
                eprintln!("[resonance] media controls unavailable: {e:?}");
                None
            }
        };
        (Self { controls }, rx)
    }

    pub fn update(
        &mut self,
        title: Option<&str>,
        artist: Option<&str>,
        album: Option<&str>,
        cover: Option<&str>,
        duration: f64,
        playing: bool,
        position: f64,
    ) {
        let Some(c) = self.controls.as_mut() else { return };
        let _ = c.set_metadata(MediaMetadata {
            title,
            artist,
            album,
            cover_url: cover,
            duration: (duration > 0.0).then(|| Duration::from_secs_f64(duration)),
        });
        let progress = Some(MediaPosition(Duration::from_secs_f64(position.max(0.0))));
        let _ = c.set_playback(if title.is_none() {
            MediaPlayback::Stopped
        } else if playing {
            MediaPlayback::Playing { progress }
        } else {
            MediaPlayback::Paused { progress }
        });
    }
}
