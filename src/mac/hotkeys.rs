//! Carbon `RegisterEventHotKey` global hotkeys on macOS.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::sync::{Arc, Mutex};

use eframe::egui::Key;

use crate::hotkeys::Binding;
use crate::mac::ffi;

// Carbon modifier masks from `<Carbon/HIToolbox/Events.h>`.
const CARBON_CMD_KEY: u32 = 1 << 8;
const CARBON_SHIFT_KEY: u32 = 1 << 9;
const CARBON_OPTION_KEY: u32 = 1 << 11;
const CARBON_CONTROL_KEY: u32 = 1 << 12;

/// Maps an `egui::Key` to a macOS Carbon virtual keycode (`kVK_*` from `<Carbon/HIToolbox/Events.h>`).
pub(crate) fn carbon_key_code(key: Key) -> Option<u32> {
    Some(match key {
        Key::A => 0x00,
        Key::S => 0x01,
        Key::D => 0x02,
        Key::F => 0x03,
        Key::H => 0x04,
        Key::G => 0x05,
        Key::Z => 0x06,
        Key::X => 0x07,
        Key::C => 0x08,
        Key::V => 0x09,
        Key::B => 0x0B,
        Key::Q => 0x0C,
        Key::W => 0x0D,
        Key::E => 0x0E,
        Key::R => 0x0F,
        Key::Y => 0x10,
        Key::T => 0x11,
        Key::Num1 => 0x12,
        Key::Num2 => 0x13,
        Key::Num3 => 0x14,
        Key::Num4 => 0x15,
        Key::Num6 => 0x16,
        Key::Num5 => 0x17,
        Key::Equals => 0x18,
        Key::Num9 => 0x19,
        Key::Num7 => 0x1A,
        Key::Minus => 0x1B,
        Key::Num8 => 0x1C,
        Key::Num0 => 0x1D,
        Key::CloseBracket => 0x1E,
        Key::O => 0x1F,
        Key::U => 0x20,
        Key::OpenBracket => 0x21,
        Key::I => 0x22,
        Key::P => 0x23,
        Key::Enter => 0x24,
        Key::L => 0x25,
        Key::J => 0x26,
        Key::Quote => 0x27,
        Key::K => 0x28,
        Key::Semicolon => 0x29,
        Key::Backslash => 0x2A,
        Key::Comma => 0x2B,
        Key::Slash => 0x2C,
        Key::N => 0x2D,
        Key::M => 0x2E,
        Key::Period => 0x2F,
        Key::Tab => 0x30,
        Key::Space => 0x31,
        Key::Backtick => 0x32,
        Key::Backspace => 0x33,
        Key::Escape => 0x35,
        Key::F17 => 0x40,
        Key::F18 => 0x4F,
        Key::F19 => 0x50,
        Key::F20 => 0x5A,
        Key::F5 => 0x60,
        Key::F6 => 0x61,
        Key::F7 => 0x62,
        Key::F3 => 0x63,
        Key::F8 => 0x64,
        Key::F9 => 0x65,
        Key::F11 => 0x67,
        Key::F13 => 0x69,
        Key::F16 => 0x6A,
        Key::F14 => 0x6B,
        Key::F10 => 0x6D,
        Key::F12 => 0x6F,
        Key::F15 => 0x71,
        Key::Home => 0x73,
        Key::PageUp => 0x74,
        Key::Delete => 0x75,
        Key::F4 => 0x76,
        Key::End => 0x77,
        Key::F2 => 0x78,
        Key::PageDown => 0x79,
        Key::F1 => 0x7A,
        Key::ArrowLeft => 0x7B,
        Key::ArrowRight => 0x7C,
        Key::ArrowDown => 0x7D,
        Key::ArrowUp => 0x7E,
        _ => return None,
    })
}

fn is_function_key(key: Key) -> bool {
    matches!(
        key,
        Key::F1
            | Key::F2
            | Key::F3
            | Key::F4
            | Key::F5
            | Key::F6
            | Key::F7
            | Key::F8
            | Key::F9
            | Key::F10
            | Key::F11
            | Key::F12
            | Key::F13
            | Key::F14
            | Key::F15
            | Key::F16
            | Key::F17
            | Key::F18
            | Key::F19
            | Key::F20
    )
}

pub fn supports(key: Key) -> bool {
    carbon_key_code(key).is_some()
}

pub fn alone(_key: Key) -> bool {
    false
}

pub fn other_key_down() -> bool {
    false
}

