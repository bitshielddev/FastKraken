use qrcode::{Color, EcLevel, QrCode};

pub(crate) fn code(text: &str) -> Option<QrCode> {
    QrCode::with_error_correction_level(text, EcLevel::L).ok()
}

pub fn dark_squares(text: &str) -> Option<Vec<Vec<bool>>> {
    let code = code(text)?;
    let row = |row: &[Color]| row.iter().map(|square| *square == Color::Dark).collect();
    Some(code.to_colors().chunks(code.width()).map(row).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_squares_are_a_whole_picture_with_its_three_corners() {
        let address = format!("http://127.0.0.1:8150/?token={}", "0123456789abcdef".repeat(4));
        let rows = dark_squares(&address).unwrap();
        let side = rows.len();
        assert_eq!(side, 37);
        assert!(rows.iter().all(|row| row.len() == side));
        for (top, left) in [(0, 0), (0, side - 7), (side - 7, 0)] {
            assert!((0..7).all(|at| rows[top][left + at] && rows[top + at][left] && rows[top + 3][left + 3]));
            assert!((1..6).all(|at| !rows[top + 1][left + at]));
        }
        assert!(dark_squares(&"x".repeat(5000)).is_none());
    }
}
