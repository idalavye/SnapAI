//! Main-thread application state machine. Everything cross-thread arrives as an
//! `Event` posted onto the main dispatch queue.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{CGImage, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_screen_capture_kit::SCShareableContent;

use crate::capture::{self, ImageResult};
use crate::clipboard::{self, ClipMode};
use crate::config::Config;
use crate::display::{self, Display};
use crate::hotkeys::{Hotkeys, Press};
use crate::image::{self, PngOpts, Rgba};
use crate::ipc;
use crate::notify;
use crate::overlay::{Overlay, OverlayResult, Selection};
use crate::record::{RecordOptions, RecordResult, Recorder};
use crate::shortcuts;
use crate::tray::Tray;
use crate::update;
use crate::util::{timestamp, SendRetained};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ShotRegion,
    ShotScreen,
    ShotWindow,
    RecToggle,
    RecStart,
    RecStop,
    Quit,
    UpdateCheck,
    UpdateInstall,
}

impl Action {
    pub fn parse(cmd: &str) -> Option<Action> {
        let mut it = cmd.split_whitespace();
        match (it.next()?, it.next()) {
            ("shot", None | Some("region")) => Some(Action::ShotRegion),
            ("shot", Some("screen")) => Some(Action::ShotScreen),
            ("shot", Some("window")) => Some(Action::ShotWindow),
            ("rec", None | Some("toggle")) => Some(Action::RecToggle),
            ("rec", Some("start")) => Some(Action::RecStart),
            ("rec", Some("stop")) => Some(Action::RecStop),
            ("quit", _) => Some(Action::Quit),
            ("update", None | Some("check")) => Some(Action::UpdateCheck),
            ("update", Some("install")) => Some(Action::UpdateInstall),
            _ => None,
        }
    }
}

/// Reply channel for an action that came over IPC (or the oneshot CLI).
pub type Reply = Option<mpsc::Sender<String>>;

pub enum Event {
    Action(Action, Reply),
    Hotkey(Press),
    Shareable(Result<SendRetained<SCShareableContent>, String>),
    Frozen(ImageResult),
    Overlay(OverlayResult),
    Captured(ImageResult),
    RecStarted(Result<(), String>),
    RecStopped(Result<RecordResult, String>),
    Tick,
    Update(UpdateEvent),
}

/// What the update thread reports back.
pub enum UpdateEvent {
    /// A check finished. `manual` = the user asked, so say the answer even when it is "up to date".
    Checked { result: Result<Option<update::Release>, String>, manual: bool },
    /// The new version is staged and the swap is waiting for us to quit.
    Staged,
    Failed(String),
}

thread_local! {
    static APP: RefCell<Option<Rc<RefCell<App>>>> = const { RefCell::new(None) };
}

