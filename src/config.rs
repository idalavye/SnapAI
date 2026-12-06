//! TOML configuration (`~/.config/snapai/config.toml`).

use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::util::expand_tilde;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Where screenshots / recordings are written.
    pub output_dir: String,
    pub clipboard: ClipboardConfig,
    pub screenshot: ScreenshotConfig,
    pub record: RecordConfig,
    pub hotkeys: HotkeyConfig,
    pub notify: NotifyConfig,
    pub updates: UpdatesConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct UpdatesConfig {
    /// Look for a newer release about 20 s after launch and then once a day.
    pub auto: bool,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self { auto: true }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ClipboardConfig {
    /// "image+path" | "image" | "path"
    pub mode: String,
    /// Longest edge of the clipboard image in pixels (0 = never downscale).
    pub max_long_edge: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ScreenshotConfig {
    /// Include the mouse cursor in full-screen captures.
    pub show_cursor: bool,
    /// "fast" | "balanced" | "high" – compression for the on-disk PNG.
    pub png_compression: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RecordConfig {
    pub fps: u32,
    /// Output scale relative to points. 1.0 = 1 px per point, 2.0 = Retina.
    pub scale: f64,
    /// "h264" | "hevc"
    pub codec: String,
    pub show_cursor: bool,
    /// Seconds between sampled keyframes for the contact sheet.
    pub keyframe_interval_secs: f64,
    /// Upper bound on frames in the contact sheet (older frames are thinned).
    pub max_keyframes: usize,
    /// Width of one thumbnail in the contact sheet.
    pub thumb_width: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub region: String,
    pub screen: String,
    pub window: String,
    pub record: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct NotifyConfig {
    pub banner: bool,
    pub sound: bool,
    /// Sound file played after a capture.
    pub sound_file: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            output_dir: "~/Pictures/snapai".into(),
            clipboard: ClipboardConfig::default(),
            screenshot: ScreenshotConfig::default(),
            record: RecordConfig::default(),
            hotkeys: HotkeyConfig::default(),
            notify: NotifyConfig::default(),
            updates: UpdatesConfig::default(),
        }
    }
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self { mode: "image".into(), max_long_edge: 1568 }
    }
}

impl Default for ScreenshotConfig {
    fn default() -> Self {
        Self { show_cursor: false, png_compression: "fast".into() }
    }
}

impl Default for RecordConfig {
    fn default() -> Self {
        Self {
            fps: 30,
            scale: 1.0,
            codec: "h264".into(),
            show_cursor: true,
            keyframe_interval_secs: 1.0,
            max_keyframes: 16,
            thumb_width: 480,
        }
    }
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            region: "Cmd+Shift+4".into(),
            screen: "Cmd+Shift+3".into(),
            window: "Cmd+Shift+6".into(),
            record: "Cmd+Shift+5".into(),
        }
    }
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            banner: true,
            sound: true,
            sound_file: "/System/Library/Sounds/Tink.aiff".into(),
        }
    }
}

pub const DEFAULT_TOML: &str = r##"# snapai configuration
# Paths may start with "~".
output_dir = "~/Pictures/snapai"

[clipboard]
# What lands on the clipboard after a screenshot:
#   "image"       PNG only (default). Every app pastes the picture; the path is printed on stdout.
#   "image+path"  PNG + the file path as text. Some apps (editors, chat inputs) prefer the
#                 text and paste the path instead of the image.
#   "path"        file path only
mode = "image"
# Longest edge of the clipboard PNG in pixels. 1568 is the largest size Claude
# uses without resizing. 0 disables downscaling. The file on disk is always full-res.
max_long_edge = 1568

[screenshot]
show_cursor = false
# "fast" | "balanced" | "high"
png_compression = "fast"

[record]
fps = 30
# 1.0 = one pixel per point, 2.0 = native Retina resolution
scale = 1.0
# "h264" | "hevc"
codec = "h264"
show_cursor = true
# Keyframes sampled for the contact sheet handed to the AI
keyframe_interval_secs = 1.0
max_keyframes = 16
thumb_width = 480

[hotkeys]
# Modifiers: Ctrl, Alt (Option), Shift, Cmd (Super). Keys: letters, digits, F1-F12, ...
region = "Cmd+Shift+4"
screen = "Cmd+Shift+3"
window = "Cmd+Shift+6"
record = "Cmd+Shift+5"

[notify]
banner = true
sound = true
sound_file = "/System/Library/Sounds/Tink.aiff"

[updates]
# Look for a newer release about 20 seconds after launch, then once a day.
# Only the released app asks; the request carries no identifier or version.
auto = true
"##;

impl Config {
    pub fn path() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config/snapai/config.toml")
    }

    pub fn load() -> Result<Self> {
        let path = Self::path();
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let cfg: Config =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        Ok(cfg)
    }

    /// Write the default config if none exists. Returns the path.
    pub fn ensure_file() -> Result<PathBuf> {
        let path = Self::path();
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&path, DEFAULT_TOML)?;
        }
        Ok(path)
    }

    pub fn output_dir(&self) -> PathBuf {
        expand_tilde(&self.output_dir)
    }

    pub fn png_fast(&self) -> png::Compression {
        match self.screenshot.png_compression.as_str() {
            "high" => png::Compression::High,
            "balanced" => png::Compression::Balanced,
            _ => png::Compression::Fast,
        }
    }
}
