# The words of Sumiya in English.
#
# Short, concrete sentences, no exclamation marks. Typographic apostrophe ’ and quotes “ ”.
# Every message has its section; new ones go at the end of it, in every language.

## Language and formats

# The name of the language, in the language itself.
language-self = English
format-decimal = .
format-group = ,
# Available: day, day2 (01), month, month-short, month2 (01), year, weekday.
format-date = { $day } { $month } { $year }
format-date-short = { $day2 }/{ $month2 }/{ $year }
format-day-month = { $day } { $month }
format-weekday-date = { $weekday } { $day } { $month }
format-month-year = { $month } { $year }
format-time = { $hour }:{ $minute }
format-date-time = { $date }, { $time }
format-percent = { $value }%
list-separator = { ", " }
list-and = { $first } and { $last }
month-1 = January
month-2 = February
month-3 = March
month-4 = April
month-5 = May
month-6 = June
month-7 = July
month-8 = August
month-9 = September
month-10 = October
month-11 = November
month-12 = December
month-short-1 = Jan
month-short-2 = Feb
month-short-3 = Mar
month-short-4 = Apr
month-short-5 = May
month-short-6 = Jun
month-short-7 = Jul
month-short-8 = Aug
month-short-9 = Sep
month-short-10 = Oct
month-short-11 = Nov
month-short-12 = Dec
# Monday is 1.
weekday-1 = Monday
weekday-2 = Tuesday
weekday-3 = Wednesday
weekday-4 = Thursday
weekday-5 = Friday
weekday-6 = Saturday
weekday-7 = Sunday
weekday-short-1 = Mon
weekday-short-2 = Tue
weekday-short-3 = Wed
weekday-short-4 = Thu
weekday-short-5 = Fri
weekday-short-6 = Sat
weekday-short-7 = Sun
relative-now = just now
relative-minutes = { $count ->
    [one] 1 minute ago
   *[other] { $count } minutes ago
}
relative-in-minutes = { $count ->
    [one] in 1 minute
   *[other] in { $count } minutes
}
relative-hours = { $count ->
    [0] a moment ago
    [one] 1 hour ago
   *[other] { $count } hours ago
}
relative-in-hours = { $count ->
    [0] in a moment
    [one] in 1 hour
   *[other] in { $count } hours
}
relative-yesterday = yesterday
relative-tomorrow = tomorrow
relative-days = { $count ->
    [one] 1 day ago
   *[other] { $count } days ago
}
relative-in-days = { $count ->
    [one] in 1 day
   *[other] in { $count } days
}
duration-seconds = { $count } s
duration-minutes = { $count } min
duration-hours = { $count } h
duration-hours-and = { $count } h { $rest } min
duration-days = { $count ->
    [one] 1 day
   *[other] { $count } days
}
duration-days-and = { $count ->
    [one] 1 day and { $rest } h
   *[other] { $count } days and { $rest } h
}
size-b = { $size ->
    [one] 1 byte
   *[other] { $size } bytes
}
size-kb = { $size } KB
size-mb = { $size } MB
size-gb = { $size } GB
size-tb = { $size } TB
size-per-second = { $size }/s

## Languages

lang-all = Several languages
lang-other = Other language
lang-en = English
lang-it = Italian
lang-ja = Japanese
lang-ko = Korean
lang-zh = Chinese
lang-zh-hans = Simplified Chinese
lang-zh-hant = Traditional Chinese
lang-zh-cn = Simplified Chinese
lang-zh-tw = Traditional Chinese
lang-zh-hk = Chinese (Hong Kong)
lang-es = Spanish
lang-es-419 = Spanish (Latin America)
lang-pt = Portuguese
lang-pt-br = Portuguese (Brazil)
lang-pt-pt = Portuguese (Portugal)
lang-fr = French
lang-de = German
lang-nl = Dutch
lang-pl = Polish
lang-ru = Russian
lang-uk = Ukrainian
lang-be = Belarusian
lang-bg = Bulgarian
lang-cs = Czech
lang-sk = Slovak
lang-sl = Slovenian
lang-hr = Croatian
lang-sr = Serbian
lang-bs = Bosnian
lang-cnr = Montenegrin
lang-mk = Macedonian
lang-sq = Albanian
lang-ro = Romanian
lang-hu = Hungarian
lang-el = Greek
lang-tr = Turkish
lang-ar = Arabic
lang-he = Hebrew
lang-iw = Hebrew
lang-fa = Persian
lang-hi = Hindi
lang-bn = Bengali
lang-ta = Tamil
lang-te = Telugu
lang-ml = Malayalam
lang-ne = Nepali
lang-ur = Urdu
lang-th = Thai
lang-vi = Vietnamese
lang-id = Indonesian
lang-in = Indonesian
lang-ms = Malay
lang-jv = Javanese
lang-fil = Filipino
lang-tl = Tagalog
lang-ceb = Cebuano
lang-my = Burmese
lang-km = Khmer
lang-lo = Lao
lang-mn = Mongolian
lang-ka = Georgian
lang-hy = Armenian
lang-az = Azerbaijani
lang-kk = Kazakh
lang-uz = Uzbek
lang-cv = Chuvash
lang-ca = Catalan
lang-eu = Basque
lang-gl = Galician
lang-da = Danish
lang-sv = Swedish
lang-no = Norwegian
lang-nb = Norwegian
lang-fi = Finnish
lang-is = Icelandic
lang-et = Estonian
lang-lv = Latvian
lang-lt = Lithuanian
lang-ga = Irish
lang-la = Latin
lang-eo = Esperanto
lang-af = Afrikaans
lang-sw = Swahili

## Common words

ok = OK
yes = Yes
no = No
on = On
off = Off
auto = Automatic
none = None
all = All
any = Any
other = Other
more = More
less = Less
unknown = Unknown
never = Never
always = Always
default = Default
custom = Custom
unlimited = Unlimited
cancel = Cancel
discard-title = Discard changes?
discard-body = Your changes have not been saved.
discard = Discard
confirm = Confirm
close = Close
save = Save
done = Done
apply = Apply
reset = Reset
clear = Clear
create = Create
edit = Edit
rename = Rename
remove = Remove
delete = Delete
undo = Undo
cut = Cut
copy = Copy
select-all = Select all
select-none = Clear selection
select = Select
selected-count = { NUMBER($count) } selected
open = Open
open-file = Open file
open-folder = Open folder
show-in-folder = Show in folder
choose-folder = Choose folder
folder-in-app = In Sumiya
import = Import
export = Export
install = Install
uninstall = Uninstall
update = Update
refresh = Refresh
retry = Try again
continue = Continue
skip = Skip
back = Back
forward = Forward
next = Next
previous = Previous
start = Start
stop = Stop
pause = Pause
resume = Resume
search = Search
filter = Filter
filters = Filters
sort = Sort
group = Group
options = Options
details = Details
name = Name
description = Description
title = Title
author = Author
artist = Artist
language = Language
source = Source
rating = Rating
rating-none = No rating
date = Date
size = Size
status = Status
version = Version
folder = Folder
file = File
page = Page
pages = Pages
chapter = Chapter
chapters = Chapters
volume = Volume
loading = Loading
working = Working
copied = Copied
saved = Saved
restore = Restore
ascending = Ascending
descending = Descending
drag-to-reorder = Drag to change the order
move-up = Move up
move-down = Move down
titles-count = { $count ->
    [one] 1 title
   *[other] { NUMBER($count) } titles
}
chapters-count = { $count ->
    [one] 1 chapter
   *[other] { NUMBER($count) } chapters
}
pages-count = { $count ->
    [one] 1 page
   *[other] { NUMBER($count) } pages
}
sources-count = { $count ->
    [one] 1 source
   *[other] { NUMBER($count) } sources
}
results-count = { $count ->
    [0] No results
    [one] 1 result
   *[other] { NUMBER($count) } results
}
days-count = { $count ->
    [one] 1 day
   *[other] { NUMBER($count) } days
}
hours-count = { $count ->
    [one] 1 hour
   *[other] { NUMBER($count) } hours
}
minutes-count = { $count ->
    [one] 1 minute
   *[other] { NUMBER($count) } minutes
}
of-total = { $done } of { $total }
languages-count = { $count ->
    [one] 1 language
   *[other] { NUMBER($count) } languages
}
list-and-more = { $list } and { $count } more
latency-ms = { $time } ms
latency-s = { $time } s

## Navigation

nav-home = Home
nav-library = Library
nav-collections = Collections
nav-updates = Updates
nav-history = History
nav-discover = Discover
discover-unavailable = Some lists could not load
discover-options = Choose sources
nav-sources = Sources
nav-extensions = Extensions
nav-downloads = Downloads
nav-statistics = Statistics
nav-marks = Bookmarks
nav-settings = Settings
nav-search = Search
nav-more = More
new-tab = New tab
close-tab = Close tab
close-other-tabs = Close other tabs
duplicate-tab = Duplicate tab
move-to-new-window = Move to a new window
open-in-new-tab = Open in a new tab
open-in-new-window = Open in a new window
offline-mode-on = Offline mode
incognito-on = Incognito
press-to-turn-off = Press to turn off
drop-to-open = Drop to open
comic-files = Comics and images

## Commands

# Shown in the palette, in menus and in the list of shortcuts.
palette-hint = Search titles and commands
palette-hint-android = Title or command
search-everywhere-for = Search for “{ $text }” in every source
command-palette = Search titles and commands
command-home = Go to home
command-library = Go to library
command-updates = Go to updates
command-history = Go to history
command-discover = Go to discover
command-search = Search every source
command-sources = Go to sources
command-collections = Go to collections
command-marks = Go to bookmarks
command-extensions = Go to extensions
command-downloads = Go to downloads
command-statistics = Go to statistics
command-settings = Open settings
command-open-file = Open a file
command-open-folder = Open a folder
command-back = Back
command-forward = Forward
command-new-tab = New tab
command-close-tab = Close tab
command-next-tab = Next tab
command-previous-tab = Previous tab
command-new-window = New window
command-fullscreen = Full screen
command-sidebar = Collapse or expand the sidebar
command-incognito = Turn incognito on or off
command-offline = Turn offline mode on or off
command-keyboard-help = Keyboard shortcuts
command-quit = Quit Sumiya
command-page-next = Next page
command-page-previous = Previous page
command-reader-options = Reading options
command-reader-next = Read on
command-reader-previous = Read back
command-reader-forward = Forward by a screenful
command-reader-backward = Back by a screenful
command-reader-left = To the left
command-reader-right = To the right
command-reader-up = Up
command-reader-down = Down
command-reader-first = First page
command-reader-last = Last page
command-reader-go = Go to page
command-reader-return = Back to where you were
command-reader-return-forward = Repeat the jump
command-reader-chapter-next = Next chapter
command-reader-chapter-previous = Previous chapter
command-reader-advance = Automatic advance
command-reader-advance-slower = Slower advance
command-reader-advance-faster = Faster advance
command-reader-zoom-in = Zoom in
command-reader-zoom-out = Zoom out
command-reader-zoom-reset = Normal zoom
command-reader-peek = Zoom while held
command-reader-lens = Magnifier
command-reader-guided = Read panel by panel
command-reader-single = Single page
command-reader-vertical = Single page, downwards
command-reader-double = Double page
command-reader-strip = Continuous strip
command-reader-mode = Change layout
command-reader-direction = Change reading direction
command-reader-fit = Change fit
command-reader-crop = Trim margins
command-reader-split = Split wide pages
command-reader-shift-pairs = Shift page pairs by one
command-reader-immersive = Show or hide the bars
command-reader-present = Presentation
command-reader-chapters = Chapter list
command-reader-pages = Page thumbnails
command-reader-upscale = Show original or enhanced
command-reader-compare = Compare with the original
command-reader-compare-side = Original and enhanced side by side
command-reader-compare-pages = Put two pages side by side
command-reader-text = Show the text of the page
command-reader-translate = Translate the page
command-reader-bookmark = Add or remove a bookmark
command-reader-favourite = Add or remove a favourite page
command-reader-note = Write a note on the page
command-reader-copy = Copy the page
command-reader-save = Save the page as an image
command-reader-cover = Use the page as the cover
command-reader-folder = Show the chapter in its folder
command-reader-download = Download the chapter
command-reader-mark-read = Mark the chapter as read
command-reader-window = Open in another window
command-reader-title = Go to the title’s page
command-reader-retry = Load failed pages again
command-reader-restart = Start the chapter over

## Keyboard help

shortcuts-title = Keyboard shortcuts
shortcuts-general = General
shortcuts-reader = Reading
shortcuts-hint = Press a shortcut to change it
shortcuts-hint-android = Connect a keyboard, tap a shortcut and press the new keys
shortcuts-press = Press the new keys
shortcuts-none = No keys
shortcuts-add = Add keys
shortcuts-in-use = Already used by “{ $command }”
shortcuts-reset = Restore default keys
shortcuts-reset-all = Restore all shortcuts
key-ctrl = Ctrl
key-shift = Shift
key-alt = Alt
key-space = Space
key-enter = Enter
key-escape = Esc
key-backspace = Backspace
key-delete = Delete
key-insert = Insert
key-tab = Tab
key-home = Home
key-end = End
key-pageup = Page up
key-pagedown = Page down
key-left = Left arrow
key-right = Right arrow
key-up = Up arrow
key-down = Down arrow
key-browserback = Back key
key-browserforward = Forward key
shortcuts-remove = Remove these keys
shortcuts-take = Use them here
shortcuts-shared = While reading, { $keys } does “{ $command }”
shortcuts-filter = Search for a command or a key
shortcuts-filter-android = Command or key
shortcuts-print = Printable version
shortcuts-print-android = Save printable version
shortcuts-reset-body = The keys you chose go back to the defaults.

## Home

home-section-continue = Continue reading
home-section-releases = New chapters
home-section-added = Recently added
home-section-favourites = Favourites
home-section-collections = Collections
home-section-suggestions = Suggestions
home-section-statistics = This week
home-edit = Edit home page
home-edit-hint = Choose what to show and in which order
home-see-all = See all
home-page-left = Page { $page } of { $pages }
home-because = Because you read { $title }
home-hide = Hide from home
home-new-count = { NUMBER($count) } new chapters, { $when }

## Library

