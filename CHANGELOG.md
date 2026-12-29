# Changelog

## 0.5.2

### Downloads
- Exports with enhanced pages are all in the format you choose in *Settings → Downloads*, pages in colour included: before, those were JPEG next to PNG and WebP. As PNG they now lose nothing and take more;
  as WebP they are smaller than they were. Black-and-white pages still lose nothing in any format.

## 0.5.1

### Reading
- Enhanced black-and-white pages have even greys again. Since 0.3.3 they showed blotches around outlines and speed lines, on every system and card. Pages enhanced in the meantime are made again when
  you open them; chapters you exported enhanced have to be exported again.

### Downloads
- New downloads can take less space: choose JPEG, WebP, AVIF or JPEG XL in *Settings → Downloads*, each with its own quality. Pages that would gain little stay as the site sends them, and so does everything
  if you change nothing. WebP and JPEG XL at 100 lose nothing.
- Chapters you already have can be compressed too, all together or title by title, in *Downloads → Space*. Sumiya asks first: the pages from the site are replaced.
- In exports with enhanced pages, those in black and white take a third of the space, with the same pixels. In *Settings → Downloads* you can choose WebP or JPEG XL for them, smaller still and always without loss.
  With JPEG XL the pages in colour are JPEG XL too: a third smaller than the JPEG they were, and closer to the original.
- AVIF pages open also on computers without a codec for them.

## 0.5.0

Android does nearly everything the computer does, and answers the finger.

Copies up to 0.4.0 cannot take this version by themselves: install it once by hand, over the old one. Library and settings stay.

### Android
- Scrolling follows the finger to the end. The heading slides away with the page instead of making it jump, pulling at the top gives one soft rebound, and a swipe no longer stops half
  way on Home, titles, Updates and History. Scrolling over a slider no longer changes the setting.
- Enhance pages, recognise text and translate balloons on the device. Install the parts you want in *Settings → Components*. Automatic enhancement says when it waits for power; you can still
  enhance one page by hand, or allow it on battery.
- Choose a folder of the phone or of a cloud drive for synchronisation, automatic backups and downloads. Saved chapters can be moved either way, and an interrupted move goes on.
- Separate profiles, each with its own library, history and settings. Downloads go on when you switch back.
- Read with a controller, and choose what its buttons do.
- The menus of collections, downloads and sources offer what needed a mouse. Tap a chart to read its values. *More → Search titles and commands* finds everything.
- Large text fits better, a search that fails says why and can be tried again, and a form keeps what you had written when you come back to it.
- Home shows the first books sooner. Sumiya needs about half the memory there, gives more back when you leave, and does nothing while the page stands still.
- Downloads of short chapters keep going when you lock the phone.
- AVIF pages open on Android 10 and 11 as well.
- A rare black screen at the start is gone.

### Reading
- Pages follow your finger and can be pulled back. A touch stops a moving strip without opening the controls, repeated flicks build speed, quick swipes all count, and you can turn the page from the edge
  of a zoomed one.
- Scrolling on into a chapter that is still loading no longer goes back to an earlier one, nor does dragging a strip with the mouse or a pen while the chapter before it arrives.
- With gestures, Android’s Back works while you read in full screen, on Android 12 and later.

### Backups and downloads
- Profiles and computers that share a folder for automatic backups no longer delete each other’s copies.
- One missing chapter, a cancelled one, or a folder that does not answer no longer stops the others. Downloads on a card you have lost can be forgotten without losing your progress.
- “Mark as read” and “Download” on an old notification act only in the profile they belong to.

## 0.4.0

A version about solidity: some two hundred faults mended, less work done for the same result, and an interface made for the phone.

### Android
- The interface is made for the phone, no longer the one of the computer made larger. One heading for each page with an arrow to go back, five places at the bottom, menus and
  filters that come up from below, forms on the whole screen. In landscape the five places stand at the side.
