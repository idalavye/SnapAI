//! Global hotkeys (Carbon RegisterEventHotKey via global-hotkey crate).

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use crate::app::Action;
use crate::config::HotkeyConfig;

static MAP: OnceLock<Mutex<HashMap<u32, Action>>> = OnceLock::new();

pub struct Hotkeys {
    _manager: GlobalHotKeyManager,
}

impl Hotkeys {
    pub fn register(cfg: &HotkeyConfig, on: impl Fn(Action) + Send + Sync + 'static) -> Result<Self> {
        let manager = GlobalHotKeyManager::new().context("hotkey manager")?;
        let map = MAP.get_or_init(|| Mutex::new(HashMap::new()));
        let mut m = map.lock().unwrap();
        for (spec, action) in [
            (&cfg.region, Action::ShotRegion),
            (&cfg.screen, Action::ShotScreen),
            (&cfg.window, Action::ShotWindow),
            (&cfg.record, Action::RecToggle),
        ] {
            if spec.trim().is_empty() {
                continue;
            }
            match HotKey::from_str(spec) {
                Ok(hk) => match manager.register(hk) {
                    Ok(()) => {
                        m.insert(hk.id(), action);
                    }
                    Err(e) => log::warn!("hotkey {spec}: {e}"),
                },
                Err(e) => log::warn!("hotkey {spec}: {e}"),
            }
        }
        drop(m);
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state != HotKeyState::Pressed {
                return;
            }
            let action = MAP.get().and_then(|m| m.lock().ok().and_then(|m| m.get(&e.id).copied()));
            if let Some(a) = action {
                on(a);
            }
        }));
        Ok(Self { _manager: manager })
    }
}
