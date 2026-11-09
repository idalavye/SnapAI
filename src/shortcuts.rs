//! macOS's own screenshot shortcuts (System Settings → Keyboard → Keyboard
//! Shortcuts → Screenshots) versus SnapAI's hotkeys.
//!
//! Registering a Carbon hotkey does not take a combination away from the
//! system: while the macOS shortcut is on, one keystroke fires both. On
//! Cmd+Shift+4 macOS starts its own `screencapture -i`, which takes the drag,
//! saves a file on the Desktop and copies nothing, while SnapAI's frozen
//! overlay waits for a drag it never gets. `scripts/macos-shortcuts.sh
//! disable` hands the combinations over; this module tells whether that has
//! happened.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUserDefaults};

/// The command that hands the screenshot shortcuts over to SnapAI.
pub const FIX: &str = "scripts/macos-shortcuts.sh disable";

// Modifier bits as com.apple.symbolichotkeys stores them (NSEvent flags).
const SHIFT: i64 = 1 << 17;
const CTRL: i64 = 1 << 18;
const ALT: i64 = 1 << 19;
const CMD: i64 = 1 << 20;
/// Key code macOS stores for a shortcut that has no key assigned.
const NO_KEY: i64 = 0xFFFF;

/// A macOS shortcut that starts a capture of its own.
struct SystemShortcut {
    /// Entry in `AppleSymbolicHotKeys`.
    id: &'static str,
    name: &'static str,
    /// Virtual key code and modifiers macOS uses while the entry is untouched.
    key: i64,
    mods: i64,
}

// The Touch Bar shortcuts (181/182) are left out: they grab the Touch Bar
// instantly, or do nothing on a Mac without one, so they never strand an
// overlay.
const SCREENSHOT_SHORTCUTS: &[SystemShortcut] = &[
    SystemShortcut { id: "28", name: "Save picture of screen as a file", key: 0x14, mods: CMD | SHIFT },
    SystemShortcut { id: "29", name: "Copy picture of screen to the clipboard", key: 0x14, mods: CMD | SHIFT | CTRL },
    SystemShortcut { id: "30", name: "Save picture of selected area as a file", key: 0x15, mods: CMD | SHIFT },
    SystemShortcut { id: "31", name: "Copy picture of selected area to the clipboard", key: 0x15, mods: CMD | SHIFT | CTRL },
    SystemShortcut { id: "184", name: "Screenshot and recording options", key: 0x17, mods: CMD | SHIFT },
];

/// One `AppleSymbolicHotKeys` entry as macOS stored it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    enabled: bool,
    /// `value.parameters` = (character, key code, modifiers), when present.
    key: Option<i64>,
    mods: Option<i64>,
}

/// The macOS screenshot shortcut that is on and uses the same keys as `hk`,
/// read from the live preferences.
pub fn system_owner(hk: &HotKey) -> Option<&'static str> {
    let table = symbolic_hotkeys();
    owner(hk, |id| table.as_deref().and_then(|t| read_entry(t, id)))
}

fn owner(hk: &HotKey, entry: impl Fn(&str) -> Option<Entry>) -> Option<&'static str> {
    let want = encode(hk)?;
    SCREENSHOT_SHORTCUTS
        .iter()
        .find(|sc| effective(sc, entry(sc.id)) == Some(want))
        .map(|sc| sc.name)
}

/// The keys macOS listens to for `sc`, or `None` when the shortcut is off.
/// An entry that was never written is on with its default keys: that is a
/// fresh Mac, and why the collision is easy to miss.
fn effective(sc: &SystemShortcut, entry: Option<Entry>) -> Option<(i64, i64)> {
    let keys = match entry {
        None => (sc.key, sc.mods),
        Some(e) if !e.enabled => return None,
        Some(e) => (e.key.unwrap_or(sc.key), e.mods.unwrap_or(sc.mods)),
    };
    (keys.0 != NO_KEY).then_some(keys)
}

fn encode(hk: &HotKey) -> Option<(i64, i64)> {
    let mut mods = 0;
    if hk.mods.contains(Modifiers::SHIFT) {
        mods |= SHIFT;
    }
    if hk.mods.contains(Modifiers::CONTROL) {
        mods |= CTRL;
    }
    if hk.mods.contains(Modifiers::ALT) {
        mods |= ALT;
    }
    if hk.mods.intersects(Modifiers::SUPER | Modifiers::META) {
        mods |= CMD;
    }
    Some((key_code(hk.key)?, mods))
}