- In the reader the title and the chapter are together at the top, options and thumbnails near the thumb. What needs a mouse or a wide window is gone.
- Settings are a list of sections, with a search. Back never loses your place, nor a form half filled in: Sumiya asks first.
- “Mark as read” and “Download” on a notification do their work without opening Sumiya.
- Books on slow services, such as a cloud drive, open however long they take. One service that does not answer no longer stops the others, nor makes your books look missing.
- Your place and reading time are saved when you leave the application, and a backup being exported survives a restart.
- A renamed book is recognised, also in folders inside other folders. Large HEIC and AVIF pages need less memory.
- Updating a large library no longer freezes the first start.

### Reading
- Automatic scrolling remembers your place, waits for a chapter that is slow to open, and stops when you leave the page.
- Turning pages, swiping up and down, zooming for a moment and reading panel by panel stay right while pages load, the window changes size or the phone is turned.
- Tall strips scroll more smoothly, and an enhanced page stays sharp while a better one is prepared.
- If the next chapter fails to load in the background, Sumiya tries again by itself.
- Preferences of a chapter no longer pass to the one after it. A note half written is not lost by pressing outside it.
- The reader gives memory back when another page covers it.

### Library
- Renaming, moving and exchanging books or whole series keeps progress, ratings, notes, categories and tracking. A better edition in the place of the old one keeps your place.
- “Remove missing” touches only books Sumiya has really looked for: not those on a drive that is away, nor those just restored.
- Covers, pages and preferences of a deleted title no longer end up on another one.
- Several titles moved quickly in a collection all keep their new place. Renaming a collection no longer changes the rules of others.
- Home, collections and long lists read less data. More EPUB, solid RAR and folders with unusual names open.

### Downloads
- Downloads survive a connection that comes and goes, wait as long as a site asks, and go on by themselves after a check of the site you have passed. What you paused stays paused.
- Long queues answer faster, and an empty one leaves the disks alone.
- Deleting chapters does not hold up reading. If it is interrupted, chapters come back whole at the next start.
- A chapter saved again to be read once more is not deleted as already read.
- Offline mode also stops updates and components, and keeps what has already arrived.

### Sources and extensions
- Sign-ins and checks of a site last longer, also after a restart.
- Pages, pictures and scripts of extensions fail less when there are many at once.
- The list of extensions stays current even without automatic updates, which wait for a connection without limits and for a moment in which the extension is not in use.
- Extensions are held more strictly apart from the rest of the system. A full copy of Sumiya can update its support for extensions.

### Backups, sync and tracking
- Backups contain the covers you chose and the folders you follow. After a restore those folders wait for you to turn them on in *Settings → Library*. A damaged cover no longer stops automatic backups.
- Sync recovers from missing or damaged files, and asks before it forgets a device whose files are incomplete.
- AniList and MyAnimeList work independently, and you can disconnect while changes are waiting. Progress you correct on the site stays corrected. Novels are no longer taken for manga.

### Text and enhancement
- Corrections stay on their balloon when you change crop, direction or language.
- Long translations no longer stop half way, and a balloon without an answer keeps its original text. Looking up Japanese words is faster.
- Enhancement recovers when the driver restarts. A damaged page no longer stops the rest of the chapter, and one network that fails does not rule out the others.

### Updates
- An update that fails leaves the present version working and says so. Sumiya does not go back to a version that cannot open your library.

## 0.3.4

### Android
- A first version for Android 10 and later, on phones and tablets. It follows folders and opens files through the system, reads them in place, and has the
  whole reader, the library, history, statistics, backups and sync. Enhancement is not there yet: see [ANDROID](ANDROID.md).
- Mihon extensions work, from the repositories you add: browse, search, read online, download, follow new chapters. There is no component to install, and each extension runs
  in an isolated process without permissions.
- New versions are downloaded and checked in the application. Android asks before installing them, and your library stays.
- Saved chapters are exported to the place you choose. The page comes back at the chapter you were reading, and the language follows the one of the system.
- Downloads go on when you leave Sumiya, turn the screen off or swipe it away from recent apps. You can pause them from the notification.

