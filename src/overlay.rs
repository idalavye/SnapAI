//! Fullscreen region-selection overlay: a borderless NSWindow showing the
//! frozen screen with a drag-to-select view on top.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSBackingStoreType, NSColor, NSCursor, NSEvent,
    NSGraphicsContext, NSImage, NSImageScaling, NSImageView, NSRunningApplication, NSScreenSaverWindowLevel,
    NSView, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGImage};
use objc2_foundation::{NSPoint, NSRect};

use crate::display::Display;
use crate::font;

/// Selection in points, relative to the display's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug)]
pub enum OverlayResult {
    Region(Selection),
    FullScreen,
    Cancelled,
}

pub type DoneFn = Box<dyn FnOnce(OverlayResult) + Send + 'static>;

struct SelectorIvars {
    start: Cell<Option<NSPoint>>,
    cur: Cell<Option<NSPoint>>,
    hint: String,
    done: RefCell<Option<DoneFn>>,
    finished: Cell<bool>,
    last_dirty: Cell<Option<NSRect>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapAISelectorView"]
    #[ivars = SelectorIvars]
    struct SelectorView;

    impl SelectorView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let p = self.point(event);
            self.ivars().start.set(Some(p));
            self.ivars().cur.set(Some(p));
            self.invalidate();
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if self.ivars().start.get().is_none() {
                return;
            }
            self.ivars().cur.set(Some(self.point(event)));
            self.invalidate();
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let Some(start) = self.ivars().start.get() else { return };
            let end = self.point(event);
            let sel = rect_from(start, end);
            self.ivars().start.set(None);
            self.ivars().cur.set(None);
            if sel.w < 4.0 || sel.h < 4.0 {
                self.finish(OverlayResult::FullScreen);
            } else {
                self.finish(OverlayResult::Region(sel));
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _event: &NSEvent) {
            self.finish(OverlayResult::Cancelled);
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            match event.keyCode() {
                53 => self.finish(OverlayResult::Cancelled),         // Esc
                36 | 49 | 76 => self.finish(OverlayResult::FullScreen), // Return, Space, Enter
                _ => {}
            }
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::crosshairCursor());
        }
    }
);

fn rect_from(a: NSPoint, b: NSPoint) -> Selection {
    let x = a.x.min(b.x).round();
    let y = a.y.min(b.y).round();
    let w = (a.x.max(b.x).round() - x).max(0.0);
    let h = (a.y.max(b.y).round() - y).max(0.0);
    Selection { x, y, w, h }
}