/// Post an event to the main thread (safe from any thread).
pub fn post(ev: Event) {
    let cell = std::sync::Mutex::new(Some(ev));
    DispatchQueue::main().exec_async(move || {
        let Some(ev) = cell.lock().unwrap().take() else { return };
        let app = APP.with(|a| a.borrow().clone());
        if let Some(app) = app {
            App::handle(&app, ev);
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Shot,
    Record,
}

enum Phase {
    Idle,
    FetchingContent { purpose: Purpose, region: bool, window: bool },
    Freezing { purpose: Purpose, display: Display },
    Selecting { purpose: Purpose, display: Display, overlay: Overlay },
    Capturing { display: Display, crop: Option<Selection> },
    Starting,
    Recording(Recorder),
    Stopping,
}

pub struct App {
    mtm: MainThreadMarker,
    cfg: Config,
    oneshot: bool,
    failed: bool,
    phase: Phase,
    reply: Reply,
    queue: Vec<(Action, Reply)>,
    content: Option<SendRetained<SCShareableContent>>,
    tray: Option<Tray>,
    /// A newer release we know of.
    update: Option<update::Release>,
    updating: bool,
    _hotkeys: Option<Hotkeys>,
}

// ---------- lifecycle ----------

pub fn ensure_permission() -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static REQUESTED: AtomicBool = AtomicBool::new(false);

    if CGPreflightScreenCaptureAccess() {
        return true;
    }
    // Ask TCC at most once per process: every CGRequestScreenCaptureAccess
    // call re-posts the "allow in System Settings" notification, and the
    // preflight result is cached per process anyway, so a grant only takes
    // effect after SnapAI is relaunched.
    if REQUESTED.swap(true, Ordering::SeqCst) {
        log::warn!("screen recording permission still denied (grant, then quit and reopen SnapAI)");
        return false;
    }
    log::warn!("screen recording permission missing; requesting once");
    CGRequestScreenCaptureAccess()
}

/// Run the AppKit event loop. In oneshot mode `initial` is executed and the
/// process exits when it completes; otherwise the daemon (tray, hotkeys, IPC)
/// is set up.
pub fn run(cfg: Config, initial: Option<Action>, oneshot: bool) -> Result<()> {
    let mtm = MainThreadMarker::new().expect("must run on main thread");
    let ns_app = NSApplication::sharedApplication(mtm);
    ns_app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    notify::init(mtm, !oneshot);

    let app = Rc::new(RefCell::new(App {
        mtm,
        cfg,
        oneshot,
        failed: false,
        phase: Phase::Idle,
        reply: None,
        queue: Vec::new(),
        content: None,
        tray: None,
        update: None,
        updating: false,
        _hotkeys: None,
    }));
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    if !oneshot {
        {
            let mut a = app.borrow_mut();
            let tray = Tray::build(&a.cfg, |id| {
                let action = match id.as_str() {
                    "region" => Some(Action::ShotRegion),
                    "screen" => Some(Action::ShotScreen),
                    "window" => Some(Action::ShotWindow),
                    "rec" => Some(Action::RecToggle),
                    "quit" => Some(Action::Quit),
                    "update" => Some(Action::UpdateInstall),
                    "open_dir" => {
                        notify::open(&Config::load().unwrap_or_default().output_dir());
                        None
                    }
                    "open_cfg" => {
                        if let Ok(p) = Config::ensure_file() {
                            notify::open(&p);
                        }
                        None
                    }
                    _ => None,
                };
                if let Some(a) = action {
                    post(Event::Action(a, None));
                }
            })?;
            a.tray = Some(tray);
            let hk = Hotkeys::register(&a.cfg.hotkeys, |press| post(Event::Hotkey(press)))?;
            a._hotkeys = Some(hk);
        }
        ipc::serve(|cmd, tx| match cmd.as_str() {
            "ping" => {
                let _ = tx.send("ok pong".into());
            }
            other => match Action::parse(other) {
                Some(a) => post(Event::Action(a, Some(tx))),
                None => {
                    let _ = tx.send(format!("err unknown command: {other}"));
                }
            },
        })?;
        log::info!("snapai daemon ready");
        App::start_updates(&app);
    }

    if let Some(a) = initial {
        post(Event::Action(a, None));
    }
    // Pre-warm shareable content so the first capture is instant.
    App::refresh_content();

    ns_app.run();
    Ok(())
}

impl App {
    fn refresh_content() {
        capture::fetch_shareable(|r| post(Event::Shareable(r)));
    }

    fn handle(app: &Rc<RefCell<App>>, ev: Event) {
        let mut a = app.borrow_mut();
        match ev {
            Event::Action(action, reply) => a.on_action(action, reply),
            Event::Hotkey(press) => a.on_hotkey(press),
            Event::Shareable(r) => a.on_shareable(r),
            Event::Frozen(r) => a.on_frozen(r),
            Event::Overlay(r) => a.on_overlay(r),
            Event::Captured(r) => a.on_captured(r),
            Event::RecStarted(r) => a.on_rec_started(r),
            Event::RecStopped(r) => a.on_rec_stopped(r),
            Event::Tick => a.on_tick(),
            Event::Update(u) => a.on_update(u),
        }
    }

    fn busy(&self) -> bool {
        !matches!(self.phase, Phase::Idle | Phase::Recording(_))
    }

    fn reply(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        if let Some(tx) = self.reply.take() {
            let _ = tx.send(msg.clone());
        }
        if self.oneshot {
            if msg.starts_with("ok") {
                println!("{msg}");
            } else {
                eprintln!("{msg}");
            }
        }
        log::info!("{msg}");
    }

    fn fail(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        notify::banner(&self.cfg.notify, "SnapAI", &msg, None);
        self.failed = true;
        self.reply(format!("err {msg}"));
        self.finish_action();
    }

    /// Called whenever an action completes: go idle, drain queue, exit if oneshot.
    fn finish_action(&mut self) {
        if !matches!(self.phase, Phase::Recording(_)) {
            self.phase = Phase::Idle;
        }
        if self.oneshot && !matches!(self.phase, Phase::Recording(_)) {
            self.exit();
            return;
        }
        if !self.queue.is_empty() {
            let (action, reply) = self.queue.remove(0);
            self.on_action(action, reply);
        }
    }

    fn exit(&mut self) {
        ipc::cleanup();
        if self.oneshot {
            notify::flush();
            // terminate() always exits 0; the CLI must report failures.
            std::process::exit(if self.failed { 1 } else { 0 });
        }
        NSApplication::sharedApplication(self.mtm).terminate(None);
    }

    // ---------- actions ----------

    /// A hotkey press. While macOS still owns the same keys it has just
    /// started its own capture, which takes the drag and copies nothing;
    /// SnapAI's frozen overlay on top of it would never get a selection and
    /// stay on screen. So an overlay action says how to hand the keys over
    /// instead. Instant actions (screen, window, stopping a recording) still
    /// run: both captures finish, SnapAI's lands on the clipboard.
    fn on_hotkey(&mut self, press: Press) {
        let opens_overlay = match press.action {
            Action::ShotRegion => true,
            Action::RecToggle => !matches!(self.phase, Phase::Recording(_)),
            _ => false,
        };
        if opens_overlay {
            if let Some(owner) = shortcuts::system_owner(&press.hotkey) {
                log::warn!(
                    "{}: macOS shortcut \"{owner}\" took this keystroke; run {}",
                    press.spec,
                    shortcuts::FIX
                );
                notify::banner(
                    &self.cfg.notify,
                    &format!("macOS took {}", press.spec),
                    &format!("Hand it over: {}", shortcuts::FIX),
                    None,
                );
                return;
            }
        }
        self.on_action(press.action, None);
    }

    fn on_action(&mut self, action: Action, reply: Reply) {
        if action == Action::Quit {
            if let Some(tx) = reply {
                let _ = tx.send("ok bye".into());
            }
            self.exit();
            return;
        }
        match action {
            Action::UpdateCheck => return self.update_check(reply, true),
            Action::UpdateInstall => return self.update_install(reply),
            _ => {}
        }
        if self.busy() {
            if action == Action::RecStop {
                // Ignore; stop only applies when recording.
                if let Some(tx) = reply {
                    let _ = tx.send("err busy".into());
                }
                return;
            }
            self.queue.push((action, reply));
            return;
        }
        let recording = matches!(self.phase, Phase::Recording(_));
        match action {
            Action::RecToggle => {
                if recording {
                    self.reply = reply;
                    self.stop_recording();
                } else {
                    self.reply = reply;
                    self.begin(Purpose::Record, true, false);
                }
            }
            Action::RecStart => {
                if recording {
                    if let Some(tx) = reply {
                        let _ = tx.send("err already recording".into());
                    }
                } else {
                    self.reply = reply;
                    self.begin(Purpose::Record, true, false);
                }
            }
            Action::RecStop => {
                if recording {
                    self.reply = reply;
                    self.stop_recording();
                } else if let Some(tx) = reply {
                    let _ = tx.send("err not recording".into());
                }
            }
            Action::ShotRegion | Action::ShotScreen | Action::ShotWindow => {
                if recording {
                    // Screenshots while recording are fine but the overlay would
                    // be captured; allow screen/window only.
                }
                self.reply = reply;
                self.begin(
                    Purpose::Shot,
                    action == Action::ShotRegion,
                    action == Action::ShotWindow,
                );
            }
            Action::Quit | Action::UpdateCheck | Action::UpdateInstall => unreachable!(),
        }
    }

    // ---------- updates ----------

    /// Daemon start: tidy up, show "What's new" once after an update, and schedule the daily check.
    fn start_updates(app: &Rc<RefCell<App>>) {
        if !update::is_released_app() {
            return;
        }
        update::clean_leftovers();
        let mut state = update::State::load();
        let auto = app.borrow().cfg.updates.auto;
        if state.last_seen.as_deref() != Some(update::CURRENT) {
            if state.last_seen.is_some() {
                if let Some(notes) = update::whats_new(update::CURRENT) {
                    let a = app.borrow();
                    notify::banner(&a.cfg.notify, &format!("SnapAI {} — what's new", update::CURRENT), &notes, None);
                }
            }
            state.last_seen = Some(update::CURRENT.to_string());
            state.save();
        }
        if !auto {
            return;
        }
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(20));
            loop {
                let wait = update::State::load().due_in(update::now());
                if wait > 0 {
                    std::thread::sleep(std::time::Duration::from_secs(wait as u64));
                }
                let result = update::check().map_err(|e| format!("{e:#}"));
                let mut s = update::State::load();
                s.last_check = update::now();
                s.save();
                post(Event::Update(UpdateEvent::Checked { result, manual: false }));
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
        });
    }

    fn update_check(&mut self, reply: Reply, manual: bool) {
        let tx = reply;
        std::thread::spawn(move || {
            let result = update::check().map_err(|e| format!("{e:#}"));
            let msg = match &result {
                Ok(Some(r)) => format!("ok {} is available (running {})", r.version, update::CURRENT),
                Ok(None) => format!("ok up to date ({})", update::CURRENT),
                Err(e) => format!("err {e}"),
            };
            if let Some(tx) = tx {
                let _ = tx.send(msg);
            }
            post(Event::Update(UpdateEvent::Checked { result, manual }));
        });
    }

    /// The tray item and `snapai update --install`: look up the new version if we do not know one yet, then install it.
    fn update_install(&mut self, reply: Reply) {
        if self.updating {
            if let Some(tx) = reply {
                let _ = tx.send("err already updating".into());
            }
            return;
        }
        if matches!(self.phase, Phase::Recording(_)) || self.busy() {
            let msg = "SnapAI is capturing; update when it is done";
            notify::banner(&self.cfg.notify, "SnapAI", msg, None);
            if let Some(tx) = reply {
                let _ = tx.send(format!("err {msg}"));
            }
            return;
        }
        let Some(release) = self.update.clone() else {
            // Nothing known yet: this click is a check.
            return self.update_check(reply, true);
        };
        if let Some(why) = update::cannot_install() {
            notify::banner(
                &self.cfg.notify,
                "SnapAI can't update itself",
                &format!("{why}. Opening the release page."),
                None,
            );
            notify::open_url(&release.page_url);
            if let Some(tx) = reply {
                let _ = tx.send(format!("err {why}"));
            }
            return;
        }
        self.updating = true;
        notify::banner(&self.cfg.notify, "Updating SnapAI", &format!("Downloading {}…", release.version), None);
        if let Some(tx) = reply {
            let _ = tx.send(format!("ok updating to {}", release.version));
        }
        std::thread::spawn(move || match update::install(&release) {
            Ok(()) => post(Event::Update(UpdateEvent::Staged)),
            Err(e) => post(Event::Update(UpdateEvent::Failed(format!("{e:#}")))),
        });
    }

    fn on_update(&mut self, ev: UpdateEvent) {
        match ev {
            UpdateEvent::Checked { result, manual } => match result {
                Ok(Some(release)) => {
                    if let Some(tray) = &self.tray {
                        tray.set_update(Some(&release.version));
                    }
                    let mut state = update::State::load();
                    if manual || state.notified.as_deref() != Some(release.version.as_str()) {
                        let body = if release.notes.is_empty() {
                            "Menu bar → Update and Relaunch".to_string()
                        } else {
                            format!("{}\n\nMenu bar → Update and Relaunch", release.notes)
                        };
                        notify::banner(&self.cfg.notify, &format!("SnapAI {} is available", release.version), &body, None);
                        state.notified = Some(release.version.clone());
                        state.save();
                    }
                    self.update = Some(release);
                }
                Ok(None) => {
                    self.update = None;
                    if let Some(tray) = &self.tray {
                        tray.set_update(None);
                    }
                    if manual {
                        notify::banner(&self.cfg.notify, "SnapAI is up to date", &format!("Version {}", update::CURRENT), None);
                    }
                }
                Err(e) => {
                    log::warn!("update check failed: {e}");
                    if manual {
                        notify::banner(&self.cfg.notify, "Couldn't check for updates", &e, None);
                    }
                }
            },
            UpdateEvent::Staged => {
                log::info!("update staged; quitting so it can be swapped in");
                self.exit();
            }
            UpdateEvent::Failed(e) => {
                self.updating = false;
                log::warn!("update failed: {e}");
                notify::banner(&self.cfg.notify, "Update failed", &e, None);
            }
        }
    }

    fn begin(&mut self, purpose: Purpose, region: bool, window: bool) {
        if !ensure_permission() {
            self.fail("Screen Recording permission denied: enable SnapAI in System Settings → Privacy & Security → Screen & System Audio Recording, then quit and reopen SnapAI (a rebuilt ad-hoc app needs re-granting; see scripts/make-signing-cert.sh)");
            return;
        }
        self.phase = Phase::FetchingContent { purpose, region, window };
        // Always refresh: window list / displays may have changed.
        Self::refresh_content();
    }

    fn on_shareable(&mut self, r: Result<SendRetained<SCShareableContent>, String>) {
        match r {
            Ok(c) => self.content = Some(c),
            Err(e) => {
                if matches!(self.phase, Phase::FetchingContent { .. }) {
                    self.fail(format!("shareable content: {e}"));
                }
                return;
            }
        }
        let Phase::FetchingContent { purpose, region, window } = self.phase else { return };
        let (display, cursor) = display::display_under_cursor(self.mtm);
        let content = self.content.as_ref().unwrap().0.clone();

        if window {
            self.capture_window(&content, cursor, display);
            return;
        }
        if region {
            // Freeze the display first, then show the overlay on top of it.
            self.phase = Phase::Freezing { purpose, display };
            if let Err(e) = capture::capture_display(&content, &display, false, |r| post(Event::Frozen(r))) {
                self.fail(e);
            }
            return;
        }
        match purpose {
            Purpose::Shot => {
                self.phase = Phase::Capturing { display, crop: None };
                let cursor = self.cfg.screenshot.show_cursor;
                if let Err(e) = capture::capture_display(&content, &display, cursor, |r| post(Event::Captured(r))) {
                    self.fail(e);
                }
            }
            Purpose::Record => self.start_recording(display, None),
        }
    }

    fn capture_window(&mut self, content: &SCShareableContent, cursor: CGPoint, display: Display) {
        let Some(win) = capture::window_at_point(content, cursor) else {
            self.fail("no window under cursor");
            return;
        };
        self.phase = Phase::Capturing { display, crop: None };
        let show_cursor = self.cfg.screenshot.show_cursor;
        capture::capture_window(&win, display.scale, show_cursor, |r| post(Event::Captured(r)));
    }

    fn on_frozen(&mut self, r: ImageResult) {
        let Phase::Freezing { purpose, display } = self.phase else { return };
        let frozen = match r {
            Ok(i) => i,
            Err(e) => {
                self.fail(format!("capture: {e}"));
                return;
            }
        };
        let hint = match purpose {
            Purpose::Shot => "Drag to select · Enter = full screen · Esc = cancel",
            Purpose::Record => "Drag to select recording area · Enter = full screen · Esc = cancel",
        };
        let overlay = Overlay::show(self.mtm, &display, &frozen, hint, Box::new(|r| post(Event::Overlay(r))));
        // Keep the frozen image for the region shot so we don't capture the overlay itself.
        FROZEN.with(|f| *f.borrow_mut() = Some(frozen));
        self.phase = Phase::Selecting { purpose, display, overlay };
    }

    fn on_overlay(&mut self, r: OverlayResult) {
        let phase = std::mem::replace(&mut self.phase, Phase::Idle);
        let Phase::Selecting { purpose, display, overlay } = phase else {
            self.phase = phase;
            return;
        };
        overlay.close();
        let frozen = FROZEN.with(|f| f.borrow_mut().take());
        let crop = match r {
            OverlayResult::Cancelled => {
                self.reply("err cancelled");
                self.finish_action();
                return;
            }
            OverlayResult::FullScreen => None,
            OverlayResult::Region(s) => Some(s),
        };
        match purpose {
            Purpose::Shot => {
                self.phase = Phase::Capturing { display, crop };
                if self.cfg.screenshot.show_cursor || frozen.is_none() {
                    // Re-capture (overlay is closed; cursor can be included).
                    let content = self.content.as_ref().unwrap().clone();
                    let cursor = self.cfg.screenshot.show_cursor;
                    // Small delay so the overlay is really gone from the compositor.
                    std::thread::spawn(move || {
                        let content = content; // capture the Send wrapper as a whole
                        std::thread::sleep(Duration::from_millis(60));
                        if let Err(e) =
                            capture::capture_display(&content.0, &display, cursor, |r| post(Event::Captured(r)))
                        {
                            post(Event::Captured(Err(e)));
                        }
                    });
                } else {
                    self.on_captured(Ok(frozen.unwrap()));
                }
            }
            Purpose::Record => self.start_recording(display, crop),
        }
    }

    fn on_captured(&mut self, r: ImageResult) {
        let Phase::Capturing { display, crop } = self.phase else { return };
        let img = match r {
            Ok(i) => i,
            Err(e) => {
                self.fail(format!("capture: {e}"));
                return;
            }
        };
        let img = match crop {
            Some(s) => {
                let sc = display.scale;
                let x = (s.x * sc).round();
                let y = (s.y * sc).round();
                let w = (s.w * sc).round();
                let h = (s.h * sc).round();
                match capture::crop_cgimage(&img, x, y, w, h) {
                    Some(c) => c,
                    None => {
                        self.fail("crop failed");
                        return;
                    }
                }
            }
            None => img,
        };
        match self.save_screenshot(&img) {
            Ok((path, w, h)) => {
                notify::sound(&self.cfg.notify);
                notify::banner(
                    &self.cfg.notify,
                    "Screenshot copied",
                    &format!("{w}×{h} · {}", path.display()),
                    Some(&path),
                );
                self.reply(format!("ok {}", path.display()));
            }
            Err(e) => {
                self.fail(format!("save: {e}"));
                return;
            }
        }
        self.finish_action();
    }

    fn save_screenshot(&self, img: &CGImage) -> Result<(PathBuf, u32, u32)> {
        let t0 = std::time::Instant::now();
        let rgba = Rgba::from_cgimage(img)?;
        let (w, h) = (rgba.width, rgba.height);
        let dir = self.cfg.output_dir();
        let path = dir.join(format!("shot-{}.png", timestamp()));
        let mode = ClipMode::parse(&self.cfg.clipboard.mode);
        let fast = PngOpts { compression: self.cfg.png_fast(), keep_alpha: false };

        // Clipboard first (that's what the user is waiting for), then disk.
        let clip_png = if mode.wants_image() {
            let small = rgba.fit_long_edge(self.cfg.clipboard.max_long_edge, fast_image_resize::FilterType::Lanczos3)?;
            Some(small.encode_png(fast)?)
        } else {
            None
        };
        clipboard::write(clip_png.as_deref(), mode.wants_path().then_some(path.as_path()), None);
        log::info!("clipboard ready in {:?}", t0.elapsed());

        let full = rgba.encode_png(fast)?;
        image::write_file(&path, &full)?;
        log::info!("saved {} in {:?}", path.display(), t0.elapsed());
        Ok((path, w, h))
    }

    // ---------- recording ----------

    fn start_recording(&mut self, display: Display, region: Option<Selection>) {
        let content = self.content.as_ref().unwrap().0.clone();
        let rc = &self.cfg.record;
        let output = self.cfg.output_dir().join(format!("rec-{}.mp4", timestamp()));
        if let Some(p) = output.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let opts = RecordOptions {
            display,
            region,
            fps: rc.fps,
            scale: rc.scale,
            codec: rc.codec.clone(),
            show_cursor: rc.show_cursor,
            keyframe_interval: rc.keyframe_interval_secs,
            max_keyframes: rc.max_keyframes,
            thumb_width: rc.thumb_width,
            output,
        };
        self.phase = Phase::Starting;
        match Recorder::start(&content, opts, |r| post(Event::RecStarted(r))) {
            Ok(rec) => self.phase = Phase::Recording(rec),
            Err(e) => self.fail(format!("record: {e}")),
        }
    }

    fn on_rec_started(&mut self, r: Result<(), String>) {
        if let Err(e) = r {
            self.phase = Phase::Idle;
            self.fail(format!("record: {e}"));
            return;
        }
        notify::sound(&self.cfg.notify);
        let path = match &self.phase {
            Phase::Recording(r) => r.path().display().to_string(),
            _ => String::new(),
        };
        self.reply(format!("ok recording {path}"));
        self.schedule_tick();
        if self.oneshot {
            // The CLI caller handles the duration and stops via signal/timer.
        }
    }

    fn schedule_tick(&self) {
        let cell = std::sync::Mutex::new(Some(()));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1000));
            if cell.lock().unwrap().take().is_some() {
                post(Event::Tick);
            }
        });
    }

    fn on_tick(&mut self) {
        if let Phase::Recording(r) = &self.phase {
            let t = r.elapsed().as_secs_f64();
            if let Some(tray) = &self.tray {
                tray.set_recording(Some(t));
            }
            self.schedule_tick();
        }
    }

    fn stop_recording(&mut self) {
        let phase = std::mem::replace(&mut self.phase, Phase::Stopping);
        let Phase::Recording(rec) = phase else {
            self.phase = phase;
            return;
        };
        if let Some(tray) = &self.tray {
            tray.set_recording(None);
        }
        rec.stop(|r| post(Event::RecStopped(r)));
    }

    fn on_rec_stopped(&mut self, r: Result<RecordResult, String>) {
        self.phase = Phase::Idle;
        let res = match r {
            Ok(r) => r,
            Err(e) => {
                self.fail(format!("record: {e}"));
                return;
            }
        };
        match self.publish_recording(&res) {
            Ok(sheet) => {
                notify::sound(&self.cfg.notify);
                notify::banner(
                    &self.cfg.notify,
                    "Recording saved",
                    &format!("{} · {}", crate::util::fmt_duration(res.duration), res.path.display()),
                    Some(&res.path),
                );
                let mut msg = format!("ok {}", res.path.display());
                if let Some(s) = sheet {
                    msg.push(' ');
                    msg.push_str(&s.display().to_string());
                }
                self.reply(msg);
            }
            Err(e) => {
                self.fail(format!("publish: {e}"));
                return;
            }
        }
        self.finish_action();
    }

    /// Build the keyframe contact sheet, write it next to the MP4 and put
    /// sheet PNG + paths on the clipboard.
    fn publish_recording(&self, res: &RecordResult) -> Result<Option<PathBuf>> {
        let mode = ClipMode::parse(&self.cfg.clipboard.mode);
        let fast = PngOpts { compression: self.cfg.png_fast(), keep_alpha: false };
        let mut sheet_path = None;
        let mut png = None;
        if !res.frames.is_empty() {
            let sheet = image::contact_sheet(&res.frames, self.cfg.clipboard.max_long_edge)?;
            let bytes = sheet.encode_png(fast)?;
            let p = res.path.with_extension("frames.png");
            image::write_file(&p, &bytes)?;
            png = Some(bytes);
            sheet_path = Some(p);
        }
        let text = match &sheet_path {
            Some(s) => format!(
                "{}\nkeyframes: {}\nduration: {}",
                res.path.display(),
                s.display(),
                crate::util::fmt_duration(res.duration)
            ),
            None => res.path.display().to_string(),
        };
        clipboard::write(
            if mode.wants_image() { png.as_deref() } else { None },
            mode.wants_path().then_some(res.path.as_path()),
            mode.wants_path().then_some(text.as_str()),
        );
        Ok(sheet_path)
    }
}

thread_local! {
    static FROZEN: RefCell<Option<CFRetained<CGImage>>> = const { RefCell::new(None) };
}
