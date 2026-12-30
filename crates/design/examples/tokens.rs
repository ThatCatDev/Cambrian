//! Prints the colours over a page, for writing them down: `cargo run -p design --example tokens [RRGGBB]`.

use design::Theme;
use design::theme::hex;

fn main() {
    let page = std::env::args().nth(1).and_then(|text| {
        let value = u32::from_str_radix(text.trim_start_matches('#'), 16).ok()?;
        Some(((value >> 16) as u8, (value >> 8) as u8, value as u8))
    });
    let look = Theme::of(page);
    for (name, colour) in [
        ("bar", look.bar),
        ("pill", look.pill),
        ("sheet", look.sheet),
        ("hover", look.hover),
        ("selection", look.selection),
        ("line", look.line),
        ("edge", look.edge),
        ("text", look.text),
        ("dim", look.dim),
        ("off", look.off),
        ("accent", look.accent),
        ("on_accent", look.on_accent),
        ("good", look.good),
        ("warning", look.warning),
        ("danger", look.danger),
    ] {
        println!("{name}: #{:06x}", hex(colour));
    }
}
