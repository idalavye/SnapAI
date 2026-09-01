//! Small shared helpers.

use std::path::PathBuf;

use objc2::rc::Retained;

/// Wrapper that lets us move an ObjC object across threads.
///
/// SAFETY: used only for immutable ScreenCaptureKit snapshot objects
/// (`SCShareableContent`, `SCWindow`, ...) which are safe to read from
/// any thread, and for objects that are only ever *used* on the main thread.
pub struct SendRetained<T>(pub Retained<T>);
unsafe impl<T> Send for SendRetained<T> {}
unsafe impl<T> Sync for SendRetained<T> {}

impl<T: objc2::Message> Clone for SendRetained<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> std::ops::Deref for SendRetained<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

pub fn expand_tilde(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    if p == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    PathBuf::from(p)
}

pub fn timestamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Round to the nearest even integer (H.264 needs even dimensions).
pub fn round_even(v: f64) -> usize {
    let r = v.round() as usize;
    if r % 2 == 1 {
        r + 1
    } else {
        r.max(2)
    }
}

pub fn socket_path() -> PathBuf {
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/tmp/snapai-{uid}.sock"))
}

pub fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
