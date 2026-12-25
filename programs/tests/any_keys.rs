//! No keys may make the editor fail, and what it draws always fits.

use programs::vim::Editor;
use programs::vim::keys::Key;
use unicode_width::UnicodeWidthChar;

const TEXT: &str = "# Title\n\nfn main() {\n\tlet å = \"日本\"; // (x)\n}\n\n- [a](b) *c*\n```sh\nls | wc\n```\n   \nend \u{1b}[31m";

const KEYS: &str = "hjklwbeWBE0$^ggGHMLfatT;,%{}nN*#dcyx<>gUu~JpPoOiaIADCYsSXrRvVq@@.:/?\"abz tb1239sg()[]{}'`,%$dVjk&\\=+-_|ZQ";

/// How wide each line on the screen is, without the escape sequences.
fn widths(drawn: &str) -> Vec<usize> {
    let mut widths = vec![0];
    let mut chars = drawn.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                chars.next();
                chars.by_ref().find(|c| ('@'..='~').contains(c));
            }
            '\n' => widths.push(0),
            c => *widths.last_mut().unwrap() += c.width().unwrap_or(0),
        }
    }
    widths
}

#[test]
fn any_keys_are_safe() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("text.md");
    let mut seed = 1u32;
    let mut random = |most: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % most
    };
    let letters: Vec<char> = KEYS.chars().collect();
    for _ in 0..3000 {
        std::fs::write(&path, TEXT).unwrap();
        let mut editor = Editor::new(path.to_str());
        let size = (1 + random(90), 1 + random(30));
        let mut pressed = Vec::new();
        for _ in 0..80 {
            let key = match random(12) {
                0 => Key::Esc,
                1 => Key::Enter,
                2 => Key::Ctrl(['r', 'd', 'u', 'f', 'b', 'e', 'y', 'w', 't', 'v'][random(10)]),
                3 => [Key::Backspace, Key::Delete, Key::Tab, Key::PageUp, Key::PageDown, Key::Up, Key::Down]
                    [random(7)],
                4 => [Key::Left, Key::Right, Key::Home, Key::End, Key::PasteStart, Key::PasteEnd][random(6)],
                _ => Key::Char(letters[random(letters.len())]),
            };
            pressed.push(key);
            // Files outside of the test are not for random names.
            if editor.is_typing_a_command() && key == Key::Enter {
                editor.press(Key::Esc);
                continue;
            }
            editor.press(key);
            let (lines, row, col) = editor.state();
            assert!(row < lines.len() && col <= lines[row].chars().count(), "{pressed:?}");
            let widths = widths(&editor.draw(size.0, size.1));
            if size.0 > 10 {
                assert!(widths.iter().all(|width| *width <= size.0), "{size:?} {widths:?} {pressed:?}");
            }
        }
    }
}
