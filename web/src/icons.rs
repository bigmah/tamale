//! The page's icons: 16-unit line drawings the stylesheet strokes.

use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum I {
    Check,
    Cross,
    Chev,
    Open,
    Close,
    Spark,
    Reload,
    Expand,
    Edit,
    Download,
    Shrink,
    Chat,
    Back,
    Wave,
    Mic,
    MicOff,
    Gear,
    Hangup,
    Play,
    Up,
    Folder,
    Split,
    Code,
    Artifacts,
    Power,
    Jump,
    Film,
    Sparkles,
    Learn,
    Plus,
    Board,
    Trash,
    Machine,
    Help,
    Gauge,
    Bulb,
    Shield,
    Plug,
    Target,
    Undo,
    FolderMinus,
    Wrench,
    Toque,
    History,
    Copy,
    Exit,
    Commands,
    Lock,
    Unlock,
    More,
    Screens,
    Remote,
    Skip,
    Queue,
    Pause,
    Down,
    Grip,
}

fn paths(i: I) -> &'static [&'static str] {
    match i {
        I::Lock => &[
            "M4 7.25h8c.41 0 .75.34.75.75v4.75c0 .41-.34.75-.75.75H4a.75.75 0 0 1-.75-.75V8c0-.41.34-.75.75-.75Z",
            "M5.5 7.25V5a2.5 2.5 0 0 1 5 0v2.25",
        ],
        // The same with its shackle swung open.
        I::Unlock => &[
            "M4 7.25h8c.41 0 .75.34.75.75v4.75c0 .41-.34.75-.75.75H4a.75.75 0 0 1-.75-.75V8c0-.41.34-.75.75-.75Z",
            "M5.5 7.25V5a2.5 2.5 0 0 1 4.85-.85",
        ],
        // Two chevrons, one after the other: on past what's skipped.
        I::Skip => &["m3.5 4 4 4-4 4", "m8.5 4 4 4-4 4"],
        // A list with one more put on the end of it: lined up to be done.
        I::Queue => &["M2.5 4h8.5M2.5 8h5.5M2.5 12h4", "M11.5 9v5M9 11.5h5"],
        I::Pause => &["M5.75 3.5v9M10.25 3.5v9"],
        I::Down => &["M8 3v10M3.5 8.5 8 13l4.5-4.5"],
        // Six dots to take hold of.
        I::Grip => &["M6 4h.01M10 4h.01M6 8h.01M10 8h.01M6 12h.01M10 12h.01"],
        // Three dots, each a line too short to be anything else.
        I::More => &["M3.5 8h.01M8 8h.01M12.5 8h.01"],
        // Two screens side by side.
        I::Screens => &[
            "M2 3.5h5c.28 0 .5.22.5.5v4c0 .28-.22.5-.5.5H2a.5.5 0 0 1-.5-.5V4c0-.28.22-.5.5-.5Z",
            "M9 7.5h5c.28 0 .5.22.5.5v4c0 .28-.22.5-.5.5H9a.5.5 0 0 1-.5-.5V8c0-.28.22-.5.5-.5Z",
        ],
        I::Check => &["m3.5 8.5 3 3 6-7"],
        // A globe: the session out where your other machines can open it.
        I::Remote => &[
            "M8 1.75a6.25 6.25 0 1 0 0 12.5a6.25 6.25 0 0 0 0-12.5Z",
            "M1.75 8h12.5M8 1.75c1.7 1.7 2.5 3.8 2.5 6.25s-.8 4.55-2.5 6.25c-1.7-1.7-2.5-3.8-2.5-6.25S6.3 3.45 8 1.75Z",
        ],
        I::Cross => &["m4.5 4.5 7 7M11.5 4.5l-7 7"],
        I::Chev => &["m6 3.5 4.5 4.5L6 12.5"],
        I::Open => &[
            "M9.5 2.5h4v4M13.5 2.5 7.5 8.5M12 9.5v3.25c0 .41-.34.75-.75.75h-8a.75.75 0 0 1-.75-.75v-8c0-.41.34-.75.75-.75H6.5",
        ],
        I::Close => &["m4 4 8 8M12 4l-8 8"],
        I::Spark => &["M8 1.5 9.6 6.4 14.5 8 9.6 9.6 8 14.5 6.4 9.6 1.5 8l4.9-1.6Z"],
        I::Reload => &["M13.2 6.3A5.3 5.3 0 1 0 13 10M13.5 2.8v3.7H9.8"],
        I::Expand => &["M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10"],
        I::Edit => &["M10.5 2.5 13.5 5.5 6 13H3v-3ZM9 4l3 3"],
        I::Download => &["M8 2.5v8M4.5 7.5 8 11l3.5-3.5M3 13.5h10"],
        I::Shrink => &["M6 2.5V6H2.5M13.5 6H10V2.5M10 13.5V10h3.5M2.5 10H6v3.5"],
        I::Chat => &[
            "M2.5 3.75c0-.69.56-1.25 1.25-1.25h8.5c.69 0 1.25.56 1.25 1.25v6c0 .69-.56 1.25-1.25 1.25H7l-3 2.5V11h-.25c-.69 0-1.25-.56-1.25-1.25Z",
        ],
        I::Back => &["M10 3.5 5.5 8l4.5 4.5"],
        I::Wave => &["M2.5 6.5v3M5 4.5v7M7.75 2.5v11M10.5 5v6M13.25 6.75v2.5"],
        I::Mic => &[
            "M8 1.75a2.25 2.25 0 0 1 2.25 2.25v3.5a2.25 2.25 0 0 1-4.5 0V4A2.25 2.25 0 0 1 8 1.75Z",
            "M3.25 7.75a4.75 4.75 0 0 0 9.5 0M8 12.5v2",
        ],
        I::MicOff => &[
            "M10.25 6.5V4a2.25 2.25 0 0 0-4.4-.67M5.75 6.75v1a2.25 2.25 0 0 0 3.6 1.8M3.25 7.75a4.75 4.75 0 0 0 7.9 3.55M12.75 7.75c0 .5-.08 1-.22 1.45M8 12.5v2M2.5 2.5l11 11",
        ],
        I::Gear => &[
            "M8 5.75a2.25 2.25 0 1 1 0 4.5 2.25 2.25 0 0 1 0-4.5Z",
            "M8 1.75v1.5M8 12.75v1.5M14.25 8h-1.5M3.25 8h-1.5M12.42 3.58l-1.06 1.06M4.64 11.36l-1.06 1.06M12.42 12.42l-1.06-1.06M4.64 4.64 3.58 3.58",
        ],
        I::Hangup => {
            &["M1.75 9.25c3.5-3 9-3 12.5 0l-1.5 2-2.5-1v-1.75a7 7 0 0 0-4.5 0v1.75l-2.5 1Z"]
        }
        I::Play => &["M5 3.25v9.5L12.75 8Z"],
        I::Up => &["M8 13V3M3.5 7.5 8 3l4.5 4.5"],
        I::Folder => &[
            "M1.75 3h4.1l1.4 1.5h7a.75.75 0 0 1 .75.75v7.5a.75.75 0 0 1-.75.75H1.75a.75.75 0 0 1-.75-.75v-9A.75.75 0 0 1 1.75 3Z",
        ],
        I::Split => &[
            "M3.75 2.75h8.5c.97 0 1.75.78 1.75 1.75v7c0 .97-.78 1.75-1.75 1.75h-8.5C2.78 13.25 2 12.47 2 11.5v-7c0-.97.78-1.75 1.75-1.75Z",
            "M8 2.75v10.5",
        ],
        I::Code => &[
            "m5.6 6.7 6.2-3.6 1.5 2.6-6.2 3.6ZM2.6 9.1l3.3-1.9.9 1.6-3.3 1.9ZM8.4 3.8l1.4-.8M8.8 8.4 6.3 14M8.8 8.4l2.5 5.6",
        ],
        I::Artifacts => &[
            "M3.5 2.5h9A1.5 1.5 0 0 1 14 4v8a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 12V4a1.5 1.5 0 0 1 1.5-1.5Z",
            "M2 5.5h12M5 8.5h6M5 10.75h3.5",
        ],
        I::Power => &["M8 2.25v5.5M4.4 4.6a5 5 0 1 0 7.2 0"],
        I::Jump => &["M8 3v10M3.5 8.5 8 13l4.5-4.5"],
        I::Film => &[
            "M3.5 3.25h9a1.75 1.75 0 0 1 1.75 1.75v6a1.75 1.75 0 0 1-1.75 1.75h-9A1.75 1.75 0 0 1 1.75 11V5A1.75 1.75 0 0 1 3.5 3.25Z",
            "M6.5 6v4l3.5-2z",
        ],
        I::Sparkles => &[
            "M7 2.5 8.2 5.8 11.5 7 8.2 8.2 7 11.5 5.8 8.2 2.5 7 5.8 5.8z",
            "M12 10.5l.6 1.4 1.4.6-1.4.6-.6 1.4-.6-1.4-1.4-.6 1.4-.6z",
        ],
        I::Plus => &["M8 3v10M3 8h10"],
        // Three columns of cards: a factory's board.
        I::Trash => &[
            "M2.75 4.25h10.5M6.25 4.25V2.75h3.5v1.5",
            "M4 4.25l.6 8.6c.03.4.36.65.75.65h5.3c.4 0 .72-.25.75-.65l.6-8.6M6.75 7v4M9.25 7v4",
        ],
        I::Machine => &[
            "M2.75 3h10.5c.41 0 .75.34.75.75v6.5c0 .41-.34.75-.75.75H2.75a.75.75 0 0 1-.75-.75v-6.5c0-.41.34-.75.75-.75Z",
            "M5.5 13.5h5M8 11v2.5",
        ],
        I::Board => &[
            "M2.75 2.5h2.5c.41 0 .75.34.75.75v9.5c0 .41-.34.75-.75.75h-2.5a.75.75 0 0 1-.75-.75v-9.5c0-.41.34-.75.75-.75Z",
            "M8.75 2.5h-1.5a.75.75 0 0 0-.75.75v5.5c0 .41.34.75.75.75h1.5c.41 0 .75-.34.75-.75v-5.5a.75.75 0 0 0-.75-.75Z",
            "M13.25 2.5h-2.5a.75.75 0 0 0-.75.75v7.5c0 .41.34.75.75.75h2.5c.41 0 .75-.34.75-.75v-7.5a.75.75 0 0 0-.75-.75Z",
        ],
        I::Help => &[
            "M8 2.5a5.5 5.5 0 1 1 0 11 5.5 5.5 0 0 1 0-11Z",
            "M6.25 6.4a1.8 1.8 0 1 1 2.5 1.65c-.5.2-.75.6-.75 1.1v.35M8 11.25v.1",
        ],
        // A dial: how hard it thinks.
        I::Gauge => &["M2.9 11.75a5.5 5.5 0 1 1 10.2 0", "M8 9.5l2.75-3"],
        I::Bulb => &[
            "M6 11.5h4M6.5 13.75h3M6 11.5v-1.3C4.8 9.4 4 8.1 4 6.5a4 4 0 0 1 8 0c0 1.6-.8 2.9-2 3.7v1.3",
        ],
        I::Shield => &["M8 1.75 13 3.5v4c0 3.1-2.1 5.6-5 6.75C5.1 13.1 3 10.6 3 7.5v-4Z"],
        I::Plug => &[
            "M5.75 1.75v3M10.25 1.75v3",
            "M3.75 4.75h8.5v2.5a4.25 4.25 0 0 1-8.5 0ZM8 11.5v2.75",
        ],
        I::Target => &[
            "M8 2.5a5.5 5.5 0 1 1 0 11 5.5 5.5 0 0 1 0-11Z",
            "M8 6a2 2 0 1 1 0 4 2 2 0 0 1 0-4Z",
        ],
        I::Undo => &["M5.5 3.5 2.5 6.5l3 3", "M2.5 6.5h7a3.5 3.5 0 0 1 0 7H7"],
        I::FolderMinus => &[
            "M1.75 3h4.1l1.4 1.5h7a.75.75 0 0 1 .75.75v7.5a.75.75 0 0 1-.75.75H1.75a.75.75 0 0 1-.75-.75v-9A.75.75 0 0 1 1.75 3Z",
            "M5.75 8.75h4.5",
        ],
        I::Wrench => &[
            "M10.25 2.25a3.25 3.25 0 0 0-3 4.4L2.6 11.3a1.35 1.35 0 0 0 1.9 1.9L9.15 8.55a3.25 3.25 0 0 0 4.4-3l-1.85 1.7-2-.6-.5-2 1.75-1.85a3.2 3.2 0 0 0-.7-.55Z",
        ],
        // The chef's toque, drawn small.
        I::Toque => &[
            "M5 10.5C3.3 10.1 2 8.7 2 7a3 3 0 0 1 3.9-2.85 3 3 0 0 1 4.2 0A3 3 0 0 1 14 7c0 1.7-1.3 3.1-3 3.5",
            "M5 10.5h6v3H5Z",
        ],
        I::History => &[
            "M2.75 8a5.25 5.25 0 1 0 1.6-3.8M2.5 2.5v2.75h2.75",
            "M8 5v3.25l2 1.25",
        ],
        I::Copy => &[
            "M5.5 5.5h7a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-6a1 1 0 0 1 1-1Z",
            "M11.5 5.5v-2a1 1 0 0 0-1-1h-7a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h1",
        ],
        I::Exit => &[
            "M6.5 2.5h-3a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h3",
            "M10 5l3 3-3 3M13 8H6",
        ],
        // A slash in a key: the commands.
        I::Commands => &[
            "M3.5 2.5h9a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1v-9a1 1 0 0 1 1-1Z",
            "M9.75 5 6.25 11",
        ],
        // A mortarboard: a lesson.
        I::Learn => &[
            "M8 3 1.5 6 8 9l6.5-3z",
            "M4.25 7.4v3.1c0 .9 1.7 2 3.75 2s3.75-1.1 3.75-2V7.4",
            "M14.5 6v3.75",
        ],
    }
}

