//! NSPasteboard writing: PNG + file path text + file URL on one item.

use std::path::Path;

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeString};
use objc2_foundation::{NSData, NSString, NSURL};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipMode {
    ImageAndPath,
    Image,
    Path,
}

impl ClipMode {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "image" => Self::Image,
            "path" => Self::Path,
            _ => Self::ImageAndPath,
        }
    }
    pub fn wants_image(self) -> bool {
        self != Self::Path
    }
    pub fn wants_path(self) -> bool {
        self != Self::Image
    }
}

/// Replace the general pasteboard contents.
pub fn write(png: Option<&[u8]>, path: Option<&Path>, text_override: Option<&str>) {
    unsafe {
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        if let Some(bytes) = png {
            let data = NSData::with_bytes(bytes);
            pb.setData_forType(Some(&data), NSPasteboardTypePNG);
        }
        let text = text_override
            .map(|s| s.to_string())
            .or_else(|| path.map(|p| p.display().to_string()));
        if let Some(text) = text {
            pb.setString_forType(&NSString::from_str(&text), NSPasteboardTypeString);
        }
        if let Some(p) = path {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&p.display().to_string()));
            if let Some(abs) = url.absoluteString() {
                pb.setString_forType(&abs, NSPasteboardTypeFileURL);
            }
        }
    }
}