/// macOS virtual key codes (HIToolbox Events.h) for the keys a SnapAI hotkey
/// can use; the same table global-hotkey registers with.
fn key_code(code: Code) -> Option<i64> {
    use Code::*;
    Some(match code {
        KeyA => 0x00, KeyS => 0x01, KeyD => 0x02, KeyF => 0x03, KeyH => 0x04, KeyG => 0x05,
        KeyZ => 0x06, KeyX => 0x07, KeyC => 0x08, KeyV => 0x09, KeyB => 0x0b, KeyQ => 0x0c,
        KeyW => 0x0d, KeyE => 0x0e, KeyR => 0x0f, KeyY => 0x10, KeyT => 0x11, KeyO => 0x1f,
        KeyU => 0x20, KeyI => 0x22, KeyP => 0x23, KeyL => 0x25, KeyJ => 0x26, KeyK => 0x28,
        KeyN => 0x2d, KeyM => 0x2e,
        Digit1 => 0x12, Digit2 => 0x13, Digit3 => 0x14, Digit4 => 0x15, Digit6 => 0x16,
        Digit5 => 0x17, Digit9 => 0x19, Digit7 => 0x1a, Digit8 => 0x1c, Digit0 => 0x1d,
        F1 => 0x7a, F2 => 0x78, F3 => 0x63, F4 => 0x76, F5 => 0x60, F6 => 0x61,
        F7 => 0x62, F8 => 0x64, F9 => 0x65, F10 => 0x6d, F11 => 0x67, F12 => 0x6f,
        _ => return None,
    })
}

fn symbolic_hotkeys() -> Option<Retained<NSDictionary>> {
    let domain = NSUserDefaults::standardUserDefaults()
        .persistentDomainForName(&NSString::from_str("com.apple.symbolichotkeys"))?;
    domain
        .objectForKey(&NSString::from_str("AppleSymbolicHotKeys"))?
        .downcast::<NSDictionary>()
        .ok()
}

fn read_entry(table: &NSDictionary, id: &str) -> Option<Entry> {
    let get = |d: &NSDictionary, k: &str| d.objectForKey(&NSString::from_str(k));
    let entry = get(table, id)?.downcast::<NSDictionary>().ok()?;
    let enabled = get(&entry, "enabled")
        .and_then(|o| o.downcast::<NSNumber>().ok())
        .is_none_or(|n| n.boolValue());
    let params: Vec<i64> = get(&entry, "value")
        .and_then(|o| o.downcast::<NSDictionary>().ok())
        .and_then(|v| get(&v, "parameters"))
        .and_then(|o| o.downcast::<NSArray>().ok())
        .map(|a| {
            a.to_vec()
                .into_iter()
                .filter_map(|o| o.downcast::<NSNumber>().ok())
                .map(|n| n.integerValue() as i64)
                .collect()
        })
        .unwrap_or_default();
    let (key, mods) = match params.as_slice() {
        [_, key, mods, ..] => (Some(*key), Some(*mods)),
        _ => (None, None),
    };
    Some(Entry { enabled, key, mods })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn hk(spec: &str) -> HotKey {
        HotKey::from_str(spec).unwrap()
    }
    fn off() -> Option<Entry> {
        Some(Entry { enabled: false, key: None, mods: None })
    }

    #[test]
    fn untouched_mac_owns_the_default_screenshot_keys() {
        let untouched = |_: &str| None;
        assert_eq!(owner(&hk("Cmd+Shift+4"), untouched), Some("Save picture of selected area as a file"));
        assert_eq!(owner(&hk("Cmd+Shift+3"), untouched), Some("Save picture of screen as a file"));
        assert_eq!(owner(&hk("Cmd+Shift+5"), untouched), Some("Screenshot and recording options"));
        assert_eq!(owner(&hk("Ctrl+Cmd+Shift+4"), untouched), Some("Copy picture of selected area to the clipboard"));
    }

    #[test]
    fn handed_over_shortcuts_are_free() {
        // What scripts/macos-shortcuts.sh disable writes.
        for spec in ["Cmd+Shift+3", "Cmd+Shift+4", "Cmd+Shift+5", "Ctrl+Cmd+Shift+4"] {
            assert_eq!(owner(&hk(spec), |_| off()), None, "{spec}");
        }
    }

    #[test]
    fn touch_bar_and_unrelated_keys_never_collide() {
        assert_eq!(owner(&hk("Cmd+Shift+6"), |_| None), None);
        assert_eq!(owner(&hk("Ctrl+Alt+4"), |_| None), None);
        assert_eq!(owner(&hk("Cmd+4"), |_| None), None);
    }

    #[test]
    fn a_remapped_shortcut_collides_on_its_new_keys_only() {
        // "Save picture of selected area" moved to Cmd+Shift+S.
        let remapped = |id: &str| match id {
            "30" => Some(Entry { enabled: true, key: Some(0x01), mods: Some(CMD | SHIFT) }),
            _ => off(),
        };
        assert_eq!(owner(&hk("Cmd+Shift+4"), remapped), None);
        assert_eq!(owner(&hk("Cmd+Shift+S"), remapped), Some("Save picture of selected area as a file"));
    }

    #[test]
    fn an_enabled_shortcut_without_a_key_collides_with_nothing() {
        let unassigned = |id: &str| match id {
            "30" => Some(Entry { enabled: true, key: Some(NO_KEY), mods: Some(0) }),
            _ => off(),
        };
        assert_eq!(owner(&hk("Cmd+Shift+4"), unassigned), None);
    }
}
