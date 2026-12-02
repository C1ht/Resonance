//! The desktop's light/dark preference, read once at startup.
//!
//! GPUI also reads it (xdg-desktop-portal `color-scheme`) and reports changes,
//! but only asynchronously: the first window would open in the wrong theme and
//! then flip. This asks the portal directly, on a thread with a short deadline,
//! since an unresponsive portal can stall a D-Bus call for 25 s.

use std::sync::mpsc;
use std::time::Duration;

/// Starts the lookup; call [`Pending::wait`] when the answer is needed.
pub fn color_scheme() -> Pending {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(read());
    });
    Pending(rx)
}

pub struct Pending(mpsc::Receiver<Option<bool>>);

impl Pending {
    /// Some(true) for dark, Some(false) for light or no preference, None if unknown.
    pub fn wait(self) -> Option<bool> {
        self.0.recv_timeout(Duration::from_millis(400)).ok().flatten()
    }
}

#[cfg(target_os = "linux")]
fn read() -> Option<bool> {
    use zbus::zvariant::{OwnedValue, Value};
    let conn = zbus::blocking::Connection::session().ok()?;
    let call = |method: &str| {
        conn.call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            method,
            &("org.freedesktop.appearance", "color-scheme"),
        )
    };
    // ReadOne (portal v2) returns the value; the older Read wraps it once more
    let reply = call("ReadOne").or_else(|_| call("Read")).ok()?;
    let mut value: OwnedValue = reply.body().deserialize().ok()?;
    while let Value::Value(inner) = &*value {
        value = OwnedValue::try_from(&**inner).ok()?;
    }
    // 0 no preference, 1 prefer dark, 2 prefer light
    u32::try_from(&value).ok().map(|n| n == 1)
}

#[cfg(not(target_os = "linux"))]
fn read() -> Option<bool> {
    None
}
