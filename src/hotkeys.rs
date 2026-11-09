//! Global hotkeys (Carbon RegisterEventHotKey via global-hotkey crate).

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use crate::app::Action;
use crate::config::HotkeyConfig;

/// A hotkey press: the action plus the keys that triggered it, so the app can
/// tell whether macOS answered the same keystroke.
#[derive(Clone, Debug)]
pub struct Press {
    pub action: Action,
    pub hotkey: HotKey,
    /// The combination as written in the config, for messages.
    pub spec: String,
}

static MAP: OnceLock<Mutex<HashMap<u32, Press>>> = OnceLock::new();

pub struct Hotkeys {
    _manager: GlobalHotKeyManager,
}

impl Hotkeys {
    pub fn register(cfg: &HotkeyConfig, on: impl Fn(Press) + Send + Sync + 'static) -> Result<Self> {
        let manager = GlobalHotKeyManager::new().context("hotkey manager")?;
        let map = MAP.get_or_init(|| Mutex::new(HashMap::new()));
        let mut m = map.lock().unwrap();
        for (spec, action) in configured(cfg) {
            match HotKey::from_str(spec) {
                Ok(hk) => match manager.register(hk) {
                    Ok(()) => {
                        if let Some(owner) = crate::shortcuts::system_owner(&hk) {
                            log::warn!(
                                "hotkey {spec}: macOS shortcut \"{owner}\" is still on and fires too; run {}",
                                crate::shortcuts::FIX
                            );
                        }
                        m.insert(hk.id(), Press { action, hotkey: hk, spec: spec.trim().to_string() });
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
            let press = MAP.get().and_then(|m| m.lock().ok().and_then(|m| m.get(&e.id).cloned()));
            if let Some(p) = press {
                on(p);
            }
        }));
        Ok(Self { _manager: manager })
    }
}

/// The hotkeys the config asks for, skipping the empty ones.
pub fn configured(cfg: &HotkeyConfig) -> impl Iterator<Item = (&str, Action)> {
    [
        (cfg.region.as_str(), Action::ShotRegion),
        (cfg.screen.as_str(), Action::ShotScreen),
        (cfg.window.as_str(), Action::ShotWindow),
        (cfg.record.as_str(), Action::RecToggle),
    ]
    .into_iter()
    .filter(|(spec, _)| !spec.trim().is_empty())
}
