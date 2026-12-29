//! Names of the choices defined in `sumiya-core`, so that no screen lists them again.
//!
//! The matches have no fallback: a new choice does not compile without a name here, and a
//! test checks that every name is in the language files.
use std::borrow::Cow;
use sumiya_core::*;

pub trait Named: Copy + 'static {
    /// Every choice, in the order it is offered.
    const CHOICES: &'static [Self];
    fn key(self) -> &'static str;
    fn name(self) -> Cow<'static, str> {
        crate::t(self.key())
    }
}

macro_rules! names {
    ($($type:ident { $($variant:ident => $key:literal),+ $(,)? })+) => {
        $(impl Named for $type {
            const CHOICES: &'static [Self] = &[$(Self::$variant),+];
            fn key(self) -> &'static str {
                match self { $(Self::$variant => $key),+ }
            }
        })+
        #[cfg(test)]
        pub(crate) fn all_keys() -> Vec<&'static str> {
            let mut keys = Vec::new();
            $(keys.extend($type::CHOICES.iter().map(|c| c.key()));)+
            keys
        }
    };
}

names! {
    Theme {
        System => "theme-system",
        Dark => "theme-dark",
        Light => "theme-light",
        Amoled => "theme-amoled",
        Custom => "theme-custom",
    }
    AccentChoice {
        Bubblegum => "accent-bubblegum",
        Saffron => "accent-saffron",
        Sky => "accent-sky",
        Windows => "accent-windows",
        Dynamic => "accent-dynamic",
        Custom => "accent-custom",
    }
    LibraryView {
        Grid => "view-grid",
        Compact => "view-compact",
        List => "view-list",
        Detailed => "view-detailed",
    }
    Motion {
        System => "motion-system",
        Full => "motion-full",
        Reduced => "motion-reduced",
    }
    CloseAction {
        Quit => "close-quit",
        Tray => "close-tray",
    }
    HomeSection {
        Continue => "home-section-continue",
        Releases => "home-section-releases",
        Added => "home-section-added",
        Favourites => "home-section-favourites",
        Collections => "home-section-collections",
        Suggestions => "home-section-suggestions",
        Statistics => "home-section-statistics",
    }
    WheelAction {
        ScrollThenTurn => "wheel-scroll-then-turn",
        Turn => "wheel-turn",
        Zoom => "wheel-zoom",
        Scroll => "wheel-scroll",
    }
    DoubleClick {
        Zoom => "double-click-zoom",
        Fullscreen => "double-click-fullscreen",
        FitWidth => "double-click-fit-width",
        None => "double-click-none",
    }
    SortKey {
        Title => "sort-title",
        LastRead => "sort-last-read",
        Added => "sort-added",
        Updated => "sort-updated",
        Unread => "sort-unread",
        Chapters => "sort-chapters",
        Progress => "sort-progress",
        Rating => "sort-rating",
        Author => "sort-author",
        Artist => "sort-artist",
        Year => "sort-year",
        Publication => "sort-publication",
        Source => "sort-source",
        Random => "sort-random",
        Manual => "sort-manual",
    }
    GroupBy {
        None => "group-none",
        Category => "group-category",
        State => "group-state",
        Source => "group-source",
        Author => "group-author",
        Genre => "group-genre",
        Language => "group-language",
        Publication => "group-publication",
        Year => "group-year",
        Tag => "group-tag",
        Work => "group-work",
    }
    ReadingState {
        Unset => "state-unset",
        Planned => "state-planned",
        Reading => "state-reading",
        Completed => "state-completed",
        Paused => "state-paused",
        Dropped => "state-dropped",
    }
    Publication {
        Unknown => "publication-unknown",
        Ongoing => "publication-ongoing",
        Completed => "publication-completed",
        Licensed => "publication-licensed",
        Finished => "publication-finished",
        Cancelled => "publication-cancelled",
        Hiatus => "publication-hiatus",
    }
    ContentKind {
        Manga => "kind-manga",
        Manhwa => "kind-manhwa",
        Manhua => "kind-manhua",
        Comic => "kind-comic",
        Artbook => "kind-artbook",
        Novel => "kind-novel",
        Unknown => "kind-unknown",
    }
    MarkKind {
        Bookmark => "mark-bookmark",
        Favourite => "mark-favourite",
    }
    DownloadState {
        Active => "download-active",
        Queued => "download-queued",
        Paused => "download-paused",
        Failed => "download-failed",
        Done => "download-done",
    }
    Mode {
        Single => "mode-single",
        Vertical => "mode-vertical",
        Double => "mode-double",
        Strip => "mode-strip",
    }
    Fit {
        Page => "fit-page",
        Width => "fit-width",
        Height => "fit-height",
        Original => "fit-original",
        Smart => "fit-smart",
    }
    Tone {
        None => "tone-none",
        Sepia => "tone-sepia",
        Invert => "tone-invert",
        Grayscale => "tone-grayscale",
        Night => "tone-night",
    }
    Backdrop {
        Theme => "backdrop-theme",
        Black => "backdrop-black",
        Gray => "backdrop-gray",
        White => "backdrop-white",
        Page => "backdrop-page",
        Auto => "backdrop-auto",
    }
    Separator {
        Card => "separator-card",
        Line => "separator-line",
        None => "separator-none",
    }
    PageTransition {
        None => "turn-none",
        Slide => "turn-slide",
        Fade => "turn-fade",
    }
    AutoMode {
        Off => "auto-mode-off",
        Needed => "auto-mode-needed",
        Always => "auto-mode-always",
    }
    PageFormat {
        Original => "page-format-original",
        Jpeg => "page-format-jpeg",
        Webp => "page-format-webp",
        Avif => "page-format-avif",
        Jxl => "page-format-jxl",
    }
    ExportFormat {
        Png => "page-format-png",
        Webp => "page-format-webp",
        Jxl => "page-format-jxl",
    }
    Noise {
        Off => "noise-off",
        Detect => "noise-detect",
        On => "noise-on",
    }
    Profile {
        Saver => "profile-saver",
        Speed => "profile-speed",
        Quality => "profile-quality",
        Maximum => "profile-maximum",
    }
    RuleField {
        Title => "rule-field-title",
        Author => "rule-field-author",
        Artist => "rule-field-artist",
        Genre => "rule-field-genre",
        Tag => "rule-field-tag",
        Category => "rule-field-category",
        Collection => "rule-field-collection",
        Language => "rule-field-language",
        Source => "rule-field-source",
        Scanlator => "rule-field-scanlator",
        Notes => "rule-field-notes",
        State => "rule-field-state",
        Publication => "rule-field-publication",
        Kind => "rule-field-kind",
        Rating => "rule-field-rating",
        Year => "rule-field-year",
        Chapters => "rule-field-chapters",
        Unread => "rule-field-unread",
        Saved => "rule-field-saved",
        Bookmarks => "rule-field-bookmarks",
        Progress => "rule-field-progress",
        AddedDays => "rule-field-added-days",
        ReadDays => "rule-field-read-days",
        UpdatedDays => "rule-field-updated-days",
        Favorite => "rule-field-favorite",
        Pinned => "rule-field-pinned",
        Local => "rule-field-local",
        Tracked => "rule-field-tracked",
    }
    RuleOp {
        Is => "rule-op-is",
        IsNot => "rule-op-is-not",
        Contains => "rule-op-contains",
        AtLeast => "rule-op-at-least",
        AtMost => "rule-op-at-most",
        Empty => "rule-op-empty",
        NotEmpty => "rule-op-not-empty",
    }
}
