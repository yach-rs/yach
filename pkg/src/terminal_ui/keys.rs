// Ported from gpui-rio 0.1.0, src/adapter.rs (`key_bytes`), Apache-2.0:
// https://github.com/cachix/agentaps — modified for Yach.

use gpui::{Keystroke, Modifiers};
use rio_vt::crosswords::Mode;

/// Encodes a terminal key event, returning `None` when the key is not handled.
pub(super) fn key_bytes(keystroke: &Keystroke, mode: Mode) -> Option<Vec<u8>> {
    let modifiers = keystroke.modifiers;
    let modifier =
        1 + usize::from(modifiers.shift) + 2 * usize::from(modifiers.alt) + 4 * usize::from(modifiers.control);
    let key = keystroke.key.as_str();

    if let Some(final_byte) = cursor_final(key) {
        return Some(cursor_sequence(final_byte, modifier, mode));
    }
    if let Some(number) = numbered_key(key) {
        return Some(numbered_sequence(number, modifier));
    }
    if let Some(final_byte) = function_final(key) {
        return Some(function_sequence(final_byte, modifier));
    }

    match key {
        "enter" if modifier > 1 && mode.intersects(Mode::KITTY_KEYBOARD_PROTOCOL) => {
            let mut bytes = b"\x1b[13;".to_vec();
            push_decimal(&mut bytes, modifier);
            bytes.push(b'u');
            Some(bytes)
        }
        "enter" if modifiers.shift || modifiers.alt => Some(vec![27, b'\r']),
        "enter" => Some(vec![b'\r']),
        "backspace" if modifiers.alt => Some(vec![27, 127]),
        "backspace" => Some(vec![127]),
        "escape" => Some(vec![27]),
        "tab" if modifiers.shift => Some(b"\x1b[Z".to_vec()),
        "tab" => Some(vec![b'\t']),
        _ if modifiers.control => control_byte(key).map(|byte| if modifiers.alt { vec![27, byte] } else { vec![byte] }),
        _ if modifiers.alt => keystroke.key_char.as_ref().map(|text| {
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

fn cursor_final(key: &str) -> Option<u8> {
    match key {
        "up" => Some(b'A'),
        "down" => Some(b'B'),
        "right" => Some(b'C'),
        "left" => Some(b'D'),
        "home" => Some(b'H'),
        "end" => Some(b'F'),
        _ => None,
    }
}

fn numbered_key(key: &str) -> Option<u8> {
    match key {
        "insert" => Some(2),
        "delete" => Some(3),
        "pageup" => Some(5),
        "pagedown" => Some(6),
        "f5" => Some(15),
        "f6" => Some(17),
        "f7" => Some(18),
        "f8" => Some(19),
        "f9" => Some(20),
        "f10" => Some(21),
        "f11" => Some(23),
        "f12" => Some(24),
        _ => None,
    }
}

fn function_final(key: &str) -> Option<u8> {
    match key {
        "f1" => Some(b'P'),
        "f2" => Some(b'Q'),
        "f3" => Some(b'R'),
        "f4" => Some(b'S'),
        _ => None,
    }
}

fn cursor_sequence(final_byte: u8, modifier: usize, mode: Mode) -> Vec<u8> {
    let mut bytes = if modifier > 1 {
        let mut bytes = b"\x1b[1;".to_vec();
        push_decimal(&mut bytes, modifier);
        bytes
    } else if mode.contains(Mode::APP_CURSOR) {
        b"\x1bO".to_vec()
    } else {
        b"\x1b[".to_vec()
    };
    bytes.push(final_byte);
    bytes
}

fn numbered_sequence(number: u8, modifier: usize) -> Vec<u8> {
    let mut bytes = b"\x1b[".to_vec();
    push_decimal(&mut bytes, usize::from(number));
    if modifier > 1 {
        bytes.push(b';');
        push_decimal(&mut bytes, modifier);
    }
    bytes.push(b'~');
    bytes
}

fn function_sequence(final_byte: u8, modifier: usize) -> Vec<u8> {
    let mut bytes = if modifier > 1 {
        let mut bytes = b"\x1b[1;".to_vec();
        push_decimal(&mut bytes, modifier);
        bytes
    } else {
        b"\x1bO".to_vec()
    };
    bytes.push(final_byte);
    bytes
}

fn push_decimal(bytes: &mut Vec<u8>, number: usize) {
    if number >= 10 {
        push_decimal(bytes, number / 10);
    }
    bytes.push(b'0' + (number % 10) as u8);
}

fn control_byte(key: &str) -> Option<u8> {
    match key {
        "space" | "@" | "2" => Some(0),
        "[" => Some(27),
        "\\" => Some(28),
        "]" => Some(29),
        "^" | "6" => Some(30),
        "_" | "-" => Some(31),
        key if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() => {
            Some(key.as_bytes()[0].to_ascii_uppercase() & 0x1f)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use gpui::Keystroke;
    use rio_vt::crosswords::Mode;

    use super::key_bytes;

    fn key(source: &'static str) -> Keystroke {
        Keystroke::parse(source).expect("valid test keystroke")
    }

    #[test]
    fn cursor_keys_cover_normal_application_and_modified_forms() {
        for (name, normal, application) in [
            ("up", b"\x1b[A".as_slice(), b"\x1bOA".as_slice()),
            ("down", b"\x1b[B", b"\x1bOB"),
            ("right", b"\x1b[C", b"\x1bOC"),
            ("left", b"\x1b[D", b"\x1bOD"),
            ("home", b"\x1b[H", b"\x1bOH"),
            ("end", b"\x1b[F", b"\x1bOF"),
        ] {
            assert_eq!(key_bytes(&key(name), Mode::empty()).as_deref(), Some(normal));
            assert_eq!(key_bytes(&key(name), Mode::APP_CURSOR).as_deref(), Some(application));
        }
        assert_eq!(key_bytes(&key("shift-up"), Mode::empty()), Some(b"\x1b[1;2A".to_vec()));
        assert_eq!(
            key_bytes(&key("ctrl-alt-up"), Mode::APP_CURSOR),
            Some(b"\x1b[1;7A".to_vec())
        );
    }

    #[test]
    fn numbered_keys_encode_plain_and_modified_sequences() {
        for (name, expected) in [
            ("insert", b"\x1b[2~".as_slice()),
            ("delete", b"\x1b[3~"),
            ("pageup", b"\x1b[5~"),
            ("pagedown", b"\x1b[6~"),
            ("f5", b"\x1b[15~"),
            ("f6", b"\x1b[17~"),
            ("f7", b"\x1b[18~"),
            ("f8", b"\x1b[19~"),
            ("f9", b"\x1b[20~"),
            ("f10", b"\x1b[21~"),
            ("f11", b"\x1b[23~"),
            ("f12", b"\x1b[24~"),
        ] {
            assert_eq!(key_bytes(&key(name), Mode::empty()).as_deref(), Some(expected));
        }
        assert_eq!(
            key_bytes(&key("ctrl-delete"), Mode::empty()),
            Some(b"\x1b[3;5~".to_vec())
        );
    }

    #[test]
    fn function_keys_one_through_four_encode_plain_and_modified_forms() {
        for (name, expected) in [
            ("f1", b"\x1bOP".as_slice()),
            ("f2", b"\x1bOQ"),
            ("f3", b"\x1bOR"),
            ("f4", b"\x1bOS"),
        ] {
            assert_eq!(key_bytes(&key(name), Mode::empty()).as_deref(), Some(expected));
        }
        assert_eq!(key_bytes(&key("alt-f1"), Mode::empty()), Some(b"\x1b[1;3P".to_vec()));
    }

    #[test]
    fn basic_keys_and_tab_shift_are_encoded() {
        for (name, expected) in [
            ("enter", b"\r".as_slice()),
            ("backspace", b"\x7f"),
            ("alt-backspace", b"\x1b\x7f"),
            ("escape", b"\x1b"),
            ("tab", b"\t"),
            ("shift-tab", b"\x1b[Z"),
        ] {
            assert_eq!(key_bytes(&key(name), Mode::empty()).as_deref(), Some(expected));
        }
    }

    #[test]
    fn control_combinations_map_to_control_bytes() {
        for (name, expected) in [
            ("ctrl-space", b"\0".as_slice()),
            ("ctrl-@", b"\0"),
            ("ctrl-2", b"\0"),
            ("ctrl-[", b"\x1b"),
            ("ctrl-\\", b"\x1c"),
            ("ctrl-]", b"\x1d"),
            ("ctrl-^", b"\x1e"),
            ("ctrl-6", b"\x1e"),
            ("ctrl-_", b"\x1f"),
            ("ctrl--", b"\x1f"),
            ("ctrl-a", b"\x01"),
            ("ctrl-f", b"\x06"),
            ("ctrl-z", b"\x1a"),
        ] {
            assert_eq!(key_bytes(&key(name), Mode::empty()).as_deref(), Some(expected));
        }
        assert_eq!(key_bytes(&key("ctrl-alt-a"), Mode::empty()), Some(b"\x1b\x01".to_vec()));
        assert_eq!(key_bytes(&key("ctrl-1"), Mode::empty()), None);
    }

    #[test]
    fn modified_enter_is_distinct_from_plain_enter() {
        assert_eq!(key_bytes(&key("shift-enter"), Mode::empty()), Some(b"\x1b\r".to_vec()));
        assert_eq!(key_bytes(&key("alt-enter"), Mode::empty()), Some(b"\x1b\r".to_vec()));
        assert_eq!(
            key_bytes(&key("shift-enter"), Mode::DISAMBIGUATE_ESC_CODES),
            Some(b"\x1b[13;2u".to_vec())
        );
        assert_eq!(
            key_bytes(&key("enter"), Mode::DISAMBIGUATE_ESC_CODES),
            Some(b"\r".to_vec())
        );
    }

    #[test]
    fn alt_prefix_uses_key_char_and_plain_letters_are_unhandled() {
        assert_eq!(
            key_bytes(&key("alt-a->á"), Mode::empty()),
            Some(b"\x1b\xc3\xa1".to_vec())
        );
        let mut no_character = key("alt-a");
        no_character.key_char = None;
        assert_eq!(key_bytes(&no_character, Mode::empty()), None);
        assert_eq!(key_bytes(&key("a"), Mode::empty()), None);
    }
}