library-search = Search library
library-update = Check for new chapters
library-updating = Checking { $done } of { $total }
library-updated = { $count ->
    [0] No new chapters
    [one] 1 new chapter
   *[other] { NUMBER($count) } new chapters
}
library-update-failed = { $count ->
    [one] 1 title not updated
   *[other] { NUMBER($count) } titles not updated
}
library-add = Add to library
library-in = In library
library-remove = Remove from library
library-folders = Library folders
library-folders-hint = Comics in these folders appear in your library. Files stay where they are.
library-folder-add = Add folder
library-folder-remove = Stop following this folder
library-folder-scan = Check now
library-folder-missing = Folder not available
library-duplicates = Duplicates
library-duplicates-none = No duplicates found
library-duplicates-ignore = Not the same work
imported-titles = { $count ->
    [0] No titles imported
    [one] 1 title imported
   *[other] { NUMBER($count) } titles imported
}
view-grid = Grid
view-list = List
view-compact = Compact
view-detailed = Detailed
filter-all = All
filter-unread = Unread
filter-saved = Downloaded
filter-bookmarked = With bookmarks
filter-local = On this computer
filter-local-android = On this device
filter-clear = Clear filters
filter-save-as-collection = Save as collection
sort-title = Title
sort-last-read = Last read
sort-unread = Unread
sort-chapters = Number of chapters
sort-author = Author
sort-added = Date added
sort-updated = Latest chapter
sort-rating = Rating
sort-year = Year
sort-progress = Progress
sort-source = Source
sort-artist = Artist
sort-publication = Publication status
sort-random = Random
sort-manual = Manual order
group-none = No grouping
group-category = Category
group-state = Reading status
group-source = Source
group-author = Author
group-genre = Genre
group-language = Language
group-publication = Publication
group-year = Year
group-tag = Tag
group-work = Work
group-rest = Ungrouped
state-unset = No status
state-planned = Planned
state-reading = Reading
state-completed = Completed
state-paused = Paused
state-dropped = Dropped
publication-unknown = Unknown status
publication-ongoing = Ongoing
publication-completed = Completed
publication-licensed = Licensed
publication-finished = Publishing finished
publication-cancelled = Cancelled
publication-hiatus = On hiatus
kind-unknown = Unknown kind
kind-manga = Manga
kind-manhwa = Manhwa
kind-manhua = Manhua
kind-comic = Comic
kind-artbook = Artbook
kind-novel = Novel
library-random = Open a random title
library-shuffle = Shuffle again
library-look = Library appearance
library-options = Filters, order and view
library-view = View
library-on-covers = On covers
library-drop-here = Drop titles here to add them
library-duplicates-explain = Keep a single edition, or link them: all of them stay in your library and lead to each other.
duplicate-same-title = Same title
duplicate-same-alias = One is another name of the other
duplicate-similar-title = Similar title, same author
duplicate-join = Link editions
duplicate-keep = Keep only this one
imported-books = { $count ->
    [0] No new comics in this folder
    [one] 1 comic added
   *[other] { NUMBER($count) } comics added
}
imported-books-failed = { $count ->
    [one] 1 file cannot be read
   *[other] { NUMBER($count) } files cannot be read
}
filter-pinned = Pinned
filter-bookmarked-short = Bookmarked
filter-search = Search filters
filter-without = Except: { $name }
filter-remove = Remove filter { $name }
filter-every = All of them
filter-more = { NUMBER($count) } more
filter-rating-from = { $stars } stars and up
filter-year-from = From { $year }
filter-year-to = To { $year }
group-by = By { $name }
group-select = Select group
groups-fold = Collapse all groups
groups-unfold = Expand all groups
stars-count = { $count ->
    [one] 1 star
   *[other] { $count } stars
}
sources-local-short = Computer
sources-local-short-android = Device
duplicate-read = Read
filter-ignore = Ignore
filter-include = Include
filter-exclude = Exclude
filter-set-save = Save these filters
filter-set-text = You will find them at the top of this source’s filters. A name already in use replaces the filters saved under it.
filter-set-lost = { $count ->
    [one] 1 saved filter no longer exists in this source
   *[other] { NUMBER($count) } saved filters no longer exist in this source
}

## Title page

title-read = Read
title-resume = Resume
title-read-again = Read again
title-synopsis = Synopsis
title-genres = Genres
title-year = Year
title-publisher = Publisher
title-aliases = Other titles
title-kind = Kind
title-state = Reading status
title-publication = Publication
title-notes = Notes
title-notes-hint = Write a note about this title
title-time = Reading time
title-pin = Pin to top
title-unpin = Unpin
title-edit = Edit details
title-edit-hint = Changes stay on this computer and survive updates
title-edit-hint-android = Changes stay on this device and survive updates
title-cover-change = Change cover
title-cover-reset = Original cover
title-editions = Other sources
title-editions-find = Look in other sources
title-unlink = Unlink
title-migrate = Move to another source
title-migrate-here = Move to this source
title-migrate-keeps = Categories, rating, notes and read chapters move to the new source
title-migrated = Title moved to { $source }
title-refresh = Refresh details and chapters
title-go-on = Continue
title-left = { $count ->
    [one] 1 to read
   *[other] { NUMBER($count) } to read
}
title-no-chapters = No chapters
title-by-person = Titles by { $name }
title-progress = Your progress
title-pace = Pace
title-pace-value = { $pages ->
    [one] { $pages } page a minute
   *[other] { $pages } pages a minute
}
title-time-left = Time to finish
title-about = about { $time }
title-first-read = First read
title-next-release = Next chapter
title-refreshed = Details refreshed
title-genres-hint = Genres, separated by commas
title-aliases-hint = One title per line
title-edit-many = { $count ->
    [one] Edit 1 title
   *[other] Edit { NUMBER($count) } titles
}
title-edit-various = Different values
title-edit-reset-field = Restore from the source
title-edit-returned = Will be restored from the source
title-cover-file = From a file
title-cover-paste = From the clipboard
title-cover-page = From a page
title-cover-use = Use as cover
title-cover-no-pages = Download or open a chapter to choose one of its pages
title-migrate-do = Move to this source
migrate-none = No other source has this title yet. Look for it in other sources and link it.
migrate-comparing = Comparing chapters
migrate-matched = { $count ->
    [0] No chapters match
    [one] 1 chapter matches
   *[other] { NUMBER($count) } chapters match
}
migrate-left = { $count ->
    [one] 1 read chapter is missing from the other source
   *[other] { NUMBER($count) } read chapters are missing from the other source
}
title-prefer = Use as preferred source
title-prefer-this = Prefer this one
title-preferred = Preferred source
title-open = Open the page of the title
title-synopsis-more = Show the whole synopsis

## Chapters

chapter-search = Search chapters
chapter-number = Chapter { $number }
chapter-volume-number = Volume { $volume }, chapter { $number }
chapter-volume = Volume { $volume }
chapter-page-of = Page { $page } of { $pages }
chapter-unread = Unread
chapter-read = Read
chapter-saved = Downloaded
chapter-new = New
chapter-group = Scanlator
chapter-all-groups = All scanlators
chapter-hide-groups = Hide scanlators
chapter-newest-first = Newest first
chapter-oldest-first = Oldest first
chapter-mark-read = Mark as read
chapter-mark-unread = Mark as unread
chapter-mark-earlier = Mark earlier chapters as read
chapter-mark-all = Mark all as read
chapter-bookmark = Add bookmark
chapter-unbookmark = Remove bookmark
chapter-download = Download
chapter-download-next = { $count ->
    [one] Download the next one
   *[other] Download the next { NUMBER($count) }
}
chapter-download-unread = Download unread
chapter-download-delete = Delete downloaded files
chapter-export = Export as CBZ
chapter-missing = { $count ->
    [one] 1 chapter missing
   *[other] { NUMBER($count) } chapters missing
}
chapter-from-start = Open from the start
chapter-go-current = Go to your current chapter
chapter-mark-all-unread = Mark all as unread
chapter-mark-volume = Mark volume as read
chapter-no-volume = Not in a volume
chapter-download-missing = Download the missing ones
chapter-download-volume = Download a volume
chapter-download-range = Download a range
range-from = From chapter
range-to = To chapter
page-not-available = Page not available

## Collections, categories and tags

collection-new = New collection
collection-new-smart = New smart collection
collection-smart = Smart collection
collection-smart-hint = Fills itself with the titles that match its rules
collection-name = Collection name
collection-add-to = Add to a collection
collection-remove-from = Remove from collection
collection-edit-rules = Edit rules
collection-matches = { $count ->
    [0] No titles match
    [one] 1 title matches
   *[other] { NUMBER($count) } titles match
}
category-new = New category
category-name = Category name
category-assign = Choose categories
tag-new = New tag
tag-name = Tag name
tag-color = Colour
tag-assign = Choose tags
rules-add = Add rule
rules-add-group = Add rule group
rules-remove = Remove rule
rules-value = Value
rule-field-title = Title
rule-field-author = Author
rule-field-artist = Artist
rule-field-genre = Genre
rule-field-tag = Tag
rule-field-category = Category
rule-field-collection = Collection
rule-field-language = Language
rule-field-source = Source
rule-field-scanlator = Scanlator
rule-field-notes = Notes
rule-field-state = Reading status
rule-field-publication = Publication status
rule-field-kind = Kind
rule-field-rating = Rating
rule-field-year = Year
rule-field-chapters = Chapters
rule-field-unread = Unread chapters
rule-field-saved = Downloaded chapters
rule-field-bookmarks = Bookmarks
rule-field-progress = Percentage read
rule-field-added-days = Days since added
rule-field-read-days = Days since last read
rule-field-updated-days = Days since latest chapter
rule-field-favorite = Favourite
rule-field-pinned = Pinned
rule-field-local = On this computer
rule-field-local-android = On this device
rule-field-tracked = Tracked
rule-op-is = is
rule-op-is-not = is not
rule-op-contains = contains
rule-op-at-least = is at least
rule-op-at-most = is at most
rule-op-empty = is empty
rule-op-not-empty = is not empty
assign-create = Create “{ $name }”
assign-more = Choose or create
assign-none = Type a name to create the first group
collection-edit = Edit collection
collection-delete = Delete collection
category-explain = Categories split your library into sections. A title can be in more than one. Drag to change their order.
category-explain-android = A title can be in several categories. Use a category’s menu to move it up or down.
category-open = Show titles
tag-explain = Tags are short notes on titles: a mood, a gift, a series to read again.
rules-categories = Categories
rules-tags = Tags
rules-all-short = All
rules-any-short = Any
rules-none-short = None
rules-field = Field
rules-op = Comparison
rules-days = days
rules-empty = No rules in this group
rules-start = Complete a rule to see its titles

## Updates, history and bookmarks

updates-search = Search updates
updates-mark-all = Mark all as seen
updates-last = Last checked { $date }
updates-next = Next check { $date }
updates-errors = Titles with problems
history-search = Search history
history-today = Today
history-yesterday = Yesterday
history-remove = Remove from history
history-clear = Clear history
history-clear-day = Clear this day
history-paused = Incognito is on and history is not updated
marks-search = Search bookmarks
marks-note = Note
marks-note-hint = Add a note to this page
mark-bookmark = Bookmark
mark-favourite = Favourite page
marks-bookmarks = Bookmarks
marks-favourites = Favourite pages
marks-remove = Remove
marks-save-image = Save image
updates-skipped = Source not available, or set aside after too many errors
mark-place = { $chapter }, page { $page }
mark-go-title = Go to title
marks-note-edit = Write a note
marks-export = Export as images
marks-exported = { $count ->
    [one] 1 image exported
   *[other] { NUMBER($count) } images exported
}
history-removed = { $count ->
    [0] Nothing to remove
    [one] 1 entry removed from the history
   *[other] { NUMBER($count) } entries removed from the history
}
history-page = Page { $page }
history-remove-title = Remove the whole title from the history
history-clear-hour = Last hour
history-clear-today = Today
history-clear-week = Last 7 days
history-clear-all = The whole history
history-search-none = Nothing you read has these words
feed-show-chapters = Show the chapters
feed-span = { $first } – { $last }
press-to-turn-off-short = Turn off
updates-problems = { $count ->
    [one] 1 title with problems
   *[other] { NUMBER($count) } titles with problems
}
updates-problems-explain = { $count ->
    [one] The chapters already found stay. The title is checked again at the next update.
   *[other] The chapters already found stay. The titles are checked again at the next update.
}
updates-never = Never checked so far
updates-by-hand = Checks only start when you ask
updates-starting = Starting to check
updates-scope-library = The whole library
updates-only-unseen = Not seen yet
updates-mark-seen = Mark as seen
updates-mark-day = Mark the day as seen
updates-view-list = List
updates-view-calendar = Calendar
updates-all-seen = You have seen everything
updates-all-seen-hint = New chapters appear here as soon as they are found
updates-show-all = Show the ones already seen too
updates-search-none = No new chapter has these words
calendar-month = Month
calendar-week = Week
calendar-out = Out
calendar-expected = Expected
calendar-nothing = No releases
calendar-guess = { $days ->
    [one] Expected, usually every day. Reliability { $sure }.
   *[other] Expected, usually every { $days } days. Reliability { $sure }.
}
calendar-day-count = { $out } out, { $expected } expected
calendar-more = Show the other { NUMBER($count) }

## Search, discover and sources

