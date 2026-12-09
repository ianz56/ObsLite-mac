//! Carbon RegisterEventHotKey global hotkeys skeleton.

use eframe::egui::Key;

use crate::hotkeys::Binding;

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

pub fn supports(key: Key) -> bool {
    carbon_key_code(key).is_some()
}

pub fn alone(_key: Key) -> bool {
    false
}

pub fn other_key_down() -> bool {
    false
}

pub struct GlobalHotkeys;

impl GlobalHotkeys {
    pub fn new(_on_key: impl Fn(usize, bool) + Send + Sync + 'static) -> Result<Self, String> {
        Err("macOS global hotkeys are not implemented yet".to_owned())
    }

    pub fn bind(&mut self, bindings: &[Binding]) -> Vec<String> {
        bindings
            .iter()
            .filter(|b| !b.id.is_empty())
            .map(|b| b.text.clone())
            .collect()
    }

    pub fn unbind(&mut self) {}

    pub fn take_error(&self) -> Option<String> {
        None
    }

    pub fn take_unassigned(&self) -> Vec<usize> {
        Vec::new()
    }
}
