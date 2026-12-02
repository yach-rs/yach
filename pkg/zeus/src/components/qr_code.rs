use gpui::{Div, ParentElement as _, Pixels, Styled as _, div};
use qrcode::{Color, QrCode, types::QrError};

use crate::application::theme::qr_colors;

/// Draw a scannable QR with a four-module quiet zone, independent of the application theme.
pub(crate) fn qr_code(text: &str, module: Pixels) -> Result<Div, QrError> {
    let code = QrCode::new(text.as_bytes())?;
    let width = code.width();
    let colors = code.into_colors();
    let (dark, light) = qr_colors();
    let mut image = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .p(module * 4.0)
        .bg(light);
    for y in 0..width {
        let mut row = div().flex();
        for x in 0..width {
            let cell = div().w(module).h(module);
            row = row.child(if colors[y * width + x] == Color::Dark {
                cell.bg(dark)
            } else {
                cell
            });
        }
        image = image.child(row);
    }
    Ok(image)
}