search-title = Title to search for
search-title-android = Title
search-everywhere = Search every source
search-running = Searched { $done } of { $total } sources
search-recent = Recent searches
search-recent-clear = Clear recent searches
search-only-pinned = Favourite sources only
search-source-failed = { $source } did not answer
search-in-source = Search { $source }
discover-trending = Trending
discover-popular = Most popular
discover-top = Top rated
discover-find-source = Find in sources
sources-search = Filter sources
sources-all-languages = All languages
sources-latest = Recently updated
sources-browse = Browse
sources-filters = Source filters
sources-preferences = Source preferences
sources-no-preferences = This source has no preferences
sources-no-filters = This source has no filters
sources-favourite = Add to favourite sources
sources-unfavourite = Remove from favourite sources
sources-enable = Turn source on
sources-disable = Turn source off
sources-verify = Pass the website check
sources-verify-done = Check completed. Try again.
sources-health-good = Working
sources-health-slow = Slow to answer
sources-health-bad = Not answering
sources-health-unknown = Never used
sources-local = On this computer
sources-local-android = On this device
sources-load-more = Load more
sources-favourites = Favourites
sources-others = All the others
sources-trouble = With problems
sources-off = Off
sources-none-found = No source matches these filters
sources-answers-in = answers in { $time }
sources-last-success = last answer { $date }
sources-health-shaky = Not answering now
sources-diagnose = Status and diagnosis
sources-to-extension = Go to the extension
source-popular = Popular
source-latest = Latest
source-loading-more = More titles on their way
source-end = { $count ->
    [one] 1 title, the list ends here
   *[other] { NUMBER($count) } titles, the list ends here
}
source-search-clear = Back to popular
source-select-many = Select several titles
source-add-to-category = Add and choose a category
source-starting = Starting the extension. The first time takes a couple of seconds.
source-wait-title = The site asks for a pause
source-broken-title = The extension cannot read the site
source-check-text = It wants to know whether a person is on the other side. Open the site, pass the check and come back here.
preferences-of = { $source } preferences
preferences-saved = Preferences saved
preference-saved = Saved. Type to change it.
preference-cleared = Will be cleared when you save
preference-forget = Clear the saved value
web-check-text = { $source } asks for a check that only a person can pass. A window opens on the site. Pass the check, then close the window.
web-check-text-android = { $source } asks you to verify you’re human. Complete the check on the site, then go back.
web-check-private = The window is private and only you operate it. When you close it, it asks whether the extension may have this site’s cookies, which are how the site recognises you.
web-check-private-android = Only you can interact with the page. When you go back, choose whether to give the extension the cookies that identify you to this site.
web-check-open = The window is open. Close it when you are done.
web-check-open-android = Go back when you finish the check.
web-check-start = Open the site
web-window-title = Pass the check and close the window
web-window-title-android = Complete the check, then go back
web-window-question = Let { $source } have this site’s cookies?
diagnosis-success = Last answer
diagnosis-failure = Last error
diagnosis-answers = Successful requests
diagnosis-answers-value = { $done } of { $total } ({ $share })
diagnosis-version-value = { $version }, interface { $library }
diagnosis-compatibility = Compatibility
diagnosis-fits = Compatible with this version of Sumiya
diagnosis-process = Process
diagnosis-isolation = Isolation
diagnosis-test = Test
diagnosis-run = Test now
probe-start = Starting the extension
probe-list = List of titles
probe-details = Page of a title
probe-cover = Cover
probe-failed = Failed
process-none = Not running. It starts with the first request.
process-starting = Starting
process-busy = Working
process-idle = Waiting
process-crashed = Ended unexpectedly. It starts again with the next request.
online-needs-component = The component that runs extensions is missing, and sources need it
online-component-title = The component for sources is missing
online-component-text = Extensions are Java programs. Sumiya runs them in a separate, isolated process, with a component that is installed only once.
online-installing-title = Installing the component
online-preparing = Preparing
online-install = Install the component
online-offline-mode = Offline mode is on. Sumiya makes no network requests.
online-offline-text = You turned offline mode on, so Sumiya makes no network requests. Downloaded chapters can still be read.
online-go-online = Go online
online-no-network = The computer is not connected to the Internet
online-no-network-android = There is no connection to the Internet
online-no-network-text = The computer is not connected to the Internet. Downloaded chapters can still be read.
online-no-network-text-android = There is no connection to the Internet. Downloaded chapters can still be read.
search-of = Search: { $text }
search-intro = { $count ->
    [one] Type a title. The library answers as you type, Enter searches your source too.
   *[other] Type a title. The library answers as you type, Enter searches your { NUMBER($count) } sources too.
}
search-intro-library = Type a title, an author or a phrase read on a page. For now only the library answers.
search-intro-android = { $count ->
    [one] Type to search your library. Tap Search to include your source.
   *[other] Type to search your library. Tap Search to include your { NUMBER($count) } sources.
}
search-not-remembered = Searches are not remembered, as you chose under privacy.
search-forget-one = Forget this search
search-suggestions = Suggestions
search-ask-sources = { $count ->
    [one] Search for “{ $text }” in your source too
   *[other] Search for “{ $text }” in your { NUMBER($count) } sources too
}
search-not-in-library = Nothing like it in the library
search-finished = { $count ->
    [one] The source has answered
   *[other] { NUMBER($count) } sources asked
}
search-failed-count = { $count ->
    [one] 1 failed
   *[other] { NUMBER($count) } failed
}
search-slow-count = { $count ->
    [one] 1 slow
   *[other] { NUMBER($count) } slow
}
search-waiting = Waiting for its turn
search-asking = Waiting for the answer
search-slow = Taking longer than usual
search-stopped = Stopped before it answered
search-sources-title = Answers from sources
search-all-failed = No source could complete the search
search-preview = Preview
search-all-sources = All sources
search-sort-relevance = Most relevant
search-sort-sources = Most sources
search-works = Works
search-pages = Text on pages
search-none-kept = None of these works is in the library
search-widen = Search all sources and languages
search-open-page = Open its page
search-add-edition = Add from this source too
search-read-from = Read from
search-all-chapters = All { NUMBER($count) } chapters
found-as-name = Also known as “{ $name }”
found-as-person = By { $name }
found-as-genre = Genre { $name }
found-as-alike = Its title is close to what you typed
found-as-notes = Found in your notes
found-as-description = Found in the synopsis
edition-color = Coloured
edition-official = Official
edition-omnibus = Omnibus
edition-novel = Novel
edition-anthology = Anthology
edition-doujin = Doujinshi
edition-pilot = Pilot
discover-in-sources = Popular in your sources
discover-in-library = Already in your library, not started
discover-because = Readers of { $title } also read
discover-related = Close to what you read
discover-new = Just started
discover-completed = Finished, to read in one go
discover-by-genre = By genre
discover-by-author = By authors you read
discover-nothing = The sources of this page have nothing to show here
discover-missing = No answer from: { $sources }
discover-from = { $count ->
    [one] From 1 source
   *[other] From { NUMBER($count) } sources
}
discover-score = { $score }/100
discover-catalogue-title = Would you like public charts too?
discover-catalogue-text = AniList is a free catalogue with trends, scores and suggestions based on what you read. It receives the titles you read last, without knowing who you are. No account is needed.
discover-catalogue-now = Show just this time
discover-catalogue-always = Always show
discover-other-names = Sources may know it by another name
discover-relations = Related works
discover-open-page = Page on AniList
relation-prequel = Prequel
relation-sequel = Sequel
relation-parent = Main work
relation-side-story = Side story
relation-spin-off = Spin-off
relation-alternative = Alternative version
relation-adaptation = Adaptation
relation-source = Original work
relation-compilation = Compilation
relation-other = Related
search-more-sources = { $count ->
    [one] 1 more source
   *[other] { NUMBER($count) } more sources
}

## Extensions

extensions-search = Filter by name or language
extensions-search-android = Name or language
extensions-installed = Installed
extensions-available = Available
extensions-update-all = Update all
extensions-mixed = May contain adult content
extensions-obsolete = No longer in its repository
extensions-unsupported = Needs a newer version of Sumiya
extensions-signature = Certificate fingerprint
repository-title = Repositories
repository-add = Add repository
repository-address = Index address
repository-refresh = Refresh list
repository-refreshed = Refreshed { $date }
repository-count = { $count ->
    [one] 1 extension
   *[other] { NUMBER($count) } extensions
}
repository-trust = Do you trust this publisher?
extensions-browse = See available extensions
extensions-none = No extension installed
extensions-none-hint = Each extension adds one or more sources to read from
extensions-installed-one = Installed
extensions-not-installed = Not installed
extensions-hide-adult = Hide adult
extensions-waiting = { $count ->
    [one] 1 extension has a new version
   *[other] { NUMBER($count) } extensions have a new version
}
extensions-automatic = Update extensions automatically
extensions-automatic-hint = Only from repositories you have trusted, and never those you keep at a version
extension-off = Off
extension-pinned-at = kept at { $version }
extension-too-new = Not compatible
extension-update-to = Update to { $version }
extension-downloading = Downloading
extension-verifying = Checking the signature
extension-loading = First start
extension-adult = Contains adult material
extension-install-text = Before using it, Sumiya checks that its repository signed it. Then it runs in an isolated process.
extension-package = Package
extension-interface = Interface
extension-origin = Origin and signature
extension-signed-by = It comes from { $repository } and is signed with this certificate, the one you trusted. Sumiya refuses any version signed by someone else.
extension-obsolete-text = The repository no longer offers it. It works until the site changes, but will get no updates.
extension-enabled = On
extension-enabled-hint = While off, its sources leave the lists. Titles and settings stay.
extension-pinned = Keep this version
extension-pinned-hint = It is not updated, not even automatically
extension-pinned-hint-manual = It is left out of the extensions to update
extension-permissions = What it can do
extension-this-computer = May reach this computer
extension-this-computer-android = May reach this device
extension-this-computer-hint = Needed only for a comic server that runs here
extension-this-computer-title = Loosen the isolation?
extension-this-computer-text = It will be able to connect to programs listening on this computer. In that case Windows also lets it read your files, though not change them. Turn it on only if you run your own server.
extension-this-computer-text-linux = It will be able to connect to programs listening on this computer. In that case it can also read your files, though not change them. Turn it on only if you run your own server.
extension-this-computer-text-android = It will be able to connect to servers running on this device. Turn it on only if you run your own.
extension-this-computer-yes = Allow
isolation-container = It runs in a Windows container. It cannot see your files, other programs or this computer over the network, and can write only in its own folder.
isolation-container-linux = It is shut in by the Linux kernel. It cannot see your files, other programs or this computer over the network, and can write only in its own folder.
isolation-container-android = Android runs it in an isolated process, without permissions. It cannot see your files or other apps, and reaches the network only through Sumiya.
isolation-low = It runs with reduced rights. It cannot change your files, but it can read them.
isolation-low-android = Android runs it in an isolated process, without permissions. It cannot see your files or other apps, but may reach servers on this device, as you allowed.
isolation-job = On this computer Windows does not allow full isolation. It has limited memory and cannot start other programs, but it can read and write your files.
isolation-job-linux = On this computer the kernel does not allow full isolation. It has limited memory and cannot start other programs, but it can read and write your files.
isolation-network = It can connect to the Internet and to your home network, which it needs to read the site.
extension-previous-title = Previous version
extension-previous-text = { $version } is still on the computer. Go back if the new one gives trouble.
extension-previous-text-android = { $version } is still on the device. Go back if the new one gives trouble.
extension-go-back = Go back to { $version }
extension-go-back-title = Take “{ $name }” back to { $version }?
extension-go-back-text = Titles, progress and settings stay. Automatic updates will skip the current version and wait for the next one.
extension-go-back-yes = Go back
extension-went-back = “{ $name }” is back at { $version }
extension-space = Space
extension-space-value = { $code } of code, { $data } of settings and cache
extension-installed-on = Installed on
extension-remove-text = Titles stay in the library, with downloaded chapters and progress. If you install it again they reconnect by themselves.
extension-remove-what = What to delete
extension-remove-keep = Only the extension
extension-remove-keep-text = Settings and site logins stay for next time. Frees { $size }.
extension-remove-all = Settings, cookies and cache too
extension-remove-all-text = As if you had never installed it. Frees { $size }.
extension-removed = “{ $name }” was uninstalled
repository-hint = A repository is a list of extensions kept by someone. Sumiya includes none. You choose whom to trust.
repository-add-text = Paste the address of the index, which usually ends with index.pb. You will see who signs it before it is added.
repository-offers = Offers
repository-offers-value = { $extensions ->
    [one] { NUMBER($extensions) } extension
   *[other] { NUMBER($extensions) } extensions
}, { $sources ->
    [one] { NUMBER($sources) } source
   *[other] { NUMBER($sources) } sources
}
repository-site = Website
repository-trust-text = Its extensions are programs that will run on this computer, isolated. Compare the fingerprint with the one the publisher shows on their own site.
repository-trust-text-android = Its extensions are programs that will run on this device, isolated. Compare the fingerprint with the one the publisher shows on their own site.
repository-trust-more = From then on Sumiya accepts only extensions signed with this certificate. If it changes, Sumiya stops and tells you.
repository-trust-yes = Trust
repository-known = Repository already added
repository-known-text = { $name } is already among your repositories.
repository-added = { $name } added. Choose the extensions to install.
repository-all = All repositories
repository-copy = Copy the address
repository-installed = { $count ->
    [one] 1 installed
   *[other] { NUMBER($count) } installed
}
repository-now = { $count ->
    [one] { $name } offers one extension
   *[other] { $name } offers { NUMBER($count) } extensions
}
repository-up-to-date = Lists of extensions updated
repository-remove-unused = No installed extension comes from it. You can add it again whenever you want.
repository-remove-used = { $count ->
    [one] The extension that came from it is uninstalled too, because it could no longer be updated:
   *[other] The { NUMBER($count) } extensions that came from it are uninstalled too, because they could no longer be updated:
}
repository-remove-stay = Titles, downloaded chapters, progress and extension settings stay.
repository-remove-both = Remove and uninstall
repository-removed = { $name } removed
start-title = Reading online, in three steps
start-title-android = Reading online, in two steps
start-text = Sumiya offers no comics of its own. It reads them from websites, through extensions written by others and chosen by you.
start-component = Install the component for sources
start-component-text = It runs extensions in an isolated process. It takes { $size } and is installed only once.
start-repository = Add a repository
start-repository-text = It is a list of extensions published by someone. You need its address, and you will see its signature before accepting it.
start-extension = Install an extension
start-extension-text = Each one adds a site, often in several languages.
start-extension-go = Choose extensions
extension-partly-adult = Partly 18+

## Downloads

downloads-active = In progress
downloads-waiting = Waiting
downloads-finished = Completed
downloads-failed = Failed
downloads-pause-all = Pause all
downloads-resume-all = Resume all
downloads-retry-all = Retry failed
downloads-clear = Clear completed
downloads-clear-android = Clear list
downloads-clear-hint = Downloaded chapters stay on this computer
downloads-clear-hint-android = Downloaded chapters stay on this device
downloads-first = Download first
downloads-last = Download last
downloads-cancel = Remove from queue
downloads-retry-in = Next attempt in { $time }
downloads-enhance = Enhance pages while downloading
downloads-queued = { $count ->
    [0] Everything is already downloaded
    [one] 1 chapter queued
   *[other] { NUMBER($count) } chapters queued
}
downloads-check = Check downloaded files
downloads-check-done = { $count ->
    [0] All files are intact
    [one] 1 chapter to download again
   *[other] { NUMBER($count) } chapters to download again
}
downloads-outside-hours = Waiting for the chosen hours
downloads-metered = Waiting for an unmetered network
downloads-battery = Waiting for mains power
download-queued = Queued
download-active = Downloading
download-paused = Paused
download-failed = Failed
download-done = Completed
downloads-queue = Queue
downloads-space-view = Space
downloads-active-count = { $count ->
    [one] 1 in progress
   *[other] { NUMBER($count) } in progress
}
downloads-paused-count = { $count ->
    [one] 1 paused
   *[other] { NUMBER($count) } paused
}
downloads-rate = Speed
downloads-left = Time left
downloads-clear-one = Remove from the list
downloads-offline = Waiting for the network
downloads-away = Waiting for Sumiya to be open again
downloads-go-online = Go online
downloads-go-anyway = Download anyway
downloads-make-room = Make room
downloads-folder-profile = Use the profile folder
downloads-folder-profile-android = Use Sumiya’s storage
downloads-move-here = Move saved chapters here
downloads-none-to-move = No saved chapters to move
space-used = Space used
space-free = Free on the disk
space-titles = Titles
space-online = Read online and kept
space-by-title = By title
space-by-source = By source
space-show-all = Show all { NUMBER($count) } titles
space-care = Maintenance
space-verify-hint = Looks at every page and finds the missing or damaged ones
space-verify-start = Check
space-verifying = Checking the files
space-repair = Download what is missing
space-repairing = Repairing the chapters
space-repaired = { $count ->
    [one] 1 chapter repaired
   *[other] { NUMBER($count) } chapters repaired
}
space-repair-failed = { $count ->
    [one] 1 chapter is still incomplete.
   *[other] { NUMBER($count) } chapters are still incomplete.
}
space-more = { $count ->
    [one] and one more
   *[other] and { NUMBER($count) } more
}
space-compress = Compress downloaded chapters
space-compress-hint = Writes the pages again as { $format }, quality { $quality }. Those that would gain little stay as they are.
space-compress-choose = Choose a page format in the settings first
space-compress-start = Compress
space-compressing = Compressing the chapters
space-compressed = { $count ->
    [0] No chapter to compress
    [one] 1 chapter compressed, { $size } freed
   *[other] { NUMBER($count) } chapters compressed, { $size } freed
}
space-read = Chapters already read
space-read-none = No read chapter to delete
space-read-kept = { $count ->
    [one] 1 stays because it has a bookmark
   *[other] { NUMBER($count) } stay because they have a bookmark
}
space-online-title = Pages read online
space-online-note = { $size } kept to read again without waiting
space-export = Export as CBZ
space-export-hint = Copies other programs can read. The chapters stay in Sumiya too.
space-exporting = Exporting
space-moving = Moving the chapters
space-moved = { $count ->
    [0] No chapter to move
    [one] 1 chapter moved
   *[other] { NUMBER($count) } chapters moved
}
space-move-failed = { $count ->
    [one] 1 stayed where it was.
   *[other] { NUMBER($count) } stayed where they were.
}
export-title-of = Export “{ $title }”
export-where = Where to save the files
export-no-folder = Choose a folder
export-per-volume = One file per volume
export-per-volume-hint = Otherwise one file per chapter
export-note = Only downloaded chapters. Names follow the pattern in the download settings and no file is replaced.
export-note-android = Only downloaded chapters. No file is replaced.
export-done = { $count ->
    [0] No file to export
    [one] 1 file exported
   *[other] { NUMBER($count) } files exported
}
export-failed = { $count ->
    [one] 1 file failed.
   *[other] { NUMBER($count) } files failed.
}

