//! User feedback: notification banners and sounds (fire-and-forget).
//!
//! Banners go through UserNotifications when macOS lets us (bundled app signed
//! with an Apple-issued certificate): the click then reaches our delegate and
//! opens the capture. Otherwise the daemon shows its own floating toast
//! ([`crate::toast`]) with the same behaviour. Shelling out to `osascript` posts
//! the banner as Script Editor (clicking it opens Script Editor), so that path
//! is only used by oneshot runs, which exit before a toast could be seen.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AllocAnyThread, MainThreadMarker};
use objc2_foundation::{NSArray, NSBundle, NSDate, NSError, NSRunLoop, NSSet, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationAction,
    UNNotificationActionOptions, UNNotificationCategory, UNNotificationCategoryOptions,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

use crate::config::NotifyConfig;

/// Native banners are usable: we are a bundled app and authorization was granted.
static NATIVE: AtomicBool = AtomicBool::new(false);
/// Requests handed to the notification center that have not been acknowledged yet.
static PENDING: AtomicUsize = AtomicUsize::new(0);
/// Long-running daemon: an in-app toast can stay on screen after a capture.
static DAEMON: AtomicBool = AtomicBool::new(false);

/// Category for banners that point at a capture on disk. Clicking the banner
/// opens the file with its default app (Preview / QuickTime); the "Options"
/// menu offers to reveal it in Finder instead.
const CATEGORY_CAPTURE: &str = "dev.snapai.capture";
const ACTION_REVEAL: &str = "dev.snapai.reveal";

thread_local! {
    static DELEGATE: RefCell<Option<Retained<NotificationDelegate>>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SnapAINotificationDelegate"]
    struct NotificationDelegate;

    unsafe impl NSObjectProtocol for NotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            handler: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            handler.call((
                UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,
            ));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            handler: &DynBlock<dyn Fn()>,
        ) {
            let path = PathBuf::from(response.notification().request().identifier().to_string());
            if path.is_absolute() && path.exists() {
                if response.actionIdentifier().to_string() == ACTION_REVEAL {
                    reveal_in_finder(&path);
                } else {
                    open(&path);
                }
            }
            handler.call(());
        }
    }
);

impl NotificationDelegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

/// Attach the delegate and ask for notification authorization once. Must run on
/// the main thread before the app finishes launching, otherwise macOS drops the
/// click that relaunched us.
pub fn init(_mtm: MainThreadMarker, daemon: bool) {
    DAEMON.store(daemon, Ordering::SeqCst);
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        log::info!("not running from an app bundle; using in-app banners");
        return;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let delegate = NotificationDelegate::new();
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    DELEGATE.with(|d| *d.borrow_mut() = Some(delegate));

    let reveal = UNNotificationAction::actionWithIdentifier_title_options(
        &NSString::from_str(ACTION_REVEAL),
        &NSString::from_str("Open in Finder"),
        UNNotificationActionOptions::empty(),
    );
    let category = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str(CATEGORY_CAPTURE),
        &NSArray::from_slice(&[&*reveal]),
        &NSArray::new(),
        UNNotificationCategoryOptions::empty(),
    );
    center.setNotificationCategories(&NSSet::from_slice(&[&*category]));

    NATIVE.store(true, Ordering::SeqCst);
    let done = RcBlock::new(|granted: Bool, err: *mut NSError| {
        if !granted.as_bool() {
            NATIVE.store(false, Ordering::SeqCst);
            log::info!("native notifications unavailable (needs an Apple-issued signing certificate); using in-app banners");
        }
        if !err.is_null() {
            log::warn!("notification authorization: {}", unsafe { &*err });
        }
    });
    // Sound is played by us (afplay), so only the alert is requested.
    center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &done);
}

/// Show a banner. Clicking it opens `target` (the capture that was just made).
pub fn banner(cfg: &NotifyConfig, title: &str, body: &str, target: Option<&Path>) {
    if !cfg.banner {
        return;
    }
    if NATIVE.load(Ordering::SeqCst) && post_native(title, body, target) {
        return;
    }
    if DAEMON.load(Ordering::SeqCst) {
        if let Some(mtm) = MainThreadMarker::new() {
            crate::toast::show(mtm, title, body, target);
            return;
        }
    }
    post_osascript(title, body);
}

/// The notification identifier doubles as the click target: capture paths are
/// unique per timestamp, so they never collapse two banners into one.
fn post_native(title: &str, body: &str, target: Option<&Path>) -> bool {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let id = match target {
        Some(p) => p.display().to_string(),
        None => format!("snapai-{}", SEQ.fetch_add(1, Ordering::Relaxed)),
    };

    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    if target.is_some() {
        content.setCategoryIdentifier(&NSString::from_str(CATEGORY_CAPTURE));
    }
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&id),
        &content,
        None,
    );

    PENDING.fetch_add(1, Ordering::SeqCst);
    let (title, body) = (title.to_string(), body.to_string());
    let target = target.map(Path::to_path_buf);
    let done = RcBlock::new(move |err: *mut NSError| {
        if !err.is_null() {
            log::warn!("notification rejected: {}", unsafe { &*err });
            NATIVE.store(false, Ordering::SeqCst);
            match MainThreadMarker::new() {
                Some(mtm) if DAEMON.load(Ordering::SeqCst) => crate::toast::show(mtm, &title, &body, target.as_deref()),
                _ => post_osascript(&title, &body),
            }
        }
        PENDING.fetch_sub(1, Ordering::SeqCst);
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&request, Some(&done));
    true
}

fn post_osascript(title: &str, body: &str) {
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

/// Give the notification center a moment to accept queued banners before a
/// oneshot run tears the process down.
pub fn flush() {
    if PENDING.load(Ordering::SeqCst) == 0 {
        return;
    }
    let Some(_mtm) = MainThreadMarker::new() else { return };
    let run_loop = NSRunLoop::currentRunLoop();
    let deadline = Instant::now() + Duration::from_millis(500);
    while PENDING.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        run_loop.runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
    }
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

pub fn reveal_in_finder(path: &std::path::Path) {
    let _ = Command::new("open").arg("-R").arg(path).spawn();
}

pub fn open(path: &std::path::Path) {
    let _ = Command::new("open").arg(path).spawn();
}

pub fn open_url(url: &str) {
    let _ = Command::new("open").arg(url).spawn();
}
