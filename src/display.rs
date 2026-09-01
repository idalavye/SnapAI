//! Display enumeration and cursor location in CoreGraphics (top-left origin)
//! and AppKit (bottom-left origin) coordinate spaces.

use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_core_foundation::{CGPoint, CGRect};
use objc2_core_graphics::{CGDisplayBounds, CGDisplayPixelsHigh, CGDisplayPixelsWide, CGEvent, CGMainDisplayID};
use objc2_foundation::NSRect;

#[derive(Clone, Copy, Debug)]
pub struct Display {
    pub id: u32,
    /// Global bounds in points, CoreGraphics space (origin top-left of main display).
    pub bounds: CGRect,
    /// Frame in AppKit space (origin bottom-left of main display).
    pub ns_frame: NSRect,
    pub scale: f64,
    pub pixel_w: usize,
    pub pixel_h: usize,
}

impl Display {
    pub fn contains(&self, p: CGPoint) -> bool {
        p.x >= self.bounds.origin.x
            && p.y >= self.bounds.origin.y
            && p.x < self.bounds.origin.x + self.bounds.size.width
            && p.y < self.bounds.origin.y + self.bounds.size.height
    }
}

pub fn displays(mtm: MainThreadMarker) -> Vec<Display> {
    let mut out = Vec::new();
    for screen in NSScreen::screens(mtm).iter() {
        let id = screen.CGDirectDisplayID() as u32;
        let bounds = CGDisplayBounds(id);
        out.push(Display {
            id,
            bounds,
            ns_frame: screen.frame(),
            // CGDisplayPixelsWide/High report points in scaled Retina modes,
            // so derive the true pixel size from the backing scale factor.
            scale: screen.backingScaleFactor(),
            pixel_w: (bounds.size.width * screen.backingScaleFactor()).round() as usize,
            pixel_h: (bounds.size.height * screen.backingScaleFactor()).round() as usize,
        });
    }
    if out.is_empty() {
        let id = CGMainDisplayID();
        let bounds = CGDisplayBounds(id);
        out.push(Display {
            id,
            bounds,
            ns_frame: bounds,
            scale: 1.0,
            pixel_w: CGDisplayPixelsWide(id),
            pixel_h: CGDisplayPixelsHigh(id),
        });
    }
    out
}

/// Current mouse location in global CoreGraphics coordinates.
pub fn cursor_location() -> CGPoint {
    match CGEvent::new(None) {
        Some(ev) => CGEvent::location(Some(&ev)),
        None => CGPoint::new(0.0, 0.0),
    }
}

pub fn display_under_cursor(mtm: MainThreadMarker) -> (Display, CGPoint) {
    let p = cursor_location();
    let list = displays(mtm);
    let d = list.iter().copied().find(|d| d.contains(p)).unwrap_or(list[0]);
    (d, p)
}