## Reader

reader-page = Page { $page } of { $pages }
reader-page-go = Go to page
reader-chapters = Chapters
reader-thumbnails = Thumbnails
reader-options = Reading options
reader-end = End of chapter
reader-end-last = You have read the latest available chapter
reader-next = Next: { $chapter }
reader-previous = Before: { $chapter }
reader-first = This is the first chapter
reader-gap = { $count ->
    [one] 1 chapter is missing before the next one
   *[other] { NUMBER($count) } chapters are missing before the next one
}
reader-advance = Automatic advance
reader-advance-stop = Stop advancing
reader-lens = Magnifier
reader-incognito = This reading is not remembered
reader-bookmark-added = Bookmark added on page { $page }
reader-image-saved = Image saved
reader-image-copied = Image copied
reader-scope = Changes apply to
reader-scope-global = All titles
reader-scope-source = The whole source
reader-scope-manga = This title
reader-scope-chapter = This chapter
reader-scope-reset = Go back to the general settings
reader-preset = Set up for
reader-left-to-right = Left to right
reader-right-to-left = Right to left
page-number = Page { $page }
bookmark-add = Add a bookmark
bookmark-remove = Remove the bookmark
favourite-add = Add to favourite pages
favourite-remove = Remove from favourite pages
reader-advance-seconds = { $seconds } s
reader-advance-speed = { $points } pt/s
reader-around = Around the pages
reader-bars = Bars
reader-better-hint = These choices apply to every title.
reader-chapter-failed = The chapter does not open
reader-compare-edition = Compare with { $name }
reader-cover-set = Cover changed
reader-download-started = Chapter queued
reader-enhance = Enhance
reader-enhance-failed = Failed
reader-enhancing = Enhancing
reader-finished = Finished: { $chapter }
reader-go-hint = 1 to { $pages }
reader-go-now = Go
reader-incognito-short = Incognito
reader-levels = Levels
reader-note-hint = Write here
reader-note-title = Note on page { $page }
reader-page-failed-at = Page { $page } did not load
reader-rate = Your rating
reader-read = Read
reader-saved = On this computer
reader-saved-android = On this device
reader-session = Session
reader-state-better = Page enhanced at { $factor }×
reader-state-original = Original page
reader-state-working = Enhancing, { $done }
reader-tab-better = Enhancement
reader-tab-hands = Controls
reader-tab-image = Image
reader-tab-page = Page
reader-version = Version
reader-version-better = Enhanced
reader-version-original = Original
reader-compare-end = End the comparison

## Reading preferences

pref-layout = Layout
pref-layout-hint = One page, two pages or a continuous strip
pref-fit = Fit
pref-fit-hint = How the page fills the window
pref-fit-hint-android = How the page fits the screen
pref-rtl = Right to left
pref-rtl-hint = The reading direction of Japanese manga
pref-split = Split wide pages
pref-split-hint = Show one half at a time when reading single pages
pref-cover = Cover on its own
pref-cover-hint = The first page is not paired with the second
pref-smart-pairs = Recognise wide pages
pref-smart-pairs-hint = Wide pages stand alone and the others pair up around them
pref-gap = Space between pages
pref-gap-hint = In points
pref-margin = Strip margins
pref-margin-hint = Empty space at the sides, as a percentage of the window
pref-margin-hint-android = Space at each side, as a percentage of the screen width
pref-crop = Crop margins
pref-crop-hint = Removes the empty border around the page
pref-background = Background
pref-background-hint = The colour around the page
pref-zones = Click areas
pref-zones-android = Tap areas
pref-zones-hint = Width of the side areas that turn the page. Zero turns them off.
pref-preload = Pages kept ready
pref-preload-hint = How many pages to load before you reach them
pref-continuous = Continue into the next chapter
pref-continuous-hint = Move on to the next chapter without stopping
pref-separator = Between chapters
pref-separator-hint = What to show when moving to the next chapter
pref-transition = Page change
pref-transition-hint = The movement when a page is turned
pref-guided = Panel by panel
pref-guided-hint = Move from panel to panel instead of from page to page
pref-preset = Kind of work
pref-preset-hint = Sets direction, layout and fit together
adjust-title = Adjustments
adjust-reset = Reset adjustments
adjust-brightness = Brightness
adjust-contrast = Contrast
adjust-gamma = Midtones
adjust-saturation = Saturation
adjust-temperature = Colour temperature
adjust-sharpness = Sharpness
adjust-black = Black point
adjust-white = White point
adjust-tone = Colour filter
mode-single = Single page
mode-vertical = Single page, vertical
mode-double = Double page
mode-strip = Continuous strip
fit-page = Whole page
fit-width = Width
fit-height = Height
fit-original = Original size
fit-smart = Automatic
tone-none = None
tone-sepia = Sepia
tone-invert = Inverted colours
tone-grayscale = Greyscale
tone-night = Night
backdrop-black = Black
backdrop-white = White
backdrop-gray = Grey
backdrop-auto = Same as Windows
backdrop-auto-linux = Same as the system
backdrop-page = Page colour
backdrop-theme = Same as theme
separator-card = Card with the title
separator-line = Line
separator-none = Nothing
turn-none = Immediate
turn-slide = Slide
turn-fade = Fade

## Page enhancement

upscaling-title = Page enhancement
upscaling-enhance = Enhance page
upscaling-original = Show original
upscaling-enhanced = Show enhanced
upscaling-compare = Compare
upscaling-paused = Enhancement paused after an error. Press to try again.
upscaling-no-gpu = A graphics card with DirectX 12 is required
upscaling-no-gpu-linux = A graphics card with Vulkan is required
upscaling-no-gpu-android = This device needs a Vulkan graphics processor compatible with WebGPU.
upscaling-factor-value = { $factor }×
upscaling-model-auto = Chosen automatically
upscaling-calibrate = Measure this graphics card
upscaling-prepared = { $count ->
    [one] 1 page ready
   *[other] { NUMBER($count) } pages ready
}
auto-mode-off = Never
auto-mode-needed = When the page is enlarged
auto-mode-always = Always
page-format-original = As the site sends them
page-format-jpeg = JPEG
page-format-webp = WebP
page-format-avif = AVIF
page-format-jxl = JPEG XL
page-format-png = PNG
noise-off = Off
noise-detect = When needed
noise-on = Always
profile-saver = Saver
profile-speed = Speed
profile-quality = Quality
profile-maximum = Maximum
provider-auto = Chosen automatically
upscaling-prepare-here = Enhance the pages now
upscaling-preparing = Preparing pages
upscaling-preparing-hint = Pages are being prepared in the background. Progress is in Downloads, under Space.
export-enhanced = Enhanced pages
export-enhanced-hint = Runs every page through the graphics card. Files are larger and it takes longer.
upscaling-offer = Your graphics card can make pages sharper
upscaling-offer-look = See how

## Text, translation and panels

text-recognising = Recognising text
text-copy = Copy text
translate-unavailable = This pair of languages is not available
dictionary-title = Dictionary
dictionary-none = Word not found
panels-of = Panel { $panel } of { $panels }
dictionary-form-negative = Negative
dictionary-form-polite = Polite
dictionary-form-past = Past
dictionary-form-te = Te form
dictionary-form-progressive = In progress
dictionary-form-completed = Completed
dictionary-form-wish = Wish
dictionary-form-potential = Potential
dictionary-form-passive = Passive
dictionary-form-causative = Causative
dictionary-form-volitional = Volitional
dictionary-form-conditional = Conditional
dictionary-form-imperative = Imperative
dictionary-form-prohibition = Prohibition
dictionary-form-adverb = Adverb
dictionary-form-noun = Noun form
dictionary-form-too-much = Too much
dictionary-form-seems = Seems
dictionary-form-while = While
dictionary-form-easy = Easy to do
dictionary-form-hard = Hard to do
dictionary-form-request = Request
dictionary-form-trying = Trying
dictionary-form-preparing = Done in advance
dictionary-form-coming = Towards or away from the speaker
dictionary-form-suru = With suru
dictionary-credit = JMdict and KANJIDIC2, © Electronic Dictionary Research and Development Group, CC BY-SA 4.0
text-original = Text
text-translation = Translation
text-balloon = Text of the balloon
text-revert = Back to what was read
text-copied = Text copied

## Statistics

statistics-week = Week
statistics-month = Month
statistics-year = Year
statistics-all = All time
statistics-time = Reading time
statistics-chapters = Chapters read
statistics-pages = Pages read
statistics-titles = Titles read
statistics-sessions = Sessions
statistics-session-average = Average session length
statistics-page-average = Average time per page
statistics-streak = Days in a row
statistics-streak-best = Longest streak
statistics-by-hour = Hours of the day
statistics-by-genre = Most read genres
statistics-by-title = Most read titles
statistics-by-author = Most read authors
statistics-by-source = Most used sources
statistics-off = Statistics are off
statistics-local = The data stays on this computer
statistics-local-android = The data stays on this device
statistics-export = Export statistics
statistics-clear = Clear statistics
year-title = Your { $year }
year-save = Save as image
year-too-little = A review needs more reading
statistics-custom = Other days
statistics-custom-title = Which days
statistics-time-short = Time
statistics-volumes = Volumes finished
statistics-active-average = Average on reading days
statistics-compared-days = { $count ->
    [one] { $change } compared with the day before
   *[other] { $change } compared with the { NUMBER($count) } days before
}
statistics-against-before = Compared with the period before
statistics-over-time = Over time
statistics-days = Days
statistics-weeks = Weeks
statistics-months = Months
statistics-years = Years
statistics-nothing = Nothing read
statistics-none-here = Nothing read in these days
statistics-hour-of = { $weekday }, from { $from } to { $to }
statistics-calendar = A year of reading
statistics-days-read = { $count ->
    [one] 1 day of reading in the last twelve months
   *[other] { NUMBER($count) } days of reading in the last twelve months
}
statistics-less = Less
statistics-more-read = More
statistics-best-hour = Mostly from { $from } to { $to }
statistics-by-artist = Most read artists
statistics-by-language = Languages
statistics-completion = State of the library
statistics-completion-chapters = { $read } chapters read out of { $total }, { $part }
statistics-finished = Finished
statistics-begun = Started
statistics-untouched = Never opened
statistics-milestones = Milestones
statistics-latest = Latest sessions
statistics-and-others = { $count ->
    [one] and one more title
   *[other] and { NUMBER($count) } more titles
}
statistics-binges = Binges
statistics-goals = Goals
statistics-last-days = Last { NUMBER($count) } days
statistics-turn-on = Turn statistics on
statistics-off-more = Sumiya can count time, pages and chapters while you read. The data stays on this computer and you can erase it whenever you want.
statistics-off-more-android = Sumiya can count time, pages and chapters while you read. The data stays on this device and you can erase it whenever you want.
statistics-collect = Collect statistics
statistics-cleared = Statistics erased
statistics-export-csv = Export the sessions as CSV
statistics-export-json = Export everything as JSON
goal-minutes = Minutes
goal-day = { $amount } a day
goal-week = { $amount } a week
goal-year = { $amount } a year
goal-every-day = Every day
goal-every-week = Every week
goal-every-year = Every year
goal-amount = How much
goal-add = New goal
goal-edit = Edit the goal
goal-reached = Reached
goal-none = Choose how much to read a day, a week or a year. Sumiya keeps count.
goal-needs-number = Write a number from 1 to 1,000,000
goal-replaces = Replaces the goal you already have for this period
milestone-hours = { $count ->
    [one] 1 hour of reading
   *[other] { NUMBER($count) } hours of reading
}
milestone-pages = { $count ->
    [one] 1 page
   *[other] { NUMBER($count) } pages
}
milestone-chapters = { $count ->
    [one] The first chapter
   *[other] { NUMBER($count) } chapters
}
milestone-titles = { $count ->
    [one] The first title finished
   *[other] { NUMBER($count) } titles finished
}
milestone-streak = { $count ->
    [one] 1 day in a row
   *[other] { NUMBER($count) } days in a row
}
picker-year-before = Year before
picker-end = Now choose the last day
month-title = Your { $month }
unit-hours = { $count ->
    [one] hour
   *[other] hours
}
unit-minutes = { $count ->
    [one] minute
   *[other] minutes
}
unit-and-minutes = { $count ->
    [one] and 1 minute
   *[other] and { $count } minutes
}
unit-chapters = { $count ->
    [one] chapter
   *[other] chapters
}
unit-pages = { $count ->
    [one] page
   *[other] pages
}
unit-volumes = { $count ->
    [one] volume
   *[other] volumes
}
unit-titles = { $count ->
    [one] title
   *[other] titles
}
unit-days = { $count ->
    [one] day of reading
   *[other] days of reading
}
story-your-year = Your
story-your-month = Your month
story-dots-year = Every dot is a day. The larger it is, the more you read.
story-dots-month = Every dot is a day of the month. The larger it is, the more you read.
story-time-lead = You read for
story-time-days = { $count ->
    [one] That is more than a whole day.
   *[other] That is { NUMBER($count) } whole days, one after the other.
}
story-compared = { $change } compared with { $period }
story-count-lead = Page after page
story-title-year = The title of the year
story-title-month = The title of the month
story-rhythm-lead = Your time to read
story-night = At night
story-morning = In the morning
story-afternoon = In the afternoon
story-evening = In the evening
story-rhythm-share = { $part } of the time, mostly from { $from } to { $to }
story-weekday = Favourite day: { $weekday }
story-streak-lead = The longest streak
story-streak-days = { $count ->
    [one] day in a row
   *[other] days in a row
}
story-busiest-day = The fullest day: { $date }, { $time }
story-genre-year = The genre of the year
story-genre-month = The genre of the month
story-genre-line = Favourite genre: { $name }
story-author = Most read author: { $name }, { $time }
story-binge-lead = In a single day
story-binge = “{ $title }”, { $date }
story-longest-lead = Without ever stopping
story-longest = The longest session: { $time } with “{ $title }”, { $date }
story-discovered = { $count ->
    [one] title discovered
   *[other] titles discovered
}
story-completed = { $count ->
    [one] title finished
   *[other] titles finished
}
story-cards = Cards of the review
story-save-one = Save this card
story-copy = Copy this card
story-save-each = Save every card
story-save-tall = Save one long picture
story-saved-each = { $count ->
    [one] 1 card saved
   *[other] { NUMBER($count) } cards saved
}
story-save-failed = The picture could not be drawn
story-too-little-hint = It takes at least three days of reading and half an hour in all

## Settings, sections