### Settings
- Sumiya can open on the library instead of the home page, and keeps its logs for as many days as you say.
- Notifications follow the downloads, with a button to pause them, and say how many chapters are ready. If you like they also tell of downloads and automatic checks that failed.
- The languages offered for the translation are those it knows. The setting for the readings of kanji, which had no effect, is gone.
- What arrives from another computer or from a backup applies at once and stays. The presets for each kind of work travel with the settings and are in the backups.
- Undoing a reset brings back only what the reset changed.

### Reading
- Panels follow the crop and the direction as soon as you change them.
- Scrolling fast through an enhanced strip shows the plain page until the better one is ready, without gaps.
- Going back to a chapter from the list resumes where you left it a moment ago.
- Several windows: files, messages and pages open in the one that asked, and Discord shows the one still being read.

### Library
- Smart collections follow a category or a tag when you rename it. One whose rules cannot be read says so and is left as it is.
- Titles you have marked as different are not proposed as duplicates again.
- The number of new chapters leaves out the groups you hide, as the list does.
- Notes keep the spaces while you type and are saved when a window or the application closes. Corrections to a title stay in the editor if they cannot be saved.
- The order chosen in one window reaches the others.
- History that expires on one computer leaves the progress on the others alone.
- HEIC pictures can be covers. If a new cover cannot be saved, the old one stays.
- Pages renamed inside a folder are found under their new names.

### Sources and components
- A site that asks for a check opens on the page that asked. On Linux the window also lets through the checks that live in a frame.
- The permission to reach this computer goes away with the extension it was given to, also when you keep its settings.
- The search knows the repositories you have already added, and the lists of a source follow its extension and its preferences.
- Graphics memory is given back after text and translation too, and recognised text stays within its limit on disk.
- On Linux the version of an NVIDIA driver is read whole before recommending a component.
- AniList: tracking leaves room for the searches of the catalogue.
- `restore --replace` works for Mihon backups as well.
- Updates remove the files that are no longer part of Sumiya.

## 0.3.3

### Reading
- Long strips keep their place as the sizes of a whole chapter arrive together. Hovering over the page slider no longer asks for thumbnails of the entire book.
- Changing the crop or the enhancement network in quick succession no longer brings back the old picture. Changing language or leaving the reader cancels text work that is no longer needed.
- Text on split spreads stays on the half being read. Translations respect line breaks and keep punctuation with the words around it.
- A second window keeps its own reading session. Closing it no longer overwrites a more recent position in another window.
- The title stays visible on compact reader bars even when it is also the chapter name. File dialogs now list HEIC, HEIF and TIFF too.

### Library and sources
- Search, unread counts and selections follow changes to titles, alternative names, filters and hidden groups. A slow answer cannot replace a newer search.
- Older repository addresses can find a newer index. Updating or rolling back an extension keeps the compatibility information of the version actually installed.
- Download repairs keep the original pages until replacements are ready, and leave the reader's own files alone. The space breakdown can show more than 400 titles.

### Profiles and sync
- On Linux, books and folders whose names differ only in capital letters are distinct. If a previous version merged two books, progress stays with the last recorded spelling.
- Sync keeps changes made while it is running. WebDAV credentials are tied to the destination: you may need to enter them again after upgrading.
- Backups are checked before publication. An interrupted page export no longer truncates an existing file.
- The database is copied before upgrading. Keep that copy if you need to go back to an older version.

### Linux
- Sumiya runs on Linux, on Wayland and X11, for x86-64 and ARM computers. Everything is there: extensions in isolated processes, enhancement, text and
  translation, notifications, the notification area, controllers, comics and covers in the file manager, sync, updates.
- The strongest isolation uses Landlock and a system call filter. If the system cannot provide it, check the isolation level shown for the extension before using it.

### Graphics card
- On Linux enhancement and text recognition use WebGPU on compatible Vulkan cards. Translation also needs 16-bit arithmetic. On Windows DirectML
  supports DirectX 12 cards. TensorRT and CUDA are there for NVIDIA cards on both.
