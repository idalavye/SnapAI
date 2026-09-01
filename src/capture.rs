//! ScreenCaptureKit still-image capture.

use std::sync::Mutex;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AllocAnyThread;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent,
    SCStreamConfiguration, SCWindow,
};

use crate::display::Display;
use crate::util::SendRetained;

pub type ImageResult = Result<CFRetained<CGImage>, String>;

fn err_string(err: *mut NSError) -> String {
    if err.is_null() {
        return "unknown error".into();
    }
    unsafe { (*err).localizedDescription().to_string() }
}

/// Asynchronously fetch the shareable content snapshot (displays + on-screen windows).
pub fn fetch_shareable(
    cb: impl FnOnce(Result<SendRetained<SCShareableContent>, String>) + Send + 'static,
) {
    let cb = Mutex::new(Some(cb));
    let block = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
        let res = if content.is_null() {
            Err(err_string(err))
        } else {
            match unsafe { Retained::retain(content) } {
                Some(c) => Ok(SendRetained(c)),
                None => Err("null shareable content".into()),
            }
        };
        if let Some(cb) = cb.lock().unwrap().take() {
            cb(res);
        }
    });
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &block,
        );
    }
}

pub fn find_display(content: &SCShareableContent, id: u32) -> Option<Retained<SCDisplay>> {
    unsafe {
        content
            .displays()
            .iter()
            .find(|d| d.displayID() == id)
            .map(|d| d.clone())
    }
}

fn run_screenshot(
    filter: &SCContentFilter,
    cfg: &SCStreamConfiguration,
    cb: impl FnOnce(ImageResult) + Send + 'static,
) {
    let cb = Mutex::new(Some(cb));
    let block = RcBlock::new(move |img: *mut CGImage, err: *mut NSError| {
        let res = match std::ptr::NonNull::new(img) {
            Some(p) => Ok(unsafe { CFRetained::retain(p) }),
            None => Err(err_string(err)),
        };
        if let Some(cb) = cb.lock().unwrap().take() {
            cb(res);
        }
    });
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            filter,
            cfg,
            Some(&block),
        );
    }
}

/// Capture a whole display at native pixel resolution.
pub fn capture_display(
    content: &SCShareableContent,
    display: &Display,
    show_cursor: bool,
    cb: impl FnOnce(ImageResult) + Send + 'static,
) -> Result<(), String> {
    let sc_display = find_display(content, display.id).ok_or("display not in shareable content")?;
    unsafe {
        let filter = SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &sc_display,
            &NSArray::<SCWindow>::new(),
        );
        let cfg = SCStreamConfiguration::new();
        cfg.setWidth(display.pixel_w);
        cfg.setHeight(display.pixel_h);
        cfg.setShowsCursor(show_cursor);
        cfg.setScalesToFit(false);
        cfg.setCaptureResolution(SCCaptureResolutionType::Best);
        run_screenshot(&filter, &cfg, cb);
    }
    Ok(())
}

/// Capture a single window (no shadow) at `scale` px per point.
pub fn capture_window(
    window: &SCWindow,
    scale: f64,
    show_cursor: bool,
    cb: impl FnOnce(ImageResult) + Send + 'static,
) {
    unsafe {
        let frame = window.frame();
        let filter = SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), window);
        let cfg = SCStreamConfiguration::new();
        cfg.setWidth((frame.size.width * scale).round().max(1.0) as usize);
        cfg.setHeight((frame.size.height * scale).round().max(1.0) as usize);
        cfg.setShowsCursor(show_cursor);
        cfg.setScalesToFit(false);
        cfg.setIgnoreShadowsSingleWindow(true);
        cfg.setCaptureResolution(SCCaptureResolutionType::Best);
        run_screenshot(&filter, &cfg, cb);
    }
}

/// Topmost normal window under `p` (global CG coordinates), excluding our own process.
pub fn window_at_point(content: &SCShareableContent, p: CGPoint) -> Option<Retained<SCWindow>> {
    let me = std::process::id() as i32;
    unsafe {
        for w in content.windows().iter() {
            if w.windowLayer() != 0 || !w.isOnScreen() {
                continue;
            }
            let f: CGRect = w.frame();
            if f.size.width < 40.0 || f.size.height < 40.0 {
                continue;
            }
            if let Some(app) = w.owningApplication() {
                if app.processID() == me {
                    continue;
                }
            } else {
                continue;
            }
            if p.x >= f.origin.x
                && p.y >= f.origin.y
                && p.x < f.origin.x + f.size.width
                && p.y < f.origin.y + f.size.height
            {
                return Some(w.clone());
            }
        }
    }
    None
}

/// Crop a CGImage (pixel coordinates, top-left origin).
pub fn crop_cgimage(img: &CGImage, x: f64, y: f64, w: f64, h: f64) -> Option<CFRetained<CGImage>> {
    let rect = CGRect::new(CGPoint::new(x, y), objc2_core_foundation::CGSize::new(w, h));
    CGImage::with_image_in_rect(Some(img), rect)
}