settings-search = Search settings
settings-general = General
settings-appearance = Appearance
settings-home = Home page
settings-library = Library
settings-reader = Reading
settings-upscaling = Enhancement
settings-downloads = Downloads
settings-updates = Updates
settings-network = Network and sources
settings-cache = Memory and space
settings-notifications = Notifications
settings-privacy = Privacy
settings-power = Power
settings-windows = Windows
settings-windows-linux = Desktop
settings-tracking = Tracking services
settings-backup = Backup and sync
settings-ai = Text and translation
settings-shortcuts = Shortcuts
settings-components = Components
settings-diagnostics = Diagnostics
settings-profiles = Profiles
settings-about = About
settings-reset-section = Restore this section
settings-environment = Set by an environment variable
set-language = Language
set-language-hint = The language Sumiya is shown in
set-language-system = Same as Windows
set-language-system-linux = Same as the system
settings-section = Section
settings-changed = Back to the default
settings-restored = Defaults restored
settings-reset-all = Restore every setting
settings-search-none = Try another word, such as “theme” or “memory”
settings-text-and-room = Text and room
settings-sidebar = Sidebar
settings-sidebar-android = Navigation
settings-covers = Covers
settings-home-hint = Choose what the home page shows and in which order. Drag the rows or use the arrows.
settings-home-hint-android = Choose what to show on Home. Use the arrows to change the order.
settings-shelf = How it looks
settings-movement = Movement and controls
settings-on-page = On the page
settings-lens = Magnifier
settings-advance = Automatic reading
settings-presets = Preferences by kind of work
settings-presets-hint = They apply to titles without preferences of their own. While reading you can change them for a title, a chapter or a source.
settings-presets-android = Reading by type
settings-presets-hint-android = Choose a type to set how its pages open. You can make exceptions while reading.
settings-presets-general = You saved preferences for every title, and these come second to them.
settings-kind-other = Other
settings-zones-picture = Click zones on the page
settings-zones-picture-android = Where to tap on the page
settings-saved-pages = Downloaded chapters
settings-hardware = Hardware
settings-engine-missing = Page enhancement is not available on this computer. Your choices are kept.
settings-by-itself = Automatically
settings-speed = Speed and hours
settings-pattern-hint = Placeholders: { "{source}, {title}, {volume}, {number}, {chapter}, {group}" }. The slash / makes a folder.
settings-pattern-source = Name of the source
settings-pattern-title = Title of the work
settings-pattern-wrong = It needs at least { "{chapter}" } or { "{number}" }, or every chapter would have the same name
settings-on-request = Only on request
settings-connection = Connection
settings-cache-now = Space used by temporary files
settings-on-disk = Limits on disk
settings-on-disk-android = Storage limits
settings-in-memory = Limits in memory
settings-auto-now = Automatic ({ $size })
settings-toast-test = Test notification
settings-toast-test-hint = Check that Windows shows them
settings-toast-test-hint-linux = Check that the desktop shows them
settings-toast-test-hint-android = Check that Android shows them
settings-toast-send = Send
settings-toast-title = Notifications work
settings-toast-body = New chapters will arrive here
settings-toast-body-android = Messages from Sumiya will arrive here
settings-remembered = What is remembered
settings-erase = Clear
settings-erased = Cleared
settings-discord = Discord
settings-power-now = Right now
settings-saving = Saving energy
settings-not-saving = Not saving energy
settings-what-to-send = What to send
settings-at-once = At once
settings-conflicts = To decide
settings-conflicts-hint = These values changed both here and on the service. Choose which one to keep.
settings-unsent = Waiting changes
settings-live-hint = Memory, drawing times and running jobs, updated every second
settings-other-copy = Another copy
settings-languages-all = All
settings-models = Models
app-name = Sumiya
graphics-ready = Ready
graphics-on-battery = Automatic enhancement is paused on battery. You can still enhance one page at a time.
graphics-allow-battery = Enhance on battery too
graphics-saving = Automatic enhancement is paused to save power. You can still enhance one page at a time.
graphics-allow-saving = Enhance in energy saver too
graphics-installing = Installing page enhancement
graphics-stopped-away = Graphics work stopped when Sumiya left the screen. Start it again when you’re ready.
graphics-stopped-memory = Graphics work stopped because the device is low on memory. Close other apps and try again.
graphics-stopped-hot = Graphics work stopped because the device is too hot. Let it cool down and try again.
graphics-driver = Driver { $version }
graphics-needed = A few parts are still needed to enhance pages
graphics-more = Parts recommended for this card
graphics-licence = The MangaJaNai and IllustrationJaNai models are for non-commercial use only (CC BY-NC 4.0).
graphics-measure = Measure
graphics-measure-hint = Tries the installed models for about a minute. From then on the automatic choice uses the fastest combination.
graphics-tile = { $time } ms per tile
graphics-failed = Does not work
graphics-again = Try the failed combinations again
graphics-again-hint = Useful after a driver update
model-gray = Black and white
model-colour = Colour
model-add = Add a model
model-add-hint = An ONNX file that enlarges pictures, with 1 or 3 channels. It is tried on your card before being copied.
model-add-hint-android = An ONNX file up to 256 MiB with 1 or 3 channels and tiles up to 256 pixels wide. Sumiya tests it on the graphics processor first.
model-add-button = Choose file
model-remove-body = The file is removed from the profile. Pages that are ready stay.
translation-draft = Automatic translation is experimental: it helps you follow the story, but it can get names, tenses and whole sentences wrong.
cache-results = Enhanced pages
app-update-title = Version
app-update-by-hand = This copy is updated by hand, from the releases page.
app-update-page = Open the page
app-update-check = Check
app-update-download = Download, { $size }
app-update-restart = Restart
app-update-restart-android = Install
app-update-back = Go back to the previous version
app-update-back-hint = Available if the previous version can still open all your profiles.
app-update-back-button = Go back

## Settings, appearance

set-appearance-theme = Theme
set-appearance-theme-hint = The colours of the window
set-appearance-theme-hint-android = Colours of the app
set-appearance-accent = Accent colour
set-appearance-accent-hint = Marks what is active or selected
set-appearance-custom-accent = Chosen colour
set-appearance-custom-accent-hint = Used when the accent colour is custom
set-appearance-custom-ground = Background colour
set-appearance-custom-ground-hint = The background of the custom theme
set-appearance-custom-ink = Text colour
set-appearance-custom-ink-hint = The text of the custom theme
set-appearance-motion = Animations
set-appearance-motion-hint = How much the interface moves
set-appearance-text-scale = Text size
set-appearance-text-scale-hint = Adds to the size chosen in Windows
set-appearance-text-scale-hint-linux = Adds to the size chosen in the desktop settings
set-appearance-text-scale-hint-android = Adds to the size chosen in the Android settings
set-appearance-cover-width = Cover width
set-appearance-cover-width-hint = In the grid of the library and of sources
set-appearance-density = Density
set-appearance-density-hint = The space between items in lists
set-appearance-sidebar-width = Sidebar width
set-appearance-sidebar-width-hint = You can also drag its edge
set-appearance-sidebar-collapsed = Collapsed sidebar
set-appearance-sidebar-collapsed-hint = Show icons only
set-appearance-sidebar-hidden = Sidebar items
set-appearance-sidebar-hidden-android = Destinations
set-appearance-sidebar-hidden-hint = Choose which ones to show
set-appearance-show-unread = Unread chapters
set-appearance-show-unread-hint = Show how many are left on the cover
set-appearance-show-saved = Downloaded chapters
set-appearance-show-saved-hint = Show on the cover how many are on this computer
set-appearance-show-saved-hint-android = Show on the cover how many are on this device
set-appearance-show-language = Title language
set-appearance-show-language-hint = Show the language on the cover
set-appearance-show-source = Title source
set-appearance-show-source-hint = Show the source on the cover
set-appearance-show-progress = Progress
set-appearance-show-progress-hint = Show a line with the part already read
set-appearance-hover-preview = Preview on hover
set-appearance-hover-preview-hint = Show synopsis and details when the pointer rests on a cover
set-appearance-mica = Window background
set-appearance-mica-hint = Let the colours of the Windows wallpaper show through. Slows the start a little, and applies from the next one
set-appearance-mica-hint-linux = Let what is behind the window show through, where the desktop can blur it. Slows the start a little, and applies from the next one
theme-dark = Dark
theme-light = Light
theme-amoled = Black
theme-system = Same as Windows
theme-system-linux = Same as the system
theme-system-android = System
theme-custom = Custom
accent-saffron = Saffron
accent-sky = Sky
accent-bubblegum = Bubblegum
accent-windows = Same as Windows
accent-windows-linux = Same as the system
accent-dynamic = From the cover
accent-custom = Custom
motion-system = Same as Windows
motion-system-linux = Same as the system
motion-full = Full
motion-reduced = Reduced
density-airy = Airy
density-normal = Normal
density-tight = Tight
contrast-good = Contrast { $ratio }:1, easy to read
contrast-poor = Contrast { $ratio }:1, hard to read.
contrast-accent-note = Sumiya uses a more readable version of it for text and icons.
colour-hue = Hue
colour-saturation = Saturation
colour-lightness = Lightness

## Settings, library

set-library-view = Default view
set-library-view-hint = How the library looks
set-library-sort = Order
set-library-sort-hint = How titles are sorted
set-library-descending = Reverse order
set-library-descending-hint = From last to first
set-library-group = Group by
set-library-group-hint = Splits the library into sections
set-library-start-home = Open the home page
set-library-start-home-hint = Otherwise the library opens at start
set-library-watch-folders = Watch folders
set-library-watch-folders-hint = Files added or removed show up in the library at once
set-library-watch-folders-hint-android = Files added or removed show up in the library when you come back to Sumiya
set-library-auto-state = Automatic status
set-library-auto-state-hint = A title becomes Reading when you open one of its chapters
folders-scanning = Checking the folders
folders-none = No folders. Add one to see your comics here.
folders-scan-all = Check them all
folder-books = { $count ->
    [one] 1 comic
   *[other] { NUMBER($count) } comics
}
folder-missing = { $count ->
    [one] 1 not found
   *[other] { NUMBER($count) } not found
}
folder-scanned = Checked { $date }
folder-never-scanned = Waiting for a full check
folder-keep-titles = Keep the titles in the library
folder-keep-hint = The titles stay with their progress, but nothing new comes from the folder
folders-forget = { $count ->
    [one] Remove 1 missing file
   *[other] Remove { NUMBER($count) } missing files
}
folders-forgotten = { $count ->
    [0] Nothing to remove
    [one] 1 file removed from the library
   *[other] { NUMBER($count) } files removed from the library
}

## Settings, reading

set-reader-wheel = Mouse wheel
set-reader-wheel-hint = What the wheel does over the page
set-reader-double-click = Double click
set-reader-double-click-hint = What a double click on the page does
set-reader-double-click-android = Double tap
set-reader-double-click-hint-android = What happens when you tap the page twice
set-reader-scroll-speed = Scroll speed
set-reader-scroll-speed-hint = How far the page moves with each step of the wheel
set-reader-inertia = Inertia
set-reader-inertia-hint = How long scrolling goes on after you let go
set-reader-zoom-at-pointer = Zoom at the pointer
set-reader-zoom-at-pointer-hint = Otherwise zoom starts from the middle of the page
set-reader-lens-zoom = Magnifier strength
set-reader-lens-zoom-hint = How many times it enlarges
set-reader-lens-size = Magnifier size
set-reader-lens-size-hint = Diameter in points
set-reader-immersive = Hide the bars
set-reader-immersive-hint = They come back when the pointer nears the edge
set-reader-show-clock = Clock
set-reader-show-clock-hint = Show the time while reading
set-reader-show-battery = Battery
set-reader-show-battery-hint = Show the charge while reading
set-reader-show-page = Page number
set-reader-show-page-hint = Show the page even when the bars are hidden
set-reader-show-chapter = Chapter name
set-reader-show-chapter-hint = Show the chapter in the top bar
set-reader-show-progress-line = Progress line
set-reader-show-progress-line-hint = Show how much of the chapter is left at the bottom
set-reader-advance-seconds = Time on each page
set-reader-advance-seconds-hint = Seconds before the page turns during automatic advance
set-reader-advance-speed = Strip speed
set-reader-advance-speed-hint = Points per second during automatic advance
set-reader-keep-awake = Keep the screen on
set-reader-keep-awake-hint = The screen does not turn off while you read
set-reader-controller = Controller
set-reader-controller-hint = Turn pages and scroll with a game controller
controller-buttons = Controller buttons
controller-a = A
controller-b = B
controller-x = X
controller-y = Y
controller-left = Left shoulder
controller-right = Right shoulder
controller-start = Start
controller-select = Select
controller-l3 = Press left stick
controller-r3 = Press right stick
controller-up = D-pad up
controller-down = D-pad down
controller-west = D-pad left
controller-east = D-pad right
wheel-scroll-then-turn = Scroll, then turn the page
wheel-turn = Turn the page
wheel-zoom = Zoom
wheel-scroll = Scroll only
double-click-zoom = Zoom
double-click-fullscreen = Full screen
double-click-fit-width = Fit to width
double-click-none = Nothing

## Settings, page enhancement

set-upscaling-mode = Enhance automatically
set-upscaling-mode-hint = When to process pages without being asked
set-upscaling-factor = Enlargement
set-upscaling-factor-hint = Automatic follows the space on screen
set-upscaling-profile = Quality
set-upscaling-profile-hint = How much time and energy a page may take
set-upscaling-noise = Image cleaning
set-upscaling-noise-hint = Removes compression marks from colour pages
set-upscaling-provider = Processing engine
set-upscaling-provider-hint = Automatic chooses the fastest one for your graphics card
set-upscaling-ahead = Pages ahead
set-upscaling-ahead-hint = How many pages to prepare beyond the visible one
set-upscaling-tile = Tile size
set-upscaling-tile-hint = Smaller tiles use less graphics memory. Automatic uses the measurement of your card.
set-upscaling-downloads = Enhance downloaded chapters
set-upscaling-downloads-hint = Pages are processed while they download
set-upscaling-download-factor = Enlargement of downloads
set-upscaling-download-factor-hint = With 4× files take up more space
set-upscaling-idle = Work while the computer is idle
set-upscaling-idle-hint = Prepares downloaded chapters while you are away
set-upscaling-idle-android = Work while Sumiya is idle
set-upscaling-idle-hint-android = Prepares downloaded chapters while Sumiya is open and you aren’t using it
set-upscaling-schedule = Hours
set-upscaling-schedule-hint = Prepares downloaded chapters only during these hours
set-upscaling-on-battery = Also on battery
set-upscaling-on-battery-hint = Keep processing pages without mains power
set-upscaling-gray-model = Model for black and white
set-upscaling-gray-model-hint = Replaces the automatic choice for black and white pages
set-upscaling-color-model = Model for colour
set-upscaling-color-model-hint = Replaces the automatic choice for colour pages

## Settings, downloads

