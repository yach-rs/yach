use gpui::{ElementId, px};
use gpui_kit::component::{
    Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
};

/// Where an application navigation control leads; each place has its own glyph.
#[derive(Clone, Copy)]
pub(crate) enum Destination {
    Dashboard,
    Project,
    /// A step back within the same page, such as a list behind an opened record.
    Previous,
}

/// The application-wide navigation control: an icon-only ghost button naming its destination on hover.
pub(crate) fn nav_button(id: impl Into<ElementId>, destination: Destination, label: &'static str) -> Button {
    let icon = match destination {
        Destination::Dashboard => Icon::default().data(SQUARES_FOUR),
        Destination::Project => Icon::default().data(FOLDER),
        Destination::Previous => Icon::new(IconName::ChevronLeft),
    };
    Button::new(id)
        .ghost()
        .small()
        .icon(icon.with_size(px(16.0)))
        .accessibility_label(label)
        .tooltip(label)
}

// Phosphor Icons, Copyright (c) 2023 Phosphor Icons, MIT License (full text in ticket/frame.rs).
const SQUARES_FOUR: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M104,40H56A16,16,0,0,0,40,56v48a16,16,0,0,0,16,16h48a16,16,0,0,0,16-16V56A16,16,0,0,0,104,40Zm0,64H56V56h48v48Zm96-64H152a16,16,0,0,0-16,16v48a16,16,0,0,0,16,16h48a16,16,0,0,0,16-16V56A16,16,0,0,0,200,40Zm0,64H152V56h48v48Zm-96,32H56a16,16,0,0,0-16,16v48a16,16,0,0,0,16,16h48a16,16,0,0,0,16-16V152A16,16,0,0,0,104,136Zm0,64H56V152h48v48Zm96-64H152a16,16,0,0,0-16,16v48a16,16,0,0,0,16,16h48a16,16,0,0,0,16-16V152A16,16,0,0,0,200,136Zm0,64H152V152h48v48Z"/></svg>"#;
const FOLDER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M216,72H131.31L104,44.69A15.86,15.86,0,0,0,92.69,40H40A16,16,0,0,0,24,56V200.62A15.4,15.4,0,0,0,39.38,216H216.89A15.13,15.13,0,0,0,232,200.89V88A16,16,0,0,0,216,72ZM40,56H92.69l16,16H40ZM216,200H40V88H216Z"/></svg>"#;