/// Parses `"Ctrl+Alt+R"` into `(carbon_key_code, carbon_modifiers)`.
pub(crate) fn parse(text: &str) -> Option<(u32, u32)> {
    let mut parts: Vec<&str> = text.split('+').collect();
    let key_name = parts.pop()?;
    if key_name.is_empty() {
        return None;
    }
    let key = Key::from_name(key_name)?;
    let key_code = carbon_key_code(key)?;
    let mut mods = 0u32;
    let mut has_command_mod = false;
    for part in parts {
        match part {
            "Ctrl" => {
                mods |= CARBON_CONTROL_KEY;
                has_command_mod = true;
            }
            "Alt" => {
                mods |= CARBON_OPTION_KEY;
                has_command_mod = true;
            }
            "Shift" => mods |= CARBON_SHIFT_KEY,
            "Cmd" => {
                mods |= CARBON_CMD_KEY;
                has_command_mod = true;
            }
            _ => return None,
        }
    }
    if !has_command_mod && !is_function_key(key) {
        return None;
    }
    Some((key_code, mods))
}

struct CallbackState {
    bound: Mutex<HashMap<u32, usize>>,
    on_key: Arc<dyn Fn(usize, bool) + Send + Sync>,
}

unsafe extern "C" fn hotkey_event_cb(ctx: *mut c_void, hotkey_id: u32, down: bool) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        // SAFETY: `ctx` points to a live `CallbackState` boxed in `GlobalHotkeys::new`;
        // `Drop` destroys the Carbon handler while synchronized with active callbacks before
        // freeing `CallbackState`.
        let state = unsafe { &*(ctx as *const CallbackState) };
        let index = state
            .bound
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hotkey_id)
            .copied();
        if let Some(index) = index {
            (state.on_key)(index, down);
        }
    }));
}

pub struct GlobalHotkeys {
    handle: *mut c_void,
    state: *mut CallbackState,
    next_id: u32,
}

// SAFETY: `handle` is an opaque Swift `ObsMacHotkeysManager` guarded by an internal `NSLock`,
// and `state` wraps `Mutex` + `Arc<dyn Fn(...) + Send + Sync>`.
unsafe impl Send for GlobalHotkeys {}

impl GlobalHotkeys {
    pub fn new(on_key: impl Fn(usize, bool) + Send + Sync + 'static) -> Result<Self, String> {
        let state = Box::into_raw(Box::new(CallbackState {
            bound: Mutex::new(HashMap::new()),
            on_key: Arc::new(on_key),
        }));
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `state` is valid until `obs_mac_hotkeys_destroy` completes (or freed on error below),
        // `hotkey_event_cb` matches `ObsMacHotkeyEventCb`, and `err_ptr` is a valid out-pointer.
        let handle =
            unsafe { ffi::obs_mac_hotkeys_create(state.cast(), hotkey_event_cb, &mut err_ptr) };
        if handle.is_null() {
            let message = if err_ptr.is_null() {
                "Failed to initialize Carbon global hotkeys".to_owned()
            } else {
                // SAFETY: `err_ptr` was allocated with `strdup` in Swift.
                let msg = unsafe { CStr::from_ptr(err_ptr) }
                    .to_string_lossy()
                    .into_owned();
                // SAFETY: `err_ptr` is freed once here.
                unsafe { ffi::obs_mac_free_string(err_ptr) };
                msg
            };
            // SAFETY: `obs_mac_hotkeys_create` failed and did not retain any callback handler.
            drop(unsafe { Box::from_raw(state) });
            return Err(message);
        }
        Ok(Self {
            handle,
            state,
            next_id: 1,
        })
    }

    pub fn bind(&mut self, bindings: &[Binding]) -> Vec<String> {
        self.unbind();
        let mut bound = HashMap::new();
        let mut failed = Vec::new();
        for (index, binding) in bindings.iter().enumerate() {
            if binding.id.is_empty() {
                failed.push(binding.text.clone());
                continue;
            }
            let Some((key_code, carbon_mods)) = parse(&binding.text) else {
                failed.push(binding.text.clone());
                continue;
            };
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(1);
            // SAFETY: `self.handle` is a valid live `ObsMacHotkeysManager` handle.
            let ok =
                unsafe { ffi::obs_mac_hotkeys_register(self.handle, id, key_code, carbon_mods) };
            if ok {
                bound.insert(id, index);
            } else {
                failed.push(binding.text.clone());
            }
        }
        // SAFETY: `self.state` remains valid until `Drop` after `obs_mac_hotkeys_destroy`.
        let state = unsafe { &*self.state };
        *state.bound.lock().unwrap_or_else(|e| e.into_inner()) = bound;
        failed
    }