set-downloads-workers = Chapters at once
set-downloads-workers-hint = How many chapters to download at the same time
set-downloads-per-source = Chapters per source
set-downloads-per-source-hint = Low values avoid being blocked by websites
set-downloads-bandwidth = Speed limit
set-downloads-bandwidth-hint = For all downloads together
set-downloads-schedule = Hours
set-downloads-schedule-hint = Download only during these hours
set-downloads-new-chapters = Download new chapters
set-downloads-new-chapters-hint = For titles you are reading, as soon as they are found
set-downloads-keep-ahead = Chapters in reserve
set-downloads-keep-ahead-hint = How many unread chapters to keep downloaded for each title you are reading
set-downloads-remove-read-days = Delete read chapters
set-downloads-remove-read-days-hint = After this many days. Chapters with a bookmark are kept.
set-downloads-folder = Download folder
set-downloads-folder-hint = If you do not choose one, chapters go in the profile folder
set-downloads-as-cbz = Save as CBZ
set-downloads-as-cbz-hint = Each chapter becomes a file other programs can read
set-downloads-name-pattern = File names
set-downloads-name-pattern-hint = You can use { "{source} {title} {volume} {number} {chapter} {group}" }
set-downloads-format = Page format
set-downloads-format-hint = Compresses the pages of new downloads. Those that would gain little stay as they are. For the chapters you have, see Downloads → Space.
set-downloads-jpeg-quality = JPEG quality
set-downloads-jpeg-quality-hint = Lower values take less space
set-downloads-webp-quality = WebP quality
set-downloads-webp-quality-hint = Lower values take less space. At 100 nothing is lost.
set-downloads-avif-quality = AVIF quality
set-downloads-avif-quality-hint = Lower values take less space. 65 looks like 80 in WebP.
set-downloads-jxl-quality = JPEG XL quality
set-downloads-jxl-quality-hint = Lower values take less space. At 100 nothing is lost.
set-downloads-export-format = Format of enhanced exports
set-downloads-export-format-hint = For all pages. PNG loses nothing but takes the most. WebP and JPEG XL lose nothing in black and white, and very little in colour. JPEG XL is the best, but few programs open it.
schedule-from = From
schedule-to = To

## Settings, updates

set-updates-library-hours = Check for new chapters
set-updates-library-hours-hint = While Sumiya is open
set-updates-skip-completed = Skip completed works
set-updates-skip-completed-hint = Those for which the source expects no more chapters
set-updates-skip-unread = Skip titles with unread chapters
set-updates-skip-unread-hint = Checking resumes when you are up to date
set-updates-only-reading = Only titles you are reading
set-updates-only-reading-hint = The others refresh when you open them
set-updates-extensions = Update extensions
set-updates-extensions-hint = Installs new versions by itself from publishers you already trust
set-updates-application = Check for new versions of Sumiya
set-updates-application-hint = Tells you when there is one and asks before installing it
set-updates-feed = Update address
set-updates-feed-hint = Where to look for new versions

## Settings, network and memory

set-network-offline = Offline mode
set-network-offline-hint = Sumiya does not use the network. Downloaded chapters and local files still work.
set-network-timeout-seconds = Longest wait
set-network-timeout-seconds-hint = Seconds before giving up on an answer
set-network-retries = Attempts
set-network-retries-hint = How many times to try again after a network error
set-network-languages = Search languages
set-network-languages-hint = Show only sources in these languages. No choice means all of them.
set-network-workers = Extensions running at once
set-network-workers-hint = Automatic depends on the free memory
set-network-idle-minutes = Close idle extensions
set-network-idle-minutes-hint = Minutes without requests before memory is freed
set-cache-ram-mib = Pages in memory
set-cache-ram-mib-hint = More memory makes going back faster
set-cache-texture-mib = Graphics memory
set-cache-texture-mib-hint = How much Sumiya may use for pages kept ready
set-cache-results-mib = Enhanced pages on disk
set-cache-results-mib-hint = Avoids processing the same page again
set-cache-covers-mib = Covers on disk
set-cache-covers-mib-android = Cover storage
set-cache-covers-mib-hint = The oldest are deleted first
set-cache-online-mib = Pages read online
set-cache-online-mib-hint = Pages seen but not downloaded, kept for reading again
set-cache-folder = Folder for temporary files
set-cache-folder-hint = Holds only data Sumiya can make again
cache-used = { $used } of { $limit } used
cache-clear = Clear
cache-cleared = { $size } freed
set-network-catalogues = Suggestions from AniList
set-network-catalogues-hint = Automatically asks AniList for related titles in Discover. Otherwise only when you ask.
cache-covers = Covers
cache-online = Pages read online
cache-archives = Archive indexes
cache-answers = Answers of the sources
cache-clear-all = Clear all
cache-items = { $count ->
    [one] 1 file
   *[other] { NUMBER($count) } files
}

## Settings, notifications, privacy, power and Windows

set-notifications-enabled = Windows notifications
set-notifications-enabled-linux = Desktop notifications
set-notifications-enabled-android = Notifications
set-notifications-enabled-hint = Messages even when the window is minimised
set-notifications-enabled-hint-android = Messages even while you use other apps
set-notifications-releases = New chapters
set-notifications-releases-hint = When titles in your library get new chapters
set-notifications-downloads = Downloads
set-notifications-downloads-hint = Progress and end of downloads
set-notifications-errors = Problems
set-notifications-errors-hint = When a download or an update fails
set-privacy-incognito = Incognito
set-privacy-incognito-hint = No progress, history, statistics or updates to tracking services
set-privacy-statistics = Statistics
set-privacy-statistics-hint = Counts time, pages and chapters. The data stays on this computer.
set-privacy-statistics-hint-android = Counts time, pages and chapters. The data stays on this device.
set-privacy-search-history = Recent searches
set-privacy-search-history-hint = Remember what you searched for
set-privacy-history-days = Keep history
set-privacy-history-days-hint = How long your readings are kept
set-privacy-clear-cache-on-exit = Clear on exit
set-privacy-clear-cache-on-exit-hint = Deletes pages read online when you close Sumiya
set-privacy-discord = Discord status
set-privacy-discord-hint = Shows your friends that you are reading
set-privacy-discord-title = Title on Discord
set-privacy-discord-title-hint = Also show what you are reading
set-power-save-on-battery = Save on battery
set-power-save-on-battery-hint = Does less in the background without mains power
set-power-always-save = Always save
set-power-always-save-hint = Does less in the background in any case
set-windows-close = When the window closes
set-windows-close-hint = Staying in the notification area keeps downloads and updates going
set-windows-jump-list = Recent titles in the taskbar
set-windows-jump-list-android = Recent titles on the app icon
set-windows-jump-list-hint = Shown by right-clicking the Sumiya icon
set-windows-jump-list-hint-android = Touch and hold the Sumiya icon to see them
set-windows-jump-list-hint-linux = Shown by right-clicking the Sumiya icon, once it is in the menu of applications
set-windows-taskbar-progress = Progress in the taskbar
set-windows-taskbar-progress-hint = Shows downloads on the Sumiya icon
set-windows-taskbar-progress-hint-linux = Shows downloads on the Sumiya icon, once it is in the menu of applications
close-quit = Quit Sumiya
close-tray = Stay in the notification area
notify-off-everywhere = Notifications are off for all of Windows
notify-off-everywhere-linux = This desktop shows no notifications
notify-off-everywhere-android = Notifications are off for the whole device
erase-searches-hint = The words you searched for in Sumiya
erase-recent = Recent files of Windows
erase-recent-linux = Recent files of the desktop
erase-recent-android = Titles in the menu of the icon
erase-recent-hint = The list in the menu of Sumiya on the taskbar
erase-recent-hint-linux = The comics in the list all programs share
erase-recent-hint-android = Those shown by holding the Sumiya icon

## Settings, tracking, backup, text and diagnostics

set-tracking-progress = Chapters read
set-tracking-progress-hint = Send progress to connected services
set-tracking-scores = Ratings
set-tracking-scores-hint = Send the ratings you give
set-tracking-states = Reading statuses
set-tracking-states-hint = Send changes to the status of a title
set-tracking-dates = Dates
set-tracking-dates-hint = Send start and finish dates
set-tracking-interval-minutes = How often to send
set-tracking-interval-minutes-hint = How long to wait between one exchange and the next
set-tracking-clients = Application identifiers
set-tracking-clients-hint = The code you get by registering an application on the website of the service
set-backup-every-hours = Automatic backup
set-backup-every-hours-hint = How often to copy your data
set-backup-keep = Copies to keep
set-backup-keep-hint = The oldest ones are deleted
set-backup-folder = Backup folder
set-backup-folder-hint = Better on another disk
set-backup-sync-target = Where to sync
set-backup-sync-target-hint = A shared folder or a WebDAV address
set-backup-sync-minutes = How often
set-backup-sync-minutes-hint = Minutes between one sync and the next
set-backup-sync-library = Library
set-backup-sync-library-hint = Titles, categories, collections and notes
set-backup-sync-progress = Reading progress
set-backup-sync-progress-hint = Chapters read, last page and bookmarks
set-backup-sync-settings = Settings
set-backup-sync-settings-hint = Appearance, reading and shortcuts
set-backup-sync-statistics = Statistics
set-backup-sync-statistics-hint = Adds up reading from all your computers
set-backup-sync-statistics-hint-android = Adds up reading from all your devices
set-ai-from = Page language
set-ai-from-hint = Automatic uses the language of the title
set-ai-to = Translate into
set-ai-to-hint = Automatic uses the language of Sumiya
set-ai-font = Translation font
set-ai-font-hint = Used for translated text on the page
set-ai-font-scale = Translation size
set-ai-font-scale-hint = As a percentage of the calculated size
set-ai-index-saved = Recognise text in downloaded chapters
set-ai-index-saved-hint = Lets you search for words inside pages
set-diagnostics-level = Log detail
set-diagnostics-level-hint = More detail helps to understand a problem and takes more space
set-diagnostics-keep-days = Keep logs
set-diagnostics-keep-days-hint = Days before they are deleted
set-diagnostics-overlay = Technical details while reading
set-diagnostics-overlay-hint = Shows drawing times and memory over the page
log-error = Errors only
log-warn = Errors and warnings
log-info = Normal
log-debug = Detailed
log-trace = Everything

## Tracking services

tracking-title = Tracking services
tracking-connect = Connect { $service }
tracking-disconnect = Disconnect
tracking-connected-as = Connected as { $name }
tracking-expired = Access expired. Connect { $service } again.
tracking-waiting = Finish signing in with your browser
tracking-client-needed = Enter the application identifier first
tracking-queue = { $count ->
    [0] Everything sent
    [one] 1 change to send
   *[other] { NUMBER($count) } changes to send
}
tracking-send = Send now
tracking-waiting-for-queue = Waiting for the current exchange with the tracking service to finish.
tracking-link = Link to { $service }
tracking-unlink = Remove link
tracking-search = Search { $service }
tracking-progress-of = { $done } of { $total } chapters
tracking-started = Started
tracking-finished = Finished
tracking-conflict = Progress on { $service } is different
tracking-keep-here = Use the one in Sumiya
tracking-keep-there = Use the one on { $service }
tracking-import = Import list from { $service }
tracking-off = Not connected
tracking-synced = Last exchange { $date }
tracking-import-short = Import the list
tracking-importing = Importing the list
tracking-imported = Titles added: { $added }. Linked: { $linked }.
tracking-import-failed = { $count ->
    [one] 1 failed.
   *[other] { NUMBER($count) } failed.
}
tracking-step-register = On { $service }, register a personal application: it is free and needed only once.
tracking-register = Open the registration page
tracking-step-address = Where it asks for the redirect address, paste this one exactly:
tracking-step-client = Copy the identifier the service gives you here. The secret is needed only if there is one.
tracking-client = Identifier (client ID)
tracking-secret = Secret, optional
tracking-by-hand = The browser does not return to Sumiya?
tracking-step-code = After signing in, copy the address or the code the browser shows and paste it here.
tracking-code = Address or code
tracking-score = Score { $score } of 100
conflict-here = Keep mine: { $value }
conflict-there = Keep the one of { $service }: { $value }

## Backup, sync and profiles

backup-create = Create a backup
backup-restore = Restore a backup
backup-last = Last backup { $date }
backup-none = No backups
backup-last-failed = The last automatic backup failed
backup-available = { $count ->
    [one] 1 backup available
   *[other] { NUMBER($count) } backups available
}
backup-created = Backup created
backup-contents = Backup contents
backup-merge = Merge with current data
backup-replace = Use backup values
backup-merge-hint = Titles are added to your library and nothing is deleted
backup-replace-hint = Sumiya makes a safety copy first. For matching titles and chapters, the backup replaces current values, even with empty ones. Other titles and chapters stay as they are.
backup-restored = { $count ->
    [one] 1 title restored
   *[other] { NUMBER($count) } titles restored
}
backup-enable-folders = { $count ->
    [one] Turn on 1 restored folder in Settings → Library to check its books.
   *[other] Turn on { NUMBER($count) } restored folders in Settings → Library to check their books.
}
backup-missing-sources = { $count ->
    [one] 1 source to install
   *[other] { NUMBER($count) } sources to install
}
backup-mihon-import = Import from Mihon
backup-mihon-export = Export for Mihon
backup-mihon-hint = Library, categories, read chapters and tracking links. Files and passwords are left out.
sync-title = Sync
sync-now = Sync now
sync-running = Syncing
sync-last = Last synced { $date }
sync-never = Never synced
sync-off = Not set up
sync-folder = Shared folder
sync-webdav = WebDAV address
sync-user = User name
sync-password = Password
sync-devices = Connected computers
sync-devices-android = Connected devices
sync-this-device = This computer
sync-this-device-android = This device
error-sync-incomplete = Some files are missing or damaged. Forget this device anyway? Any changes that cannot be recovered will be lost.
sync-device-forget = Forget this computer
sync-device-forget-android = Forget this device
sync-changes = { $count ->
    [0] No changes
    [one] 1 change
   *[other] { NUMBER($count) } changes
}
profile-title = Profiles
profile-hint = Each profile has its own library, history and settings
profile-new = New profile
profile-name = Profile name
profile-first = Main
profile-current = In use
profile-switch = Switch to this profile
profile-delete = Delete profile
backup-made = Created
backup-titles = Titles
backup-read = Chapters read
backup-chapters = Chapters
backup-extensions = Extensions
backup-known = Already in the library
backup-without-source = { $count ->
    [one] 1 title is waiting for its source
   *[other] { NUMBER($count) } titles are waiting for their source
}
backup-exported = { $count ->
    [one] 1 title exported
   *[other] { NUMBER($count) } titles exported
}
sync-password-hint = It stays on this computer, protected by Windows
sync-password-hint-linux = It stays on this computer, protected by the keyring of the desktop or, without one, in a file only your account can read
sync-password-hint-android = It stays on this device, protected by the Android keystore
sync-words = Passphrase
sync-forget-words = Forget saved passphrase?
sync-forget-words-body = This location is not encrypted. If you sync here, changes will be sent without encryption. To return to an encrypted location, enter its passphrase again.
sync-words-hint = Optional: encrypts everything that leaves this computer. Every computer needs the same one.
sync-words-hint-android = Optional: encrypts everything that leaves this device. Every device needs the same one.
sync-save = Save and synchronise
sync-stop = Disconnect
sync-met = Changes that met
sync-met-hint = When the same thing changes on two computers, the later change wins. These are the latest.
sync-met-hint-android = When the same thing changes on two devices, the later change wins. These are the latest.
sync-kept-here = Kept the one made here, not on { $device }
sync-kept-there = Kept the one from { $device }
profile-switch-body = Sumiya restarts with the chosen profile.
profile-switch-android = Switch
profile-switch-title = Switch to “{ $name }”?
profile-restart = Restart
profile-switch-body-android = Sumiya will reopen with this profile. Downloads will wait until you switch back.
profile-switching = Switching profiles…
profile-switch-refused = Sumiya is switching profiles. Try opening this again when the new library is ready.
error-profile-export = A file is still being saved. Wait for the export to finish before switching profiles.
profile-switch-failed = Sumiya couldn’t switch profiles. Your previous profile is open.
profile-other = Switch to the profile that owns this link to open it.
profile-deleted = This shortcut’s profile was deleted.

