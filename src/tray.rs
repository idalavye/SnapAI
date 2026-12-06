//! Menu bar status item.

use anyhow::{Context, Result};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::config::Config;
use crate::util::fmt_duration;

pub struct Tray {
    icon: TrayIcon,
    rec_item: MenuItem,
    update_item: MenuItem,
}

impl Tray {
    pub fn build(cfg: &Config, on_event: impl Fn(String) + Send + Sync + 'static) -> Result<Self> {
        let hk = &cfg.hotkeys;
        let menu = Menu::new();
        let region = MenuItem::with_id("region", format!("Capture Region\t{}", hk.region), true, None);
        let screen = MenuItem::with_id("screen", format!("Capture Screen\t{}", hk.screen), true, None);
        let window = MenuItem::with_id("window", format!("Capture Window\t{}", hk.window), true, None);
        let rec = MenuItem::with_id("rec", format!("Start Recording\t{}", hk.record), true, None);
        let open_dir = MenuItem::with_id("open_dir", "Open Captures Folder", true, None);
        let open_cfg = MenuItem::with_id("open_cfg", "Edit Config…", true, None);
        let update = MenuItem::with_id("update", "Check for Updates…", true, None);
        let quit = MenuItem::with_id("quit", "Quit SnapAI", true, None);
        menu.append_items(&[
            &region,
            &screen,
            &window,
            &PredefinedMenuItem::separator(),
            &rec,
            &PredefinedMenuItem::separator(),
            &open_dir,
            &open_cfg,
            &update,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;

        MenuEvent::set_event_handler(Some(move |e: MenuEvent| on_event(e.id().0.clone())));

        let icon = TrayIconBuilder::new()
            .with_icon(camera_icon())
            .with_icon_as_template(true)
            .with_menu(Box::new(menu))
            .with_tooltip("SnapAI")
            .build()
            .context("tray icon")?;
        Ok(Self { icon, rec_item: rec, update_item: update })
    }

    /// `Some(version)` once a newer release is known.
    pub fn set_update(&self, version: Option<&str>) {
        match version {
            Some(v) => self.update_item.set_text(format!("Update to {v} and Relaunch")),
            None => self.update_item.set_text("Check for Updates…"),
        }
    }

    pub fn set_recording(&self, elapsed: Option<f64>) {
        match elapsed {
            Some(t) => {
                self.icon.set_title(Some(format!("● {}", fmt_duration(t))));
                self.rec_item.set_text("Stop Recording");
            }
            None => {
                self.icon.set_title(None::<String>);
                self.rec_item.set_text("Start Recording");
            }
        }
    }
}

/// 36×36 template icon: a camera body with a lens ring.
fn camera_icon() -> Icon {
    const S: u32 = 36;
    let mut px = vec![0u8; (S * S * 4) as usize];
    let set = |px: &mut Vec<u8>, x: i32, y: i32, a: u8| {
        if x < 0 || y < 0 || x >= S as i32 || y >= S as i32 {
            return;
        }
        let i = ((y as u32 * S + x as u32) * 4) as usize;
        px[i] = 0;
        px[i + 1] = 0;
        px[i + 2] = 0;
        px[i + 3] = px[i + 3].max(a);
    };
    let inside_round_rect = |x: f64, y: f64, x0: f64, y0: f64, x1: f64, y1: f64, r: f64| {
        if x < x0 || x > x1 || y < y0 || y > y1 {
            return false;
        }
        let cx = x.clamp(x0 + r, x1 - r);
        let cy = y.clamp(y0 + r, y1 - r);
        (x - cx).powi(2) + (y - cy).powi(2) <= r * r
    };
    for y in 0..S as i32 {
        for x in 0..S as i32 {
            let fx = x as f64 + 0.5;
            let fy = y as f64 + 0.5;
            // body
            let body = inside_round_rect(fx, fy, 3.0, 10.0, 33.0, 30.0, 4.0);
            // viewfinder bump
            let bump = inside_round_rect(fx, fy, 12.0, 6.0, 24.0, 12.0, 2.0);
            let dx = fx - 18.0;
            let dy = fy - 20.0;
            let r = (dx * dx + dy * dy).sqrt();
            let lens_hole = r < 6.5;
            let lens_ring = r < 4.0;
            if (body || bump) && !lens_hole {
                set(&mut px, x, y, 255);
            }
            if lens_ring {
                set(&mut px, x, y, 255);
            }
        }
    }
    Icon::from_rgba(px, S, S).expect("icon")
}