    pub fn unbind(&mut self) {
        // SAFETY: `self.state` remains valid until `Drop` after `obs_mac_hotkeys_destroy`.
        let state = unsafe { &*self.state };
        state
            .bound
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        // SAFETY: `self.handle` is a valid live `ObsMacHotkeysManager` handle.
        unsafe { ffi::obs_mac_hotkeys_unregister_all(self.handle) };
    }

    pub fn take_error(&self) -> Option<String> {
        None
    }

    pub fn take_unassigned(&self) -> Vec<usize> {
        Vec::new()
    }
}

impl Drop for GlobalHotkeys {
    fn drop(&mut self) {
        self.unbind();
        // SAFETY: `self.handle` is destroyed once here, removing the Carbon event handler
        // before `self.state` is freed below.
        unsafe { ffi::obs_mac_hotkeys_destroy(self.handle) };
        // SAFETY: `self.state` was allocated via `Box::into_raw` and no handler can reference it now.
        drop(unsafe { Box::from_raw(self.state) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keycode_and_modifier_mapping_matches_carbon() {
        assert_eq!(
            parse("Ctrl+Alt+R"),
            Some((0x0F, CARBON_CONTROL_KEY | CARBON_OPTION_KEY))
        );
        assert_eq!(
            parse("Ctrl+Shift+5"),
            Some((0x17, CARBON_CONTROL_KEY | CARBON_SHIFT_KEY))
        );
        assert_eq!(parse("F9"), Some((0x65, 0)));
        assert_eq!(
            parse("Ctrl+Alt+Up"),
            Some((0x7E, CARBON_CONTROL_KEY | CARBON_OPTION_KEY))
        );
        assert_eq!(
            parse("Cmd+Shift+Space"),
            Some((0x31, CARBON_CMD_KEY | CARBON_SHIFT_KEY))
        );

        for key in [
            Key::A,
            Key::Z,
            Key::Num0,
            Key::F1,
            Key::F20,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::Equals,
            Key::OpenBracket,
            Key::CloseBracket,
            Key::Backtick,
            Key::Backspace,
            Key::Delete,
        ] {
            assert!(supports(key), "{key:?}");
        }
        assert!(!supports(Key::ControlLeft));
        assert!(!supports(Key::CapsLock));
    }

    #[test]
    fn alone_and_other_key_down_are_false_on_macos() {
        for key in [
            Key::ControlLeft,
            Key::ControlRight,
            Key::AltLeft,
            Key::AltRight,
            Key::ShiftLeft,
            Key::ShiftRight,
            Key::CapsLock,
            Key::F9,
        ] {
            assert!(!alone(key), "{key:?}");
        }
        assert!(!other_key_down());
    }

    #[test]
    fn invalid_combinations_are_rejected_and_reported_by_bind() {
        for bad in [
            "",
            "Ctrl+Alt+",
            "Hyper+R",
            "ControlLeft",
            "CapsLock",
            "R",
            "Shift+R",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }

        let mut hotkeys = GlobalHotkeys::new(|_, _| {}).expect("Carbon hotkey manager");
        let bindings = vec![
            Binding {
                id: "bad-empty",
                description: String::new(),
                text: String::new(),
            },
            Binding {
                id: "bad-mod",
                description: String::new(),
                text: "Hyper+R".into(),
            },
            Binding {
                id: "bad-alone",
                description: String::new(),
                text: "ControlLeft".into(),
            },
            Binding {
                id: "bad-plain",
                description: String::new(),
                text: "Shift+R".into(),
            },
        ];
        let failed = hotkeys.bind(&bindings);
        assert_eq!(failed, vec!["", "Hyper+R", "ControlLeft", "Shift+R"]);
        assert_eq!(hotkeys.take_error(), None);
        assert!(hotkeys.take_unassigned().is_empty());
        hotkeys.unbind();
    }

    #[test]
    fn repeated_create_bind_and_cross_thread_drop_is_safe() {
        for _ in 0..8 {
            let mut hotkeys = GlobalHotkeys::new(|_, _| {}).expect("Carbon hotkey manager");
            let failed = hotkeys.bind(&[Binding {
                id: "rec",
                description: "Record".into(),
                text: "Ctrl+Alt+F13".into(),
            }]);
            assert!(failed.is_empty(), "unexpected bind failure: {failed:?}");
            let handle = std::thread::spawn(move || {
                hotkeys.unbind();
                drop(hotkeys);
            });
            handle.join().expect("hotkey drop thread must not panic");
        }
    }
}