## Components

components-title = Components
components-hint = Optional parts of Sumiya. They are downloaded only when you install them.
component-online = Online sources
component-ocr = Text recognition
component-translation = Translation
component-panels = Panel detection
component-dictionary = Japanese dictionary
component-installed = Installed
component-missing = Not installed
component-update = Update available
component-downloading = Downloading, { $done } of { $total }
component-verifying = Checking files
component-installing = Installing
component-ready = { $name } is ready
component-size = Takes up { $size }
component-licence = Licence { $licence }
component-install-now = Install, { $size }
app-update-available = Sumiya { $version } is available
app-update-install = Install and restart
app-update-ready = The update is ready. Restart when you like.
app-update-ready-android = The update is ready. Android asks for your consent before installing it.
app-update-none = You have the latest version
app-update-notes = What is new in this version
component-java = Java
component-java-text = What extensions run on
component-suwayomi = Extension compatibility
component-suwayomi-text = Makes extensions born for Android work on Windows, thanks to the Suwayomi project
component-suwayomi-text-linux = Makes extensions born for Android work on Linux, thanks to the Suwayomi project
component-bridge = Online sources
component-bridge-text = Connects Sumiya to extensions. It installs the parts it needs as well.
component-directml = DirectML
component-directml-text = Enhances pages on any recent graphics card
component-webgpu = WebGPU
component-webgpu-text = Enhances pages on any graphics card with Vulkan: AMD, Intel, NVIDIA, Apple, Qualcomm
component-webgpu-text-android = ONNX Runtime for page enhancement, text recognition and translation on this device’s graphics processor
component-onnxruntime = ONNX Runtime
component-onnxruntime-text = The engine that runs the models
component-tensorrt-rtx = TensorRT for RTX cards
component-tensorrt-rtx-text = The fastest way on NVIDIA RTX cards
component-cuda = CUDA
component-cuda-text = For NVIDIA cards without TensorRT
component-cudnn = cuDNN
component-cudnn-text = Computing libraries CUDA needs
component-models-manga = Models for black and white manga
component-models-manga-text = MangaJaNai, for non-commercial use only
component-models-illustration = Models for colour pages
component-models-illustration-text = IllustrationJaNai, for non-commercial use only
component-needs-nvidia = Needs an NVIDIA card
component-needs-gpu = Needs a graphics card with DirectX 12
component-needs-gpu-linux = Needs a graphics card with Vulkan
component-needs-gpu-android = Needs a Vulkan graphics processor compatible with WebGPU
component-needs-compute = The NVIDIA card is too old
component-needs-driver = Needs a newer NVIDIA driver
component-bundled = Included in Sumiya
component-check = Verify
component-intact = { $count ->
    [one] 1 file checked, intact
   *[other] { NUMBER($count) } files checked, all intact
}
component-damaged = { $count ->
    [one] 1 damaged or missing file
   *[other] { NUMBER($count) } damaged or missing files
}
component-again = Install again
component-leftovers = Interrupted downloads
component-leftovers-hint = They take { $size }. If you keep them, the next installation continues from there.
component-ocr-text = Reads Japanese, Chinese, Korean, English and Italian on the graphics card
component-translation-text = Translates between all these languages on the graphics card. Pages stay on this computer.
component-translation-text-android = Translates between these languages. Pages stay on your device. The first translation needs about 1.3 GB of extra storage.
component-translation-manga = Translation from Japanese
component-translation-manga-text = A second model, trained on manga dialogue
component-panels-text = Finds panels by looking at the drawing
component-cleaning = Drawing cleanup
component-cleaning-text = Restores the drawing behind translated text
component-dictionary-text = JMdict and KANJIDIC2, with meanings in English

## Diagnostics

diagnostics-title = Diagnostics
diagnostics-computer = Computer
diagnostics-computer-android = Device
diagnostics-processor = Processor
diagnostics-cores = { $cores } cores, { $threads } threads
diagnostics-memory = Memory
diagnostics-graphics = Graphics card
diagnostics-graphics-android = Graphics processor
diagnostics-free = { $free } free of { $total }
diagnostics-shared = { $free } available of { $total } shared
diagnostics-screen = Screen
diagnostics-screen-value = { $width } × { $height }, { $rate } Hz, scale { $scale }
diagnostics-hdr = HDR
diagnostics-power = Power
diagnostics-power-mains = Mains
diagnostics-power-mains-android = Plugged in
diagnostics-power-battery = Battery at { $charge }
diagnostics-power-battery-unknown = On battery
diagnostics-power-saver = Energy saver is on
diagnostics-network = Network
diagnostics-online = Connected
diagnostics-metered = Metered connection
diagnostics-disconnected = Not connected
diagnostics-program-memory = Memory used by Sumiya
diagnostics-frame-time = Frame time
diagnostics-cache = Data kept ready
diagnostics-cache-hits = Found { $percent } of the time
diagnostics-queues = Waiting jobs
diagnostics-database = Database
diagnostics-database-check = Check database
diagnostics-database-ok = The database is intact
diagnostics-database-bad = The database is damaged. Restore a backup.
diagnostics-database-compact = Compact database
diagnostics-extensions = Extension processes
diagnostics-logs = Logs
diagnostics-open-logs = Open log folder
diagnostics-export = Save a report
diagnostics-export-hint = Contains technical data, without titles, addresses or paths
diagnostics-copy = Copy details
unit-milliseconds = { $time } ms
diagnostics-not-yet = Nothing measured yet
diagnostics-pages-kept = Pages kept ready: { $size } of { $limit }
diagnostics-textures = Graphics memory in use
diagnostics-textures-detail = { $count ->
    [one] 1 image, limit { $limit }
   *[other] { NUMBER($count) } images, limit { $limit }
}
diagnostics-page-turn = Page turn
diagnostics-slowest = 99 times out of 100 within { $time }
diagnostics-again = Start measuring again
diagnostics-hits-memory = Pages already in memory
diagnostics-hits-disk = Pages already on disk
diagnostics-hits-disk-android = Pages already on the device
diagnostics-ahead = Pages prepared ahead
diagnostics-ahead-value = { $used } used of { $done }
diagnostics-pool = { $running } running of { $threads }, { $waiting } waiting
diagnostics-pool-cpu = Computing
diagnostics-pool-disk = Disk
diagnostics-workers = { $count ->
    [0] None running
    [one] 1 running
   *[other] { NUMBER($count) } running
}
diagnostics-timings = Durations
diagnostics-count = Times
diagnostics-median = Usually
diagnostics-most = 95 of 100
diagnostics-worst = 99 of 100
diagnostics-longest = Longest
diagnostics-saved = Report saved
diagnostics-database-size = Size
diagnostics-database-free = Space to give back
diagnostics-database-rows = Largest tables
diagnostics-database-schema = Version { $sqlite }, schema { $schema }
log-only-errors = Errors
log-only-warnings = Warnings
log-word-error = Error
log-word-warning = Warning
log-word-info = Information
log-copy = Copy the lines shown
log-nothing = Nothing to report
log-more = { $count ->
    [one] Show 1 more line
   *[other] Show more lines, { NUMBER($count) } left
}
metric-ai-ocr = Text recognition
metric-ai-translate = Translation
metric-db-read = Database read
metric-db-wait = Waiting for the database
metric-db-write = Database write
metric-download-page = Page download
metric-gpu-page = Page enhancement
metric-gpu-save = Saving an enhanced page
metric-gpu-session-open = Starting a model
metric-gpu-tile-blend = Joining tiles
metric-gpu-tile-pack = Preparing a tile
metric-gpu-tile-run = Computing a tile
metric-library-cover = Cover ready
metric-library-filter = Library filters
metric-library-query = Library read
metric-library-search = Search
metric-net-http = Network request
metric-pool-wait = Job waiting
metric-reader-archive-index = Opening an archive
metric-reader-archive-read = Reading from an archive
metric-reader-decode = Decoding a page
metric-reader-page-ready = Page ready
metric-reader-page-turn = Page turn
metric-render-frame = Drawing the window
metric-render-frame-android = Drawing the screen
metric-render-prepare = Fitting to size
metric-render-upload = Sending to the graphics card
metric-source-request = Answer of a source
metric-source-worker-start = Starting an extension

## Notifications

notify-new-chapters = { $count ->
    [one] New chapter
   *[other] { NUMBER($count) } new chapters
}
notify-new-chapters-many = { $titles } and { $count } more
notify-heading-releases = New chapters
notify-heading-downloads = Downloads
notify-open = Open
notify-read = Read
notify-download = Download
notify-mark-read = Mark as read
notify-pause = Pause
notify-downloading = Downloading chapters
notify-download-done = { $count ->
    [one] 1 chapter downloaded
   *[other] { NUMBER($count) } chapters downloaded
}
notify-downloads-away = Open Sumiya again to go on with the downloads
notify-download-retry = Waiting to try again
notify-download-folder = Waiting for the download folder
notify-download-failed = { $count ->
    [one] 1 chapter not downloaded
   *[other] { NUMBER($count) } chapters not downloaded
}
notify-update-failed = Could not check for new chapters
notify-off-in-windows = Notifications from Sumiya are turned off in Windows settings
notify-off-in-windows-linux = Notifications from Sumiya are turned off in the desktop settings
notify-off-in-windows-android = Notifications from Sumiya are turned off in the Android settings
notify-open-windows-settings = Open Windows settings
notify-open-windows-settings-linux = Open the desktop settings
notify-open-windows-settings-android = Open the Android settings

## Taskbar, tray and Explorer

jump-recent = Recently read
jump-resume = Resume last read
jump-library = Library
jump-downloads = Downloads
tray-open = Open Sumiya
tray-pause = Pause downloads
tray-resume = Resume downloads
tray-quit = Quit
badge-updates = { $count ->
    [one] 1 new chapter
   *[other] { NUMBER($count) } new chapters
}
explorer-title = File Explorer
explorer-title-linux = File manager
explorer-files = Open comics with Sumiya
explorer-files-hint = Adds Sumiya to “Open with” for CBZ, CBR, CB7, CBT and EPUB. The default program does not change.
explorer-folders = Item in the folder menu
explorer-folders-hint = Adds “Open with Sumiya” when you right-click a folder
explorer-thumbnails = Covers instead of icons
explorer-thumbnails-hint = Shows the first page of comics in Windows folders
explorer-thumbnails-hint-linux = Shows the first page of comics in the folders of the file manager
explorer-other-copy = Registered by another copy of Sumiya in { $path }
explorer-open-with = Open with Sumiya
explorer-file-kind = { $kind } comic
explorer-description = Reads comics from this computer and from online sources
explorer-default-apps = Choose the default program
tray-downloading = { $count ->
    [one] One chapter to download
   *[other] { $count } chapters to download
}
presence-reading = Reading
discord-now = Right now
discord-on = On
discord-hidden = Not visible
discord-off = The status is off
discord-incognito = Nothing is shown in incognito
discord-ready = It will appear when you open a chapter
discord-shown = Your friends can see that you are reading
discord-absent = Discord is not running on this computer. Sumiya tries again every now and then
discord-refused = Discord refused the status. Try restarting it
sign-in-page-title = Sumiya
sign-in-page-done = You are signed in. You can close this page and go back to Sumiya.
sign-in-page-failed = Signing in did not work. Go back to Sumiya and try again.
explorer-links = Links to Sumiya
explorer-links-linux = Menu of applications and links
explorer-links-hint = Lets notifications and browsers open a title or a chapter
explorer-links-hint-linux = Adds Sumiya and its icon to the menu, and lets browsers open a title or a chapter

## Dialogs

dialog-remove-title = Remove “{ $title }” from your library?
dialog-remove-title-body = Downloaded chapters stay on this computer.
dialog-remove-title-body-android = Downloaded chapters stay on this device.
dialog-remove-titles = { $count ->
    [one] Remove 1 title from your library?
   *[other] Remove { NUMBER($count) } titles from your library?
}
dialog-remove-files = Also delete downloaded chapters
dialog-delete-chapters = { $count ->
    [one] Delete 1 downloaded chapter?
   *[other] Delete { NUMBER($count) } downloaded chapters?
}
dialog-delete-chapters-body = You can download them again as long as the source has them.
dialog-forget-downloads = { $count ->
    [one] Forget 1 unavailable download?
   *[other] Forget { NUMBER($count) } unavailable downloads?
}
dialog-forget-downloads-body = Sumiya cannot reach the download folder. Any files still there will stay where they are. Your reading progress will be kept.
dialog-forget-downloads-yes = Forget
dialog-remove-extension = Remove “{ $name }”?
dialog-remove-repository = Remove the repository “{ $name }”?
dialog-remove-folder = Stop following this folder?
dialog-remove-folder-body = Its titles leave your library. The files are not touched.
dialog-clear-history = Clear history?
dialog-clear-history-body = Read chapters stay marked as read.
dialog-clear-statistics = Clear statistics?
dialog-clear-statistics-body = Reading times and sessions are deleted for good.
dialog-delete-profile = Delete the profile “{ $name }”?
dialog-delete-profile-body = The library, history and downloaded chapters of this profile are deleted for good.
dialog-remove-component = Remove “{ $name }”?
dialog-remove-component-body = This frees { $size }. You can install it again at any time.
dialog-reset-settings = Restore default settings?
dialog-reset-settings-body = Your library and reading progress do not change.
dialog-challenge = The website asks for a check
dialog-remove-files-size = { $count ->
    [one] 1 chapter, { $size }
   *[other] { NUMBER($count) } chapters, { $size }
}
dialog-cancel-downloads = { $count ->
    [one] Remove 1 chapter from the queue?
   *[other] Remove { NUMBER($count) } chapters from the queue?
}
dialog-cancel-downloads-body = The pages that already arrived stay for a while, so starting again is cheap.
dialog-remove-component-body-short = This frees { $size }.
dialog-move-downloads = Move the chapters already downloaded too?
dialog-move-downloads-body = { $count ->
    [one] 1 chapter, { $size }. If you say no it stays where it is and can still be read.
   *[other] { NUMBER($count) } chapters, { $size }. If you say no they stay where they are and can still be read.
}
dialog-move-downloads-yes = Move
dialog-compress = Compress the chapters already downloaded?
dialog-compress-body = Copies in { $format }, quality { $quality }, take the place of the pages from the site. To have those back you will have to download them again.
dialog-clear-searches = Clear recent searches?
dialog-clear-recent = Clear recent files?
dialog-forget-missing = { $count ->
    [one] Remove 1 missing file?
   *[other] Remove { NUMBER($count) } missing files?
}
dialog-forget-missing-body = They leave the library together with their progress. If the disk is only unplugged, plug it in and check the folders again.

## Empty states