impl SelectorView {
    fn new(mtm: MainThreadMarker, frame: NSRect, hint: String, done: DoneFn) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SelectorIvars {
            start: Cell::new(None),
            cur: Cell::new(None),
            hint,
            done: RefCell::new(Some(done)),
            finished: Cell::new(false),
            last_dirty: Cell::new(None),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn point(&self, event: &NSEvent) -> NSPoint {
        self.convertPoint_fromView(event.locationInWindow(), None)
    }

    fn selection(&self) -> Option<Selection> {
        match (self.ivars().start.get(), self.ivars().cur.get()) {
            (Some(a), Some(b)) => Some(rect_from(a, b)),
            _ => None,
        }
    }

    fn invalidate(&self) {
        let pad = 120.0;
        let new = self.selection().map(|s| {
            NSRect::new(NSPoint::new(s.x - pad, s.y - pad), objc2_foundation::NSSize::new(s.w + 2.0 * pad, s.h + 2.0 * pad))
        });
        let mut dirty = new.unwrap_or(self.bounds());
        if let Some(old) = self.ivars().last_dirty.get() {
            dirty = union(dirty, old);
        }
        // Hint area at the top is only shown while idle; refresh it on the first drag.
        if self.ivars().last_dirty.get().is_none() {
            dirty = self.bounds();
        }
        self.ivars().last_dirty.set(new);
        self.setNeedsDisplayInRect(dirty);
    }

    fn finish(&self, r: OverlayResult) {
        if self.ivars().finished.replace(true) {
            return;
        }
        if let Some(done) = self.ivars().done.borrow_mut().take() {
            done(r);
        }
    }

    fn draw(&self) {
        let Some(ns_ctx) = NSGraphicsContext::currentContext() else { return };
        let ctx = ns_ctx.CGContext();
        let c = Some(&*ctx);
        let b = self.bounds();
        let full = cg(b.origin.x, b.origin.y, b.size.width, b.size.height);

        CGContext::set_gray_fill_color(c, 0.0, 0.42);
        match self.selection() {
            Some(s) if s.w > 0.0 && s.h > 0.0 => {
                // Four dim bands around the selection.
                CGContext::fill_rect(c, cg(0.0, 0.0, b.size.width, s.y));
                CGContext::fill_rect(c, cg(0.0, s.y + s.h, b.size.width, b.size.height - s.y - s.h));
                CGContext::fill_rect(c, cg(0.0, s.y, s.x, s.h));
                CGContext::fill_rect(c, cg(s.x + s.w, s.y, b.size.width - s.x - s.w, s.h));

                CGContext::set_gray_stroke_color(c, 1.0, 0.95);
                CGContext::stroke_rect_with_width(c, cg(s.x + 0.5, s.y + 0.5, s.w - 1.0, s.h - 1.0), 1.0);

                let label = format!("{} × {}", s.w as i64, s.h as i64);
                let scale = 2;
                let tw = font::text_width(&label, scale) as f64;
                let th = (font::GLYPH_H * scale) as f64;
                let pad = 6.0;
                let mut lx = s.x;
                let mut ly = s.y + s.h + 6.0;
                if ly + th + pad * 2.0 > b.size.height {
                    ly = (s.y - th - pad * 2.0 - 6.0).max(0.0);
                }
                if lx + tw + pad * 2.0 > b.size.width {
                    lx = b.size.width - tw - pad * 2.0;
                }
                self.label(c, &label, lx, ly, scale, pad);
            }
            _ => {
                CGContext::fill_rect(c, full);
                let hint = &self.ivars().hint;
                if !hint.is_empty() {
                    let scale = 2;
                    let tw = font::text_width(hint, scale) as f64;
                    let pad = 8.0;
                    let lx = (b.size.width - tw - pad * 2.0) / 2.0;
                    self.label(c, hint, lx, 40.0, scale, pad);
                }
            }
        }
    }

    fn label(&self, c: Option<&CGContext>, text: &str, x: f64, y: f64, scale: u32, pad: f64) {
        let tw = font::text_width(text, scale) as f64;
        let th = (font::GLYPH_H * scale) as f64;
        CGContext::set_gray_fill_color(c, 0.0, 0.75);
        CGContext::fill_rect(c, cg(x, y, tw + pad * 2.0, th + pad * 2.0));
        CGContext::set_gray_fill_color(c, 1.0, 1.0);
        CGContext::begin_path(c);
        font::for_each_pixel(text, (x + pad) as i32, (y + pad) as i32, scale, |px, py, s| {
            CGContext::add_rect(c, cg(px as f64, py as f64, s as f64, s as f64));
        });
        CGContext::fill_path(c);
    }
}

fn cg(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w.max(0.0), h.max(0.0)))
}

fn union(a: NSRect, b: NSRect) -> NSRect {
    let x0 = a.origin.x.min(b.origin.x);
    let y0 = a.origin.y.min(b.origin.y);
    let x1 = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    NSRect::new(NSPoint::new(x0, y0), objc2_foundation::NSSize::new(x1 - x0, y1 - y0))
}

define_class!(
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapAIOverlayWindow"]
    struct OverlayWindow;

    impl OverlayWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            false
        }
    }
);

pub struct Overlay {
    window: Retained<OverlayWindow>,
    previous_app: Option<Retained<NSRunningApplication>>,
}

impl Overlay {
    pub fn show(mtm: MainThreadMarker, display: &Display, frozen: &CGImage, hint: &str, done: DoneFn) -> Self {
        let frame = display.ns_frame;
        let bounds = NSRect::new(NSPoint::new(0.0, 0.0), frame.size);

        let window: Retained<OverlayWindow> = unsafe {
            let this = OverlayWindow::alloc(mtm).set_ivars(());
            msg_send![
                super(this),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Borderless,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setLevel(NSScreenSaverWindowLevel + 1);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary,
        );
        window.setAnimationBehavior(NSWindowAnimationBehavior::None);
        window.setAcceptsMouseMovedEvents(true);
        window.setOpaque(true);
        window.setHasShadow(false);
        window.setBackgroundColor(Some(&NSColor::blackColor()));

        let content = window.contentView().expect("content view");
        content.setWantsLayer(true);

        let image_view = NSImageView::initWithFrame(NSImageView::alloc(mtm), bounds);
        image_view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
        image_view.setEditable(false);
        image_view.setAnimates(false);
        let image = NSImage::initWithCGImage_size(NSImage::alloc(), frozen, bounds.size);
        image_view.setImage(Some(&image));
        content.addSubview(&image_view);

        let selector = SelectorView::new(mtm, bounds, hint.to_string(), done);
        content.addSubview(&selector);

        let previous_app = NSWorkspace::sharedWorkspace().frontmostApplication();
        window.makeKeyAndOrderFront(None);
        window.makeFirstResponder(Some(&selector));
        let app = NSApplication::sharedApplication(mtm);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        NSCursor::crosshairCursor().set();

        Self { window, previous_app }
    }

    pub fn close(self) {
        self.window.orderOut(None);
        self.window.close();
        NSCursor::arrowCursor().set();
        if let Some(app) = self.previous_app {
            app.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    }
}
