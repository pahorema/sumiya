//! Sumiya's icon set: one 24-point grid, a 1.6-point technical-pen stroke with square
//! caps and mitred joins, so the glyphs read as inked linework rather than soft UI icons.
use rune::Icon;

macro_rules! glyph {
    ($id:ident, $path:literal) => {
        pub static $id: Icon = Icon {
            name: stringify!($id),
            view: 24.,
            body: concat!(
                r#"<path stroke="currentColor" stroke-width="1.6" stroke-linecap="square" stroke-linejoin="miter" fill="none" d=""#,
                $path,
                r#""/>"#
            ),
        };
    };
}
macro_rules! solid {
    ($id:ident, $path:literal) => {
        pub static $id: Icon = Icon {
            name: stringify!($id),
            view: 24.,
            body: concat!(
                r#"<path fill="currentColor" fill-rule="evenodd" d=""#,
                $path,
                r#""/>"#
            ),
        };
    };
}

// Navigation
glyph!(
    LIBRARY,
    "M4 4h4v16H4z M10 4h4v16h-4z M16.2 7.3l3.4-.9 3 12.4-3.4.9z"
);
glyph!(HISTORY, "M4 5v5h5 M4.7 10a8 8 0 1 1-.5 4 M12 8v4.5l3 2");
glyph!(
    EXPLORE,
    "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z M15.6 8.4l-2.1 5.1-5.1 2.1 2.1-5.1z"
);
glyph!(
    EXTENSIONS,
    "M12 3l8 4.5v9L12 21l-8-4.5v-9z M4 7.5l8 4.5 8-4.5 M12 12v9"
);
glyph!(DOWNLOAD, "M12 4v11 M7.5 10.5L12 15l4.5-4.5 M5 20h14");
glyph!(
    SETTINGS,
    "M4 7h8 M17 7h3 M4 17h3 M12 17h8 M12 5h5v4h-5z M7 15h5v4H7z"
);

// Actions
glyph!(
    SEARCH,
    "M10.5 4a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13z M15.4 15.4L20 20"
);
glyph!(PLUS, "M12 5v14 M5 12h14");
glyph!(MINUS, "M5 12h14");
glyph!(CHECK, "M5 12.5l4.5 4.5L19 7.5");
glyph!(
    CHECK_ALL,
    "M2.5 12.5l4.5 4.5 M11 13l5.5-5.5 M9 12.5l4.5 4.5L22 8"
);
glyph!(CLOSE, "M6 6l12 12 M18 6L6 18");
glyph!(NEXT, "M9 5l7 7-7 7");
glyph!(PREV, "M15 5l-7 7 7 7");
glyph!(DOWN, "M6 9l6 6 6-6");
glyph!(BACK, "M20 12H5 M11 6l-6 6 6 6");
glyph!(MORE, "M5 11h2v2H5z M11 11h2v2h-2z M17 11h2v2h-2z");
glyph!(REFRESH, "M19.5 12a7.5 7.5 0 1 1-2.2-5.3 M18 3v4.5h-4.5");
glyph!(BOOKMARK, "M7 4h10v16l-5-4-5 4z");
solid!(BOOKMARK_ON, "M6 3h12v19l-6-4.8L6 22z");
glyph!(
    INCOGNITO,
    "M3 12c2.5-4.4 5.5-6.5 9-6.5s6.5 2.1 9 6.5c-2.5 4.4-5.5 6.5-9 6.5S5.5 16.400 3 12z M4 4l16 16"
);
glyph!(FILE, "M6 3h8l4 4v14H6z M14 3v4h4");
glyph!(FOLDER, "M3 6h7l2 3h9v10H3z");
glyph!(
    GRID,
    "M4 4h7v7H4z M13 4h7v7h-7z M4 13h7v7H4z M13 13h7v7h-7z"
);
glyph!(
    GRID_SMALL,
    "M4 4h4v4H4z M10 4h4v4h-4z M16 4h4v4h-4z M4 10h4v4H4z M10 10h4v4h-4z M16 10h4v4h-4z M4 16h4v4H4z M10 16h4v4h-4z M16 16h4v4h-4z"
);
glyph!(LIST, "M4 6h16 M4 12h16 M4 18h16");
glyph!(FILTER, "M4 6h16 M7 12h10 M10 18h4");
glyph!(PAUSE, "M8 5v14 M16 5v14");
glyph!(PLAY, "M7 5l12 7-12 7z");
glyph!(TRASH, "M5 7h14 M9 7V4h6v3 M7 7l1 13h8l1-13");
glyph!(PRIORITY, "M5 5h14 M12 20V9 M7.5 13.500L12 9l4.5 4.5");
glyph!(
    GLOBE,
    "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z M3 12h18 M12 3c-3.200 3-3.200 15 0 18 M12 3c3.200 3 3.200 15 0 18"
);
glyph!(SPARK, "M12 3l2 7 7 2-7 2-2 7-2-7-7-2 7-2z");
glyph!(EXPAND, "M4 9V4h5 M15 4h5v5 M20 15v5h-5 M9 20H4v-5");
glyph!(EXPORT, "M12 15V4 M7.5 8.500L12 4l4.5 4.5 M5 14v6h14v-6");
glyph!(MIGRATE, "M4 8h14 M14 4l4 4-4 4 M20 16H6 M10 12l-4 4 4 4");
glyph!(TAG, "M4 4h8l8 8-8 8-8-8z M8 8h1v1H8z");
glyph!(WARNING, "M12 3l10 18H2z M12 10v5 M12 17.500v.5");
glyph!(
    INFO,
    "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z M12 11v6 M12 7.200v.6"
);
glyph!(SPIN, "M12 3a9 9 0 0 1 9 9");