empty-library = Your library is empty
empty-library-hint = Open a file, add a folder or look for a title in the sources
empty-library-filter = No titles match these filters
empty-home = Your reading will appear here
empty-updates = No updates
empty-updates-hint = New chapters of titles in your library appear here
empty-history = Nothing read yet
empty-history-hint = Chapters you open appear here
empty-marks = No bookmarks
empty-marks-hint = Add one while reading
empty-collections = No collections
empty-collections-hint = Gather titles by hand or let rules do it
empty-collection = This collection is empty
empty-search = No results
empty-search-hint = Try a shorter title or another language
empty-source = This source returned no titles
empty-extensions-filter = No extensions found
empty-downloads = No downloads
empty-downloads-hint = Download a chapter to read it without a network
empty-chapters = No chapters
empty-chapters-filter = No chapters match these filters
empty-statistics = No data yet
empty-offline = You are offline
empty-home-library = Start a title from your library and you will find it here
empty-collection-hint = Drag titles here from your library, or use their menu
empty-collection-smart-hint = No title matches its rules for now
empty-marks-filter = No bookmarks match
empty-statistics-more = Time, pages and habits appear here while you read. The data stays on this computer.
empty-statistics-more-android = Time, pages and habits appear here while you read. The data stays on this device.
empty-source-hint = The site answered with an empty list. Try again, or check the source’s preferences.

## First start

welcome-title = Welcome to Sumiya
welcome-body = One place for the comics on your computer and the ones online
welcome-body-android = One place for the comics on your device and the ones online
welcome-folder = Where are your comics?
welcome-sources = Do you also want to read online?
welcome-sources-hint = This needs a component to download and an extension repository of your choice
welcome-sources-hint-android = You need an extension repository of your choice
welcome-file-hint = Read a comic right away. It stays in your history, not in your library.
welcome-repository = Add an extension repository
welcome-drop = You can also drop files and folders on this window

## Messages

notice-title-added = “{ $title }” is in your library
notice-marked-read = { $count ->
    [one] 1 chapter marked as read
   *[other] { NUMBER($count) } chapters marked as read
}
notice-marked-unread = { $count ->
    [one] 1 chapter marked as unread
   *[other] { NUMBER($count) } chapters marked as unread
}
notice-deleted-chapters = { $count ->
    [one] 1 chapter deleted, { $size } freed
   *[other] { NUMBER($count) } chapters deleted, { $size } freed
}
notice-forgot-downloads = { $count ->
    [one] 1 download forgotten
   *[other] { NUMBER($count) } downloads forgotten
}
notice-exported = Exported to { $path }
notice-extension-installed = “{ $name }” is installed
notice-offline = Network not available
notice-online = Network available again
notice-controller-connected = Controller connected
notice-controller-disconnected = Controller disconnected
notice-controller-battery = The controller battery is low
notice-download-space = Downloads paused, the disk is almost full
notice-extension-restored = “{ $name }” went back to its previous version because the new one does not start
notice-extensions-updated = { $count ->
    [one] 1 extension updated
   *[other] { NUMBER($count) } extensions updated
}
notice-titles-set = { $count ->
    [one] 1 title: { $value }
   *[other] { NUMBER($count) } titles: { $value }
}
notice-titles-changed = { $count ->
    [one] 1 title changed
   *[other] { NUMBER($count) } titles changed
}
notice-titles-pinned = { $count ->
    [one] 1 title pinned
   *[other] { NUMBER($count) } titles pinned
}
notice-titles-unpinned = { $count ->
    [one] 1 title unpinned
   *[other] { NUMBER($count) } titles unpinned
}
notice-titles-added = { $count ->
    [one] 1 title added to your library
   *[other] { NUMBER($count) } titles added to your library
}
notice-titles-removed = { $count ->
    [one] 1 title removed from your library
   *[other] { NUMBER($count) } titles removed from your library
}
notice-titles-read = { $count ->
    [one] 1 title marked as read
   *[other] { NUMBER($count) } titles marked as read
}
notice-titles-unread = { $count ->
    [one] 1 title marked as unread
   *[other] { NUMBER($count) } titles marked as unread
}
notice-order-changed = Order changed
notice-collection-created = Collection created
notice-collection-saved = Collection saved
notice-deleted = “{ $name }” was deleted
notice-marks-removed = { $count ->
    [one] 1 bookmark removed
   *[other] { NUMBER($count) } bookmarks removed
}
notice-editions-joined = Editions linked
notice-edition-parted = Edition unlinked
notice-editions-kept = { $count ->
    [one] One edition kept, 1 removed from your library
   *[other] One edition kept, { NUMBER($count) } removed from your library
}
notice-cover-changed = Cover changed
notice-no-image-copied = There is no image in the clipboard

## Errors

# One for every kind of error; a more specific message replaces it where there is one.
error-title = Something went wrong
error-details = Technical details
error-cancelled = Cancelled
error-timeout = No answer in the expected time. Try again shortly.
error-network = The website is not answering properly. Try again shortly.
error-offline = A connection is needed. Check your network or offline mode.
error-challenge = The website asks for a check in the browser
error-rate-limited = Too many requests to the website. Try again in a few minutes.
error-auth = Your sign-in is not valid or has expired. Sign in again.
error-not-found = Not found
error-unsupported = Not available here
error-invalid = The data entered is not valid
error-corrupt = The data is damaged
error-conflict = Something else changed the same data. Try again.
error-storage = A file could not be read or written. Check the free space.
error-database = The database could not be updated
error-gpu = The graphics card did not complete the operation
error-worker = A Sumiya process stopped. Try again.
error-load = The extension does not start. Update it or install it again.
error-component = Install the required component first
error-permission = Windows does not allow this operation
error-permission-linux = The system does not allow this operation
error-integrity = The file does not match the published one and was not used
error-busy = Sumiya is busy. Try again shortly.
error-internal = Unexpected error. The details are in the log.
error-library-folder = The folder { $path } could not be read
error-archive-damaged = The file is damaged or incomplete
error-archive-method = The file uses a compression or protection Sumiya cannot read
error-archive-volume = Part { $number } of this archive is needed, in the same folder
error-book-changed = The file changed while being read. Open it again.
error-book-missing = The file is gone. It was moved or deleted.
error-book-too-many = The file contains too many pages
error-book-name = Rename the file or folder to use a name Sumiya can read
error-book-unreachable = The disk or network with this file cannot be reached
error-page-damaged = The image of this page is damaged
error-page-memory = Not enough free memory to open this page
error-page-dimensions = The image of this page is too large
error-page-format = The format of this image is not supported
error-codec-missing = Windows needs an extension from the Microsoft Store for this image
error-codec-missing-linux = This image needs the library libheif with its decoders. Install it from your distribution.
error-codec-missing-android = This version of Android cannot read this kind of image
error-keyring = The keyring of the desktop is closed or not running. Unlock it and try again.
error-keyring-android = Android couldn’t access the saved credentials. Unlock the device and try again.
error-chapter-changed = The source changed the pages of this chapter. Download it again.
error-download-place = The download folder cannot be used. Choose another one.
error-download-place-android = Waiting for the download folder. Reconnect it or choose it again to restore access.
error-download-source = Cannot reach { $path }. The chapter was left where it was.
error-folder-write = Sumiya needs a folder where it can create, rename and delete files. Choose another folder or check its permissions.
error-backup-folder = Cannot reach your backups. Reconnect the folder or choose it again to restore access.
error-download-space = Not enough space on the download disk
error-name-empty = A name is needed
error-name-taken = “{ $name }” already exists
error-shell-other-copy = Already registered by another copy of Sumiya in { $path }. Remove it from that copy.
error-shell-path = Sumiya is in a folder with characters Windows does not accept here. Move it and try again.
error-shell-path-linux = Sumiya is in a folder with characters the desktop does not accept here. Move it and try again.
error-archive-encrypted = The file is protected by a password and Sumiya cannot open it
error-book-empty = No images in this file
error-book-format = Sumiya cannot read files like “{ $name }”
error-book-series = This folder contains several volumes. Add it to the library folders.
error-epub-text = This book is made of text. Sumiya reads only picture books.
error-page-missing = Page { $page } does not exist
error-page-too-large = This page takes up { $mib } MB, more than Sumiya can open
error-page-too-tall = This page is too large to be enlarged. It stays as it is.
error-file-exists = A file already exists at { $path }
error-library-unreachable = The folder { $path } cannot be reached. Its titles stay in your library.
error-library-watch = Changes in a folder cannot be followed. Check it by hand.
error-chapter-empty = The source has no pages for this chapter
error-extension-altered = The files of the extension were changed. Install it again.
error-extension-busy = Another window is using this extension. Try again shortly.
error-extension-busy-android = This extension is busy. Try again shortly.
error-extension-signature = The signature of the extension is not valid and it was not started
error-rate-limited-for = { $seconds ->
    [one] The website asks to wait 1 second
   *[other] The website asks to wait { $seconds } seconds
}
error-source-answer = The extension did not understand the website. Try updating it.
error-source-browser = This source needs a built-in browser that Sumiya does not offer
error-source-down = The website has a problem (code { $status }). Try again later.
error-source-gone = This page no longer exists on the website
error-source-incompatible = This extension is not compatible with Sumiya. Look for an update.
error-source-login = The website asks you to sign in. Check the source preferences.
error-source-message = Message from the source: { $message }
error-source-missing = The source is no longer part of the extension
error-source-refused = The website refused the request (code { $status })
error-source-status = The website answered with code { $status }
error-gpu-component = To use { $provider }, install its component first
error-gpu-driver = The graphics driver is too old. You have version { $driver } and at least { $needed } is needed.
error-gpu-failed = { $provider } does not work on this graphics card
error-gpu-memory = Not enough graphics memory. Close other programs or choose a lower quality.
error-gpu-memory-android = Not enough free memory right now. Close other apps and try again.
error-gpu-none = No graphics card compatible with DirectX 12
error-gpu-none-linux = No graphics card with Vulkan
error-gpu-none-android = No Vulkan graphics processor compatible with WebGPU
error-gpu-hot = This device is too hot. Let it cool down before trying again.
error-gpu-partial = This model can’t run entirely on the graphics processor. Choose another model.
error-gpu-writable = The WebGPU library isn’t read-only. Verify it in Components and install it again.
error-gpu-precision = This network needs a graphics card with 16-bit arithmetic
error-gpu-provider = { $provider } is not compatible with this graphics card
error-models-missing = The model { $model } is not installed
error-tracking-client = Register an application on the website of the service with the address { $address }, then enter its identifier here
error-tracking-code = The pasted text does not contain a sign-in code
error-tracking-login = Your sign-in has expired. Connect the service again.
error-tracking-port = Signing in uses port { $port }, which another program is using. Close it and try again.
error-tracking-refused = The service refused the sign-in. Check the identifier and the secret.
error-tracking-state = The answer does not match the sign-in Sumiya started. Start again.
error-tracking-token-wanted = The secret of the application is needed as well
error-file-missing = { $path } could not be found
error-model-refused = The model { $model } cannot be used with this graphics card
error-root-nested = This folder is already part of { $path }
error-catalogue-busy = { $seconds ->
    [one] AniList asks to wait 1 second
   *[other] AniList asks to wait { $seconds } seconds
}
error-catalogue-down = AniList is not answering. Try again later.
error-catalogue-off = Automatic requests to public catalogues are turned off in the settings
error-shell-thumbnails = Windows does not show covers on this computer. No changes were kept.
error-shell-thumbnails-linux = This desktop does not show the covers Sumiya makes. No changes were kept.
error-component-in-use = The component is in use. Restart Sumiya and try again.
error-component-needed = Another installed component needs it. Remove that one first.
error-disk-space = { BYTES($needed) } are needed and the disk has { BYTES($free) } left
error-download-damaged = The downloaded file was damaged and has been deleted. Try again.
error-package-unavailable = This component is not available for this version of Sumiya
error-no-previous-version = There is no previous version to go back to
error-update-profile = The previous version cannot open an updated profile. Sumiya kept the current version and your data.
error-update-folder = Sumiya cannot write in its own folder. Move it somewhere writable and try again.
error-update-swap = The update did not succeed. The current version was kept.
error-update-unsigned = This copy of Sumiya cannot check updates
error-signature = The signature is not valid and the content was not used
error-repository-format = This address does not contain a readable extension repository
error-repository-key = The repository uses a different signature from the one you trusted. Remove it and add it again only if you know why.
error-repository-partial = The repository could not be removed. Already uninstalled: { $names }
error-collection-rule = The rules of this collection cannot be read
error-repository-used = { $count ->
    [one] 1 installed extension comes from this repository. Remove it first.
   *[other] { NUMBER($count) } installed extensions come from this repository. Remove them first.
}
error-extension-conflict = The source { $name } is already offered by another installed extension
error-extension-disabled = The extension of this source is turned off
error-extension-library = The extension needs version { $version } of the interface, which Sumiya does not support
error-extension-missing = The repository no longer has this extension
error-extension-owner = This extension is already installed from another repository
error-webview-empty = The website saved no cookies. Complete the check before closing the window.
error-webview-empty-android = The site saved no cookies. Finish the check before going back.
error-webview-missing = Microsoft Edge WebView2 is needed. Install it from the Microsoft website.
error-webview-missing-linux = The library WebKitGTK 4.1 is needed. Install it from your distribution.
error-sync-folder = The folder { $path } cannot be reached. Check that the disk is connected.
error-sync-folder-android = Cannot reach { $path }. Reconnect the folder or choose it again to restore access.
error-sync-insecure = The address must start with https, otherwise the password would travel in the clear
error-sync-login = User name or password not accepted
error-sync-passphrase = The passphrase is missing or not right
error-sync-plain = The data in this place is not encrypted. Remove the passphrase or choose another place.
error-no-counterpart = The other edition does not have this chapter
error-backup-damaged = The backup is damaged and was not used
error-backup-format = This file is not a backup of Sumiya or Mihon
error-backup-newer = The backup comes from a newer version. Update Sumiya and try again.
error-profile-name = A profile with this name already exists
error-profile-open = You cannot delete the profile in use. Switch to another one first.
error-source-this-computer = This extension looks for a server on this computer. You can allow it on its page among the extensions.
error-source-this-computer-android = This extension looks for a server on this device. You can allow it on its page among the extensions.
error-text-component = To read text, install “Text recognition” from the components
error-translation-component = To translate, install “Translation” from the components
error-translation-provider = Translation runs on DirectML or CUDA. Install one of them from the components.
error-translation-provider-linux = Translation runs on WebGPU or CUDA. Install one of them from the components.
error-translation-provider-android = Install WebGPU in Components to translate pages.
error-translation-memory = Translation needs a graphics card with at least 5 GB of memory
error-translation-memory-android = Not enough free memory for translation. Close other apps and try again.
error-panels-component = To find panels, install their component
error-dictionary-component = To look up words, install the dictionary from the components

## About

about-title = About Sumiya
about-version = Version { $version }
about-licences = Licences
about-data-folder = Data folder
about-content = Sumiya does not contain or distribute any works. Respect the rights of authors.
about-packages = Every package
about-packages-search = Search for a package or a licence
about-packages-search-android = Package or licence
about-work-rune = Draws the interface
about-work-inter = The typeface of the texts
about-work-sqlite = Keeps the library
