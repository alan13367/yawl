//! Icons the component kit does not have, drawn on its 16 point grid.

use rune::Icon;

const fn icon(name: &'static str, body: &'static str) -> Icon {
    Icon {
        name,
        view: 16.0,
        body,
    }
}

/// The sails of `icon/yawl.svg`, without its background.
pub(crate) static LOGO: Icon = icon(
    "yawl-logo",
    r##"<path d="M9.53 0.66C5.32 3.66 1.90 8.45 0.95 14.39C4.00 15.23 7.05 15.18 9.95 14.39C9.47 9.97 9.31 5.29 9.53 0.66Z" fill="currentColor" stroke="currentColor" stroke-width="0.5" stroke-linejoin="round"/><path d="M10.95 5.71C13.63 7.61 15.15 10.50 15.05 13.97C12.63 15.18 9.53 15.34 6.84 14.39C9.10 12.44 10.58 9.39 10.95 5.71Z" fill="#3d7dff" fill-opacity="0.88"/>"##,
);
pub(crate) static BRANCH: Icon = icon(
    "yawl-branch",
    r#"<circle cx="5" cy="3.5" r="1.5" stroke="currentColor"/><circle cx="5" cy="12.5" r="1.5" stroke="currentColor"/><circle cx="11" cy="5.5" r="1.5" stroke="currentColor"/><path d="M5 5V11M11 7C11 9.5 5 8.5 5 11" stroke="currentColor"/>"#,
);
pub(crate) static CHAT: Icon = icon(
    "yawl-chat",
    r#"<path d="M2.5 3H13.5V11H7.5L4.5 13.5V11H2.5V3Z" stroke="currentColor" stroke-linejoin="round"/>"#,
);
pub(crate) static TERMINAL: Icon = icon(
    "yawl-terminal",
    r#"<path d="M1.75 3H14.25V13H1.75V3Z" stroke="currentColor" stroke-linejoin="round"/><path d="M4.5 6L6.5 8L4.5 10M8 10.25H11" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub(crate) static PENCIL: Icon = icon(
    "yawl-pencil",
    r#"<path d="M2.75 13.25L3.5 10.25L11 2.75L13.25 5L5.75 12.5L2.75 13.25Z" stroke="currentColor" stroke-linejoin="round"/><path d="M9.5 4.25L11.75 6.5" stroke="currentColor"/>"#,
);
pub(crate) static THOUGHT: Icon = icon(
    "yawl-thought",
    r#"<path d="M6 11.5C4.4 10.8 3.5 9.4 3.5 7.6C3.5 5 5.5 3 8 3S12.5 5 12.5 7.6C12.5 9.4 11.6 10.8 10 11.5V13.5H6V11.5Z" stroke="currentColor" stroke-linejoin="round"/><path d="M6 11.5H10" stroke="currentColor"/>"#,
);
pub(crate) static HELPER: Icon = icon(
    "yawl-helper",
    r#"<path d="M3 6H13V13H3V6Z" stroke="currentColor" stroke-linejoin="round"/><path d="M8 6V3M6.2 8.75V10.25M9.8 8.75V10.25" stroke="currentColor" stroke-linecap="round"/><circle cx="8" cy="2.5" r="0.9" fill="currentColor"/>"#,
);
pub(crate) static TOOL: Icon = icon(
    "yawl-tool",
    r#"<path d="M9.5 6.5C9 4.6 10.3 2.6 12.4 2.5L10.8 4.3L11.7 5.2L13.5 3.6C13.4 5.7 11.4 7 9.5 6.5ZM9.5 6.5L3.5 12.5" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" stroke-linecap="round"/>"#,
);
pub(crate) static GEAR: Icon = icon(
    "yawl-gear",
    r#"<path d="M2 4.5H8.5M12.5 4.5H14M2 11.5H3.5M7.5 11.5H14" stroke="currentColor" stroke-linecap="round"/><circle cx="10.5" cy="4.5" r="2" stroke="currentColor"/><circle cx="5.5" cy="11.5" r="2" stroke="currentColor"/>"#,
);
pub(crate) static DEVICE: Icon = icon(
    "yawl-device",
    r#"<path d="M4.5 1.75H11.5V14.25H4.5V1.75Z" stroke="currentColor" stroke-linejoin="round"/><path d="M7 12H9" stroke="currentColor" stroke-linecap="round"/>"#,
);
pub(crate) static PLUG: Icon = icon(
    "yawl-plug",
    r#"<path d="M4 5.5H12V8C12 10.2 10.2 12 8 12S4 10.2 4 8V5.5ZM6 5.5V2.5M10 5.5V2.5M8 12V14.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub(crate) static SEND: Icon = icon(
    "yawl-send",
    r#"<path d="M8 12.5V3.5M4 7.5L8 3.5L12 7.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub(crate) static STOP: Icon = icon(
    "yawl-stop",
    r#"<rect x="4.5" y="4.5" width="7" height="7" rx="1.5" fill="currentColor"/>"#,
);
pub(crate) static MORE: Icon = icon(
    "yawl-more",
    r#"<circle cx="3.5" cy="8" r="1.1" fill="currentColor"/><circle cx="8" cy="8" r="1.1" fill="currentColor"/><circle cx="12.5" cy="8" r="1.1" fill="currentColor"/>"#,
);
pub(crate) static UNDO: Icon = icon(
    "yawl-undo",
    r#"<path d="M5.5 3L2.5 6L5.5 9M2.5 6H9.5C11.7 6 13.5 7.6 13.5 9.5S11.7 13 9.5 13H6" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub(crate) static DOWN: Icon = icon(
    "yawl-down",
    r#"<path d="M8 3V12M4.5 8.5L8 12L11.5 8.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub(crate) static UP: Icon = icon(
    "yawl-up",
    r#"<path d="M8 13V4M4.5 7.5L8 4L11.5 7.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub(crate) static GLOBE: Icon = icon(
    "yawl-globe",
    r#"<circle cx="8" cy="8" r="6" stroke="currentColor"/><path d="M2 8H14M8 2C5 5 5 11 8 14C11 11 11 5 8 2Z" stroke="currentColor" stroke-linejoin="round"/>"#,
);
pub(crate) static WRAP: Icon = icon(
    "yawl-wrap",
    r#"<path d="M2.5 3.5H13.5M2.5 8H11.5C12.6 8 13.5 8.9 13.5 10S12.6 12 11.5 12H8M2.5 12H5M9.5 10.5L8 12L9.5 13.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