// Reader layouts
glyph!(PAGE_SINGLE, "M7 4h10v16H7z");
glyph!(PAGE_DOUBLE, "M3 5h9v14H3z M12 5h9v14h-9z");
glyph!(
    PAGE_VERTICAL,
    "M4 4h10v16H4z M19 7v10 M17 9l2-2 2 2 M17 15l2 2 2-2"
);
glyph!(PAGE_STRIP, "M8 2v20 M16 2v20 M8 8h8 M8 16h8");
glyph!(CHAPTER_PREV, "M18 6l-6 6 6 6 M8 5v14");
glyph!(CHAPTER_NEXT, "M6 6l6 6-6 6 M16 5v14");
glyph!(TO_LEFT, "M20 12H7 M12 7l-5 5 5 5 M3 5v14");
glyph!(TO_RIGHT, "M4 12h13 M12 7l5 5-5 5 M21 5v14");

// Sections and actions new in 0.3
glyph!(HOME, "M4 11l8-7 8 7v9h-5v-6H9v6H4z");
glyph!(UPDATES, "M6 17V11a6 6 0 0 1 12 0v6l2 2H4z M10 21h4");
glyph!(SHELVES, "M4 4h16v6H4z M4 14h7v6H4z M15 14h5v6h-5z");
glyph!(STATISTICS, "M4 20V4 M4 20h16 M8 17v-5 M12.5 17V8 M17 17v-7");
glyph!(SOURCES, "M4 5h16v5H4z M4 14h16v5H4z M7 7.5h1 M7 16.500h1");
glyph!(
    STAR,
    "M12 4l2.500 5.200 5.700.8-4.100 4 1 5.700L12 17l-5.100 2.700 1-5.700-4.100-4 5.700-.8z"
);
solid!(
    STAR_ON,
    "M12 3l2.900 5.900 6.500.9-4.700 4.600 1.100 6.500L12 17.900l-5.800 3 1.100-6.500L2.600 9.800l6.500-.9z"
);
glyph!(
    HEART,
    "M12 20C5 15 3.500 11.500 3.500 9a4.500 4.500 0 0 1 8.500-2a4.500 4.500 0 0 1 8.500 2c0 2.500-1.500 6-8.500 11z"
);
solid!(
    HEART_ON,
    "M12 21C4.500 15.500 2.700 11.800 2.700 9a5.300 5.300 0 0 1 9.300-3.500a5.300 5.300 0 0 1 9.300 3.500c0 2.800-1.800 6.500-9.300 12z"
);
glyph!(PIN, "M9 4h6l-1 6 4 4H6l4-4z M12 14v6");
glyph!(NOTE, "M5 4h14v11l-5 5H5z M14 20v-5h5 M8 9h8 M8 13h4");
glyph!(EDIT, "M4 20l1-4L16 5l3 3L8 19z M14 7l3 3");
glyph!(CALENDAR, "M4 6h16v14H4z M4 10h16 M8 3v4 M16 3v4");
glyph!(
    CLOCK,
    "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z M12 7v5.500l3.500 2"
);
glyph!(
    LINK,
    "M10 14l4-4 M8.500 11.500l-3 3a3 3 0 0 0 4 4l3-3 M15.500 12.500l3-3a3 3 0 0 0-4-4l-3 3"
);
glyph!(
    CLOUD,
    "M7 19a4 4 0 0 1-.5-8a6 6 0 0 1 11.300 1.500A3.500 3.500 0 0 1 17.500 19z"
);
glyph!(
    CLOUD_OFF,
    "M7 19a4 4 0 0 1-.5-8 M9.500 6.700a6 6 0 0 1 8.300 5.800a3.500 3.500 0 0 1 1.900 5.700 M4 4l16 16"
);
glyph!(
    USER,
    "M12 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8z M5 20c.5-4 3-6 7-6s6.500 2 7 6"
);
glyph!(
    CHIP,
    "M7 7h10v10H7z M10 3v4 M14 3v4 M10 17v4 M14 17v4 M3 10h4 M3 14h4 M17 10h4 M17 14h4"
);
glyph!(
    COMPONENTS,
    "M4 4h7v7H4z M4 13h7v7H4z M13 13h7v7h-7z M16.500 4v7 M13 7.500h7"
);
glyph!(PULSE, "M3 12h4l3-7 4 14 3-7h4");
glyph!(
    KEYBOARD,
    "M3 6h18v12H3z M6 10h1 M10 10h1 M14 10h1 M18 10h.5 M8 14h8"
);
glyph!(
    PALETTE,
    "M12 3a9 9 0 0 0 0 18c2 0 2-1.500 1.500-2.500S13 16 15 16h2.500c2 0 3.500-1.500 3.500-4c0-5-4-9-9-9z M8 9v1 M12 7v1 M16 9v1"
);
glyph!(
    SHIELD,
    "M12 3l8 3v6c0 5-3.500 8-8 9.500C7.500 20 4 17 4 12V6z"
);
glyph!(
    EYE,
    "M3 12c2.500-4.400 5.500-6.500 9-6.500s6.500 2.100 9 6.500c-2.500 4.400-5.500 6.500-9 6.500S5.500 16.400 3 12z M12 9.500a2.500 2.500 0 1 0 0 5a2.500 2.500 0 1 0 0-5z"
);
glyph!(
    LENS,
    "M10.500 4a6.500 6.500 0 1 0 0 13a6.500 6.500 0 1 0 0-13z M15.400 15.400L20 20 M10.500 8v5 M8 10.500h5"
);
glyph!(COMPARE, "M12 3v18 M4 6h5v12H4z M15 6h5v12h-5z");
glyph!(PANELS, "M4 4h16v6H4z M4 13h9v7H4z M16 13h4v7h-4z");
glyph!(TEXT, "M5 6V4h14v2 M12 4v16 M9 20h6");
glyph!(
    TRANSLATE,
    "M4 5h9 M8.500 3v2 M12 5c-1 4-3.500 6.500-7.500 8 M6 8c1 2 3 4 5.500 4.500 M12 21l4-9 4 9 M13.500 18h5"
);
glyph!(ADJUST, "M12 4v16 M12 4a8 8 0 0 1 0 16 M12 4a8 8 0 0 0 0 16");
glyph!(WINDOW, "M4 5h16v14H4z M4 9h16");
glyph!(SPLIT, "M4 5h16v14H4z M12 5v14");
glyph!(PRESENT, "M3 5h18v11H3z M12 16v4 M8 20h8");
glyph!(
    CLOCK_PLAY,
    "M12 3a9 9 0 1 0 9 9 M12 7v5l3 2 M17 3l4 2.500-4 2.500z"
);
glyph!(FOLDER_PLUS, "M3 6h7l2 3h9v10H3z M12 12v5 M9.500 14.500h5");
glyph!(RESTORE, "M4 5v5h5 M4.700 10a8 8 0 1 1-.5 4");
glyph!(COPY, "M8 8h12v12H8z M4 16V4h12");
glyph!(OPEN, "M10 5H5v14h14v-5 M14 4h6v6 M20 4l-9 9");
glyph!(
    DRAG,
    "M9 6h.5 M14.500 6h.5 M9 12h.5 M14.500 12h.5 M9 18h.5 M14.500 18h.5"
);
glyph!(ROW_TALL, "M4 5h16v5H4z M4 14h16v5H4z");
glyph!(ROWS, "M4 5h16 M4 9.700h16 M4 14.300h16 M4 19h16");
glyph!(UP, "M6 15l6-6 6 6");
glyph!(
    TROPHY,
    "M8 4h8v6a4 4 0 0 1-8 0z M8 6H4c0 3 1.500 5 4 5 M16 6h4c0 3-1.500 5-4 5 M12 14v4 M8 20h8"
);
glyph!(
    FLAME,
    "M12 3c1 4 5 6 5 11a5 5 0 0 1-10 0c0-2 1-3 2-4c0 2 1 3 2 3c1-3-1-6 1-10z"
);
glyph!(
    DICE,
    "M4 4h16v16H4z M8 8h1 M15 8h1 M11.500 11.500h1 M8 15h1 M15 15h1"
);
glyph!(MERGE, "M5 4v4c0 4 7 4 7 8v4 M19 4v4c0 4-7 4-7 8");
glyph!(SELECT, "M4 4h16v16H4z M8 12.500l3 3 5-6");
glyph!(SIDEBAR, "M4 5h16v14H4z M9 5v14");
glyph!(TAB_NEW, "M3 8h8V5h10v14H3z M12 11v5 M9.500 13.500h5");
glyph!(BATTERY, "M3 8h15v8H3z M20.500 11v2 M6 11v2 M9 11v2");