/// The icon `i`, as an inline SVG.
pub fn icon(i: I) -> Element {
    rsx! {
        svg { view_box: "0 0 16 16", "aria-hidden": "true",
            for d in paths(i).iter() {
                path { d: "{d}" }
            }
        }
    }
}

/// The send button's icon, which the stylesheet swaps for a stop square while the agent works.
pub fn send_icons() -> Element {
    rsx! {
        svg { class: "i-send", view_box: "0 0 16 16", "aria-hidden": "true", path { d: "M8 13V3M3.5 7.5 8 3l4.5 4.5" } }
        svg { class: "i-stop", view_box: "0 0 16 16", "aria-hidden": "true", rect { x: "4", y: "4", width: "8", height: "8", rx: "1.5" } }
    }
}

/// The chef's toque.
pub fn toque() -> Element {
    rsx! {
        svg { class: "toque", view_box: "0 0 64 64", "aria-hidden": "true",
            path { class: "toque-puff", d: "M19 41c-6.6-1.4-11.5-7.2-11.5-14 0-7.9 6.4-14.3 14.3-14.3 1.9 0 3.7.4 5.4 1.1C29.6 8.9 34.5 5.5 40.2 5.5c7.9 0 14.3 6.4 14.3 14.3 0 .6 0 1.1-.1 1.7 2.9 2 4.6 5.2 4.6 8.8 0 5.4-3.9 9.9-9 10.7" }
            path { class: "toque-body", d: "M19 41h31v9H19z" }
            path { class: "toque-pleat", d: "M27 31v10M34.5 29v12M42 31v10" }
            rect { class: "toque-band", x: "17", y: "50", width: "35", height: "8", rx: "2" }
        }
    }
}
