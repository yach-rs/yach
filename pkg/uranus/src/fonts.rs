//! Bundled typography shared with the desktop interface.

use std::sync::{Arc, Once};

use slint::fontique_012::{fontique::Blob, shared_collection};

// Each family has its corresponding OFL text in pkg/content/fonts/*-OFL.txt.
const BUNDLED_FONT_DATA: [&[u8]; 36] = [
    include_bytes!("../../content/fonts/Lora-Variable.ttf"),
    include_bytes!("../../content/fonts/Nunito-Variable.ttf"),
    include_bytes!("../../content/fonts/Merriweather-Variable.ttf"),
    include_bytes!("../../content/fonts/Roboto-Variable.ttf"),
    include_bytes!("../../content/fonts/Prompt-Regular.ttf"),
    include_bytes!("../../content/fonts/Prompt-SemiBold.ttf"),
    include_bytes!("../../content/fonts/SourceSerif4-Variable.ttf"),
    include_bytes!("../../content/fonts/Literata-Regular.ttf"),
    include_bytes!("../../content/fonts/Geist-Variable.ttf"),
    include_bytes!("../../content/fonts/GeistMono-Variable.ttf"),
    include_bytes!("../../content/fonts/SourceCodePro-Variable.ttf"),
    include_bytes!("../../content/fonts/FiraCode-Variable.ttf"),
    include_bytes!("../../content/fonts/Lora-Medium.ttf"),
    include_bytes!("../../content/fonts/Lora-Bold.ttf"),
    include_bytes!("../../content/fonts/Nunito-Medium.ttf"),
    include_bytes!("../../content/fonts/Nunito-Bold.ttf"),
    include_bytes!("../../content/fonts/Merriweather-Medium.ttf"),
    include_bytes!("../../content/fonts/Merriweather-Bold.ttf"),
    include_bytes!("../../content/fonts/Roboto-Medium.ttf"),
    include_bytes!("../../content/fonts/Roboto-Bold.ttf"),
    include_bytes!("../../content/fonts/SourceSerif4-Medium.ttf"),
    include_bytes!("../../content/fonts/SourceSerif4-Bold.ttf"),
    include_bytes!("../../content/fonts/Literata-Medium.ttf"),
    include_bytes!("../../content/fonts/Literata-Bold.ttf"),
    include_bytes!("../../content/fonts/Geist-Medium.ttf"),
    include_bytes!("../../content/fonts/Geist-Bold.ttf"),
    include_bytes!("../../content/fonts/GeistMono-Medium.ttf"),
    include_bytes!("../../content/fonts/GeistMono-Bold.ttf"),
    include_bytes!("../../content/fonts/SourceCodePro-Medium.ttf"),
    include_bytes!("../../content/fonts/SourceCodePro-Bold.ttf"),
    include_bytes!("../../content/fonts/FiraCode-Medium.ttf"),
    include_bytes!("../../content/fonts/FiraCode-Bold.ttf"),
    include_bytes!("../../content/fonts/Nunito-Regular.ttf"),
    include_bytes!("../../content/fonts/Merriweather-Regular.ttf"),
    include_bytes!("../../content/fonts/SourceCodePro-Regular.ttf"),
    include_bytes!("../../content/fonts/FiraCode-Regular.ttf"),
];

/// Registers the bundled font families on the UI thread before creating the interface.
pub fn install_fonts() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let mut collection = shared_collection();
        for bytes in BUNDLED_FONT_DATA {
            collection.register_fonts(Blob::new(Arc::new(bytes)), None);
        }
    });
}
