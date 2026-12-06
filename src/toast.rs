//! In-app capture banner ("toast"): a small card in the bottom-right corner of
//! the main screen, shown after a capture when native notifications are
//! unavailable.
//!
//! macOS only lets apps signed with an Apple-issued certificate post native
//! notifications; ad-hoc or self-signed builds get "Notifications are not
//! allowed for this application". Shelling out to `osascript` posts the banner
//! as Script Editor, and clicking it opens Script Editor. This panel needs no
//! permission at all: clicking it opens the capture with its default app
//! (Preview / QuickTime) and the Finder button reveals it. It slides in from
//! the right edge and fades out when dismissed.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{
    define_class, msg_send, sel, AllocAnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly,
    Message,
};
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSApplication, NSBackingStoreType, NSBezelStyle,
    NSBezierPath, NSButton, NSColor, NSControlSize, NSEvent, NSFont, NSImage, NSImageScaling, NSImageView,
    NSLineBreakMode, NSPanel, NSScreen, NSStatusWindowLevel, NSTextField, NSView, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSTimer};

// Card geometry (flipped coordinates: origin top-left).
const WIDTH: f64 = 236.0;
const PAD: f64 = 12.0;
const RADIUS: f64 = 16.0;
const THUMB_H: f64 = 132.0;
const THUMB_RADIUS: f64 = 8.0;
const TITLE_Y: f64 = PAD + THUMB_H + 10.0;
const BODY_Y: f64 = TITLE_Y + 20.0;
const BUTTON_Y: f64 = BODY_Y + 34.0;
const BUTTON_W: f64 = 66.0;
const BUTTON_H: f64 = 22.0;
const HEIGHT: f64 = BUTTON_Y + BUTTON_H + PAD;
const MARGIN: f64 = 16.0;
/// Close button: a dark circle with an × over the thumbnail's top-right corner.
const CLOSE: f64 = 22.0;
const CLOSE_INSET: f64 = 6.0;

const DISMISS_SECS: f64 = 7.0;
const SLIDE: f64 = 32.0;
const IN_SECS: f64 = 0.32;
const OUT_SECS: f64 = 0.22;

struct ToastIvars {
    /// Capture to open on click; `None` for informational banners.
    target: Option<PathBuf>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapAIToastView"]
    #[ivars = ToastIvars]
    struct ToastView;

    impl ToastView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let bounds = self.bounds();
            let inset = NSRect::new(
                NSPoint::new(bounds.origin.x + 0.5, bounds.origin.y + 0.5),
                NSSize::new(bounds.size.width - 1.0, bounds.size.height - 1.0),
            );
            let card = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(inset, RADIUS, RADIUS);
            NSColor::windowBackgroundColor().colorWithAlphaComponent(0.97).set();
            card.fill();
            NSColor::separatorColor().set();
            card.setLineWidth(1.0);
            card.stroke();

            // Backdrop behind the (letterboxed) thumbnail.
            let well = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                thumb_frame(),
                THUMB_RADIUS,
                THUMB_RADIUS,
            );
            NSColor::quaternaryLabelColor().set();
            well.fill();
        }

        /// Labels and the thumbnail are NSControls and would swallow clicks;
        /// route everything except the Finder button to this view.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            match hit {
                Some(v) if v.isKindOfClass(NSButton::class()) => Some(v),
                Some(_) => Some(Retained::into_super(self.retain())),
                None => None,
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            if let Some(p) = &self.ivars().target {
                crate::notify::open(p);
            }
            dismiss();
        }

        #[unsafe(method(close:))]
        fn close(&self, _sender: Option<&AnyObject>) {
            dismiss();
        }

        #[unsafe(method(reveal:))]
        fn reveal(&self, _sender: Option<&AnyObject>) {
            if let Some(p) = &self.ivars().target {
                crate::notify::reveal_in_finder(p);
            }
            dismiss();
        }
    }
);