- MangaJaNai keeps solid shades of grey on opaque black-and-white pages instead of adding a pattern of dots there.
- On Linux, diagnostics distinguish shared graphics memory from dedicated memory. The `text` command now loads the installed GPU libraries without opening a window.
- Enhancement gives priority to the page on screen without waiting for the next timer. Large PNG exports can be written straight from bands on disk.
  The command line no longer silently reduces an explicit 4× request to 2× to fit the interactive reader's memory budget.

### Fixed
- Extensions update. Since 0.3.0 every update of an installed extension failed with an error of the database.
- On Linux online sources start. The first files published for Linux looked for Java where Windows keeps it, and the page of the extensions never got past
  the first step.
- Alternative titles that come from sync or from a tracking service are found by the search.
- A translation no longer disappears when one of its words is wider than the balloon.

## 0.3.2

- The Discord status stays for as long as you read. In 0.3.1 Sumiya took a silent Discord for one that had been closed, and the status went away after a few seconds.

## 0.3.1

- The Discord status works. In 0.3.0 the switch did nothing: Sumiya was not registered with Discord, and the first chapter opened was never announced.
- The settings say whether your friends can see the status, and if not, why. It also comes back after Discord is closed and opened again.
- Bookmarks, other editions and the colour of the cover are always there from the first chapter opened. They could be missing until the next one.

## 0.3.0

Sumiya rewritten from the ground up: same profile, same progress, almost everything else is new.

### Reading
- Chapters flow into one another, strips can be any length, and reading resumes at the exact point, even inside a page.
- Zoom on the pointer, temporary zoom, a lens, inertia, reading panel by panel, automatic scrolling, several windows.
- An overview of the pages, previews on the slider, bookmarks, favourite pages and notes.
- Brightness, contrast, gamma, levels, saturation, temperature and sharpness in real time; preferences for everything, a source, a title or a volume.
- Any page of an archive in a fraction of a millisecond, solid RAR and 7z, TAR, ComicInfo.

### Library
- A home page to arrange, manual and smart collections with rules, tags, ratings, notes, reading states.
- Instant search that forgives typos, knows alternative titles and looks inside the text recognised on the pages.
- Folders that follow themselves: moved or renamed files keep their progress.
- A release calendar with predictions, duplicates, editions of the same work, undo for changes made in bulk.
- Hidden scanlators are neither listed nor counted as unread.
- Statistics with goals, streaks, habits and a review of the year to export as pictures.

### Sources and downloads
- Extensions stay awake between requests, each in an isolated process without access to your files.
- One search across all sources, with results grouped by work, and a Discover page.
- One queue with priorities, schedules, bandwidth limits, verification and repair, and chapters kept ready ahead of time.
- Back to the previous version of an extension, on its own if the new one does not start.

### Graphics card
- Pages enhanced two to nine times faster, starting from the visible part, even on huge strips.
- Your own ONNX models, a benchmark of the card, comparison side by side or with a slider, preparation while the computer is idle.
- Text recognition in five languages, translation lettered into the balloons (experimental), a Japanese dictionary. All on your computer.

### Data
- Verified automatic backups, exchange with Mihon, sync between computers over a folder or WebDAV, encrypted if you like.
- Separate profiles for several people. AniList, MyAnimeList and Discord, only if you connect them.

### Looks
- A new interface with tabs, context menus, multiple selection and a command palette with Ctrl+K.
- Dark, light, AMOLED and custom themes, and a colour taken from the cover.
- Complete in English and Italian. Another language is one more file.

### Distribution
- A base archive of about 45 MB. Everything else is installed from the settings, with digests and signatures checked.
- Optional, signed updates that can be undone.

### Good to know
- At the first start the 0.2 database is copied to `backups` and upgraded. Version 0.2 cannot open it any more.
- `manga-reader.exe` is gone: its commands are in `sumiya.exe`. Delete the old one if you extract over 0.2.
- Windows 10 is no longer tested.
