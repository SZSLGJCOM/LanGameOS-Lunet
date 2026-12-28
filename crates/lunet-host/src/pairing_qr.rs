//! Terminal QR code for the pairing string. Two modules per character cell (half blocks), drawn
//! for a dark console background: light modules and the quiet zone are printed as blocks.

use qrcode::{EcLevel, QrCode, render::unicode::Dense1x2};

pub fn render(text: &str) -> Result<String, String> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|error| format!("pairing QR code: {error}"))?;
    Ok(code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .quiet_zone(true)
        .build())
}

/// Dark modules of the same QR code, row by row, without the quiet zone: `(side, dark)`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn modules(text: &str) -> Result<(usize, Vec<bool>), String> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|error| format!("pairing QR code: {error}"))?;
    let dark = code
        .to_colors()
        .into_iter()
        .map(|color| color == qrcode::Color::Dark)
        .collect();
    Ok((code.width(), dark))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_match_the_rendered_code() {
        let (side, dark) = modules("lunet://pair?v=1").unwrap();
        assert_eq!(dark.len(), side * side);
        // Finder pattern: the top-left corner module is dark, the one inside the ring light.
        assert!(dark[0]);
        assert!(!dark[side + 1]);
        assert!(modules(&"x".repeat(4000)).is_err());
    }

    #[test]
    fn renders_a_compact_rectangular_code() {
        let uri = format!(
            "lunet://pair?v=1&a=192.168.31.150:47990&fp=sha256:{}&n=PCOD",
            "a".repeat(64)
        );
        let modules = QrCode::with_error_correction_level(uri.as_bytes(), EcLevel::M)
            .unwrap()
            .width();
        let art = render(&uri).unwrap();
        let lines: Vec<&str> = art.lines().collect();
        let side = modules + 8; // 4-module quiet zone on each side
        assert_eq!(lines.len(), side.div_ceil(2));
        assert!(lines.iter().all(|line| line.chars().count() == side));
        // Small enough for an 80-column console.
        assert!(side <= 80, "{side}");
        // The quiet zone is drawn as full blocks on a dark background.
        assert!(lines[0].chars().all(|cell| cell == '\u{2588}'));
    }

    #[test]
    fn oversized_input_is_an_error() {
        assert!(render(&"x".repeat(4000)).is_err());
    }
}