impl ToastView {
    fn new(mtm: MainThreadMarker, frame: NSRect, target: Option<PathBuf>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ToastIvars { target });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

fn thumb_frame() -> NSRect {
    NSRect::new(NSPoint::new(PAD, PAD), NSSize::new(WIDTH - 2.0 * PAD, THUMB_H))
}

thread_local! {
    static CURRENT: RefCell<Option<Retained<NSPanel>>> = const { RefCell::new(None) };
}
/// Generation counter so a stale dismiss timer never closes a newer toast.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Show (or replace) the toast. `target` is the capture the banner refers to.
pub fn show(mtm: MainThreadMarker, title: &str, body: &str, target: Option<&Path>) {
    dismiss();
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;

    let Some(screen) = NSScreen::mainScreen(mtm) else { return };
    let visible = screen.visibleFrame();
    // Bottom-right, above the Dock (visibleFrame excludes it).
    let final_frame = NSRect::new(
        NSPoint::new(visible.origin.x + visible.size.width - WIDTH - MARGIN, visible.origin.y + MARGIN),
        NSSize::new(WIDTH, HEIGHT),
    );
    let start_frame = NSRect::new(
        NSPoint::new(final_frame.origin.x + SLIDE, final_frame.origin.y),
        final_frame.size,
    );
    let bounds = NSRect::new(NSPoint::new(0.0, 0.0), final_frame.size);

    let panel: Retained<NSPanel> = unsafe {
        msg_send![
            NSPanel::alloc(mtm),
            initWithContentRect: start_frame,
            styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setLevel(NSStatusWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setHidesOnDeactivate(false);
    panel.setOpaque(false);
    panel.setHasShadow(true);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setAlphaValue(0.0);

    let view = ToastView::new(mtm, bounds, target.map(Path::to_path_buf));

    // Thumbnail of the capture (falls back to the app icon).
    let thumb = NSImageView::initWithFrame(NSImageView::alloc(mtm), thumb_frame());
    thumb.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    thumb.setEditable(false);
    thumb.setAnimates(false);
    thumb.setWantsLayer(true);
    let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&*thumb, layer] };
    if let Some(layer) = layer {
        unsafe {
            let _: () = msg_send![&*layer, setCornerRadius: THUMB_RADIUS];
            let _: () = msg_send![&*layer, setMasksToBounds: true];
        }
    }
    let image = target
        .and_then(|p| NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(&p.to_string_lossy())))
        .filter(|img| img.size().width > 0.0)
        .or_else(|| NSApplication::sharedApplication(mtm).applicationIconImage());
    thumb.setImage(image.as_deref());
    view.addSubview(&thumb);

    view.addSubview(&close_button(mtm, &view));

    let text_w = WIDTH - 2.0 * PAD;

    let title_label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
    title_label.setFrame(NSRect::new(NSPoint::new(PAD, TITLE_Y), NSSize::new(text_w, 18.0)));
    title_label.setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
    title_label.setTextColor(Some(&NSColor::labelColor()));
    title_label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    view.addSubview(&title_label);

    let body_label = NSTextField::labelWithString(&NSString::from_str(body), mtm);
    body_label.setFrame(NSRect::new(NSPoint::new(PAD, BODY_Y), NSSize::new(text_w, 30.0)));
    body_label.setFont(Some(&NSFont::systemFontOfSize(11.0)));
    body_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    body_label.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
    body_label.setMaximumNumberOfLines(2);
    view.addSubview(&body_label);

    if target.is_some() {
        let hint = NSTextField::labelWithString(&NSString::from_str("Click to open"), mtm);
        hint.setFrame(NSRect::new(
            NSPoint::new(PAD, BUTTON_Y + 4.0),
            NSSize::new(text_w - BUTTON_W - 8.0, 14.0),
        ));
        hint.setFont(Some(&NSFont::systemFontOfSize(10.0)));
        hint.setTextColor(Some(&NSColor::tertiaryLabelColor()));
        view.addSubview(&hint);

        let button = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str("Finder"),
                Some(&view),
                Some(sel!(reveal:)),
                mtm,
            )
        };
        button.setBezelStyle(NSBezelStyle::AccessoryBarAction);
        button.setControlSize(NSControlSize::Small);
        button.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        button.setFrame(NSRect::new(
            NSPoint::new(WIDTH - PAD - BUTTON_W, BUTTON_Y),
            NSSize::new(BUTTON_W, BUTTON_H),
        ));
        view.addSubview(&button);
    }

    panel.setContentView(Some(&view));
    panel.orderFrontRegardless();
    animate(&panel, final_frame, 1.0, IN_SECS, None);
    CURRENT.with(|c| *c.borrow_mut() = Some(panel));

    let block = RcBlock::new(move |_timer: NonNull<NSTimer>| {
        if GENERATION.load(Ordering::SeqCst) == generation {
            dismiss();
        }
    });
    let _ = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(DISMISS_SECS, false, &block) };
}

/// The × that dismisses the toast without opening anything.
fn close_button(mtm: MainThreadMarker, view: &ToastView) -> Retained<NSButton> {
    let frame = NSRect::new(
        NSPoint::new(WIDTH - PAD - CLOSE_INSET - CLOSE, PAD + CLOSE_INSET),
        NSSize::new(CLOSE, CLOSE),
    );
    let button = NSButton::initWithFrame(NSButton::alloc(mtm), frame);
    button.setBordered(false);
    button.setTitle(&NSString::from_str(""));
    unsafe {
        button.setTarget(Some(view));
        button.setAction(Some(sel!(close:)));
    }
    button.setToolTip(Some(&NSString::from_str("Close")));
    if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("xmark"),
        Some(&NSString::from_str("Close")),
    ) {
        image.setSize(NSSize::new(9.0, 9.0));
        button.setImage(Some(&image));
    }
    button.setImageScaling(NSImageScaling::ScaleNone);
    button.setContentTintColor(Some(&NSColor::whiteColor()));
    button.setWantsLayer(true);
    let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&*button, layer] };
    if let Some(layer) = layer {
        let fill = NSColor::blackColor().colorWithAlphaComponent(0.55).CGColor();
        unsafe {
            let _: () = msg_send![&*layer, setCornerRadius: CLOSE / 2.0];
            let _: () = msg_send![&*layer, setBackgroundColor: &*fill];
        }
    }
    button
}

/// Hide the current toast, if any (slides out to the right while fading).
pub fn dismiss() {
    if let Some(panel) = CURRENT.with(|c| c.borrow_mut().take()) {
        let mut out = panel.frame();
        out.origin.x += SLIDE;
        let closing = panel.clone();
        let done = RcBlock::new(move || {
            closing.orderOut(None);
            closing.close();
        });
        animate(&panel, out, 0.0, OUT_SECS, Some(&done));
    }
}

fn animate(
    panel: &NSPanel,
    frame: NSRect,
    alpha: f64,
    duration: f64,
    completion: Option<&RcBlock<dyn Fn()>>,
) {
    let changes = RcBlock::new(|ctx: NonNull<NSAnimationContext>| {
        unsafe { ctx.as_ref() }.setDuration(duration);
        let proxy = panel.animator();
        proxy.setAlphaValue(alpha);
        proxy.setFrame_display(frame, true);
    });
    NSAnimationContext::runAnimationGroup_completionHandler(&changes, completion.map(|b| &**b));
}
