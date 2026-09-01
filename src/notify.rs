//! User feedback: notification banners and sounds (fire-and-forget).

use std::process::{Command, Stdio};

use crate::config::NotifyConfig;

pub fn banner(cfg: &NotifyConfig, title: &str, body: &str) {
    if !cfg.banner {
        return;
    }
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        "display notification \"{}\" with title \"{}\"",
        esc(body),
        esc(title)
    );
    let _ = Command::new("osascript")
        .arg("-e")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn sound(cfg: &NotifyConfig) {
    if !cfg.sound || cfg.sound_file.is_empty() {
        return;
    }
    let _ = Command::new("afplay")
        .arg(&cfg.sound_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[allow(dead_code)]
pub fn reveal_in_finder(path: &std::path::Path) {
    let _ = Command::new("open").arg("-R").arg(path).spawn();
}

pub fn open(path: &std::path::Path) {
    let _ = Command::new("open").arg(path).spawn();
}
