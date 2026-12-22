// Ported from gpui-rio 0.1.0, src/adapter.rs (`key_bytes`), Apache-2.0:
// https://github.com/cachix/agentaps — modified for Yach.

use super::mechanism::named_key_bytes;
use gpui::{Keystroke, Modifiers};
use rio_vt::crosswords::Mode;

/// Encodes a terminal key event, returning `None` when the key is not handled.
pub(super) fn key_bytes(keystroke: &Keystroke, mode: Mode) -> Option<Vec<u8>> {
    let modifiers = keystroke.modifiers;
    let key = keystroke.key.as_str();

    if let Some(bytes) = named_key_bytes(key, modifiers.shift, modifiers.alt, modifiers.control, mode) {
        return Some(bytes);
    }

    match key {
        _ if modifiers.alt && !modifiers.control => keystroke.key_char.as_ref().map(|text| {
            let mut bytes = vec![27];
            bytes.extend_from_slice(text.as_bytes());
            bytes
        }),
        _ => None,
    }
}

/// One mouse event in the terminal protocol's button numbering.
#[derive(Clone, Copy)]
pub(super) struct MouseReport {
    /// 0 left, 1 middle, 2 right, 3 no button, 64 wheel up, 65 wheel down.
    pub(super) code: u8,
    pub(super) motion: bool,
    pub(super) pressed: bool,
    /// Zero-based viewport cell.
    pub(super) column: usize,
    pub(super) row: usize,
}

/// Encodes a mouse report in SGR form when the program asked for it, else the legacy form.
pub(super) fn mouse_bytes(report: MouseReport, modifiers: Modifiers, mode: Mode) -> Option<Vec<u8>> {
    let flags = 8 * usize::from(modifiers.alt) + 16 * usize::from(modifiers.control) + 32 * usize::from(report.motion);
    let (column, row) = (report.column + 1, report.row + 1);
    if mode.contains(Mode::SGR_MOUSE) {
        let mut bytes = b"\x1b[<".to_vec();
        push_decimal(&mut bytes, usize::from(report.code) + flags);
        bytes.push(b';');
        push_decimal(&mut bytes, column);
        bytes.push(b';');
        push_decimal(&mut bytes, row);
        bytes.push(if report.pressed { b'M' } else { b'm' });
        return Some(bytes);
    }
    let code = if report.pressed { usize::from(report.code) } else { 3 };
    let encode = |value: usize| u8::try_from(value + 32).ok();
    Some(vec![
        27,
        b'[',
        b'M',
        encode(code + flags)?,
        encode(column)?,
        encode(row)?,
    ])
}

fn push_decimal(bytes: &mut Vec<u8>, number: usize) {
    if number >= 10 {
        push_decimal(bytes, number / 10);
    }
    bytes.push(b'0' + (number % 10) as u8);
}
