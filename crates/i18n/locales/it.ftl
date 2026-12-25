# Testi di Sumiya in italiano.
#
# Frasi brevi e concrete, senza punti esclamativi. Apostrofo tipografico ’, virgolette “ ”.
# Termini: capitolo, pagina, tavola (doppia), fonte, estensione, raccolta, categoria, segnalibro.
# Ogni messaggio sta nella sua sezione; quelli nuovi vanno in fondo alla sezione, in tutte le lingue.

## Language and formats

# The name of the language, in the language itself.
language-self = Italiano
format-decimal = ,
format-group = .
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
list-and = { $first } e { $last }
month-1 = gennaio
month-2 = febbraio
month-3 = marzo
month-4 = aprile
month-5 = maggio
month-6 = giugno
month-7 = luglio
month-8 = agosto
month-9 = settembre
month-10 = ottobre
month-11 = novembre
month-12 = dicembre
month-short-1 = gen
month-short-2 = feb
month-short-3 = mar
month-short-4 = apr
month-short-5 = mag
month-short-6 = giu
month-short-7 = lug
month-short-8 = ago
month-short-9 = set
month-short-10 = ott
month-short-11 = nov
month-short-12 = dic
# Monday is 1.
weekday-1 = lunedì
weekday-2 = martedì
weekday-3 = mercoledì
weekday-4 = giovedì
weekday-5 = venerdì
weekday-6 = sabato
weekday-7 = domenica
weekday-short-1 = lun
weekday-short-2 = mar
weekday-short-3 = mer
weekday-short-4 = gio
weekday-short-5 = ven
weekday-short-6 = sab
weekday-short-7 = dom
relative-now = adesso
relative-minutes = { $count ->
    [one] 1 minuto fa
   *[other] { $count } minuti fa
}
relative-in-minutes = { $count ->
    [one] tra 1 minuto
   *[other] tra { $count } minuti
}
relative-hours = { $count ->
    [0] poco fa
    [one] 1 ora fa
   *[other] { $count } ore fa
}
relative-in-hours = { $count ->
    [0] tra poco
    [one] tra 1 ora
   *[other] tra { $count } ore
}
relative-yesterday = ieri
relative-tomorrow = domani
relative-days = { $count ->
    [one] 1 giorno fa
   *[other] { $count } giorni fa
}
relative-in-days = { $count ->
    [one] tra 1 giorno
   *[other] tra { $count } giorni
}
duration-seconds = { $count } s
duration-minutes = { $count } min
duration-hours = { $count } h
duration-hours-and = { $count } h { $rest } min
duration-days = { $count ->
    [one] 1 giorno
   *[other] { $count } giorni
}
duration-days-and = { $count ->
    [one] 1 giorno e { $rest } h
   *[other] { $count } giorni e { $rest } h
}
size-b = { $size } byte
size-kb = { $size } kB
size-mb = { $size } MB
size-gb = { $size } GB
size-tb = { $size } TB
size-per-second = { $size }/s

## Languages

lang-all = Più lingue
lang-other = Altra lingua
lang-en = Inglese
lang-it = Italiano
lang-ja = Giapponese
lang-ko = Coreano
lang-zh = Cinese
lang-zh-hans = Cinese semplificato
lang-zh-hant = Cinese tradizionale
lang-zh-cn = Cinese semplificato
lang-zh-tw = Cinese tradizionale
lang-zh-hk = Cinese (Hong Kong)
lang-es = Spagnolo
lang-es-419 = Spagnolo (America Latina)
lang-pt = Portoghese
lang-pt-br = Portoghese (Brasile)
lang-pt-pt = Portoghese (Portogallo)
lang-fr = Francese
lang-de = Tedesco
lang-nl = Olandese
lang-pl = Polacco
lang-ru = Russo
lang-uk = Ucraino
lang-be = Bielorusso
lang-bg = Bulgaro
lang-cs = Ceco
lang-sk = Slovacco
lang-sl = Sloveno
lang-hr = Croato
lang-sr = Serbo
lang-bs = Bosniaco
lang-cnr = Montenegrino
lang-mk = Macedone
lang-sq = Albanese
lang-ro = Rumeno
lang-hu = Ungherese
lang-el = Greco
lang-tr = Turco
lang-ar = Arabo
lang-he = Ebraico
lang-iw = Ebraico
lang-fa = Persiano
lang-hi = Hindi
lang-bn = Bengalese
lang-ta = Tamil
lang-te = Telugu
lang-ml = Malayalam
lang-ne = Nepalese
lang-ur = Urdu
lang-th = Thailandese
lang-vi = Vietnamita
lang-id = Indonesiano
lang-in = Indonesiano
lang-ms = Malese
lang-fil = Filippino
lang-tl = Tagalog
lang-ceb = Cebuano
lang-my = Birmano
lang-km = Khmer
lang-lo = Lao
lang-mn = Mongolo
lang-ka = Georgiano
lang-hy = Armeno
lang-az = Azero
lang-kk = Kazako
lang-uz = Uzbeco
lang-ca = Catalano
lang-eu = Basco
lang-gl = Galiziano
lang-da = Danese
lang-sv = Svedese
lang-no = Norvegese
lang-nb = Norvegese
lang-fi = Finlandese
lang-is = Islandese
lang-et = Estone
lang-lv = Lettone
lang-lt = Lituano
lang-ga = Irlandese
lang-la = Latino
lang-eo = Esperanto
lang-af = Afrikaans
lang-sw = Swahili

## Common words

ok = Va bene
yes = Sì
no = No
on = Attivo
off = Spento
auto = Automatico
none = Nessuno
all = Tutti
any = Qualsiasi
other = Altro
more = Altro
less = Riduci
unknown = Sconosciuto
never = Mai
always = Sempre
default = Predefinito
custom = Personalizzato
unlimited = Senza limite
cancel = Annulla
confirm = Conferma
close = Chiudi
save = Salva
done = Fatto
apply = Applica
reset = Ripristina
clear = Cancella
add = Aggiungi
create = Crea
edit = Modifica
rename = Rinomina
remove = Rimuovi
delete = Elimina
undo = Annulla modifica
redo = Ripeti modifica
cut = Taglia
copy = Copia
paste = Incolla
select-all = Seleziona tutto
select-none = Deseleziona tutto
select = Seleziona
selected-count = { $count ->
    [one] 1 selezionato
   *[other] { NUMBER($count) } selezionati
}
open = Apri
open-file = Apri file
open-folder = Apri cartella
show-in-folder = Mostra nella cartella
choose-folder = Scegli cartella
choose-file = Scegli file
import = Importa
export = Esporta
install = Installa
uninstall = Disinstalla
update = Aggiorna
refresh = Aggiorna
retry = Riprova
continue = Continua
skip = Salta
back = Indietro
forward = Avanti
next = Successivo
previous = Precedente
start = Avvia
stop = Ferma
pause = Pausa
resume = Riprendi
search = Cerca
filter = Filtra
filters = Filtri
sort = Ordina
group = Raggruppa
options = Opzioni
details = Dettagli
name = Nome
description = Descrizione
title = Titolo
author = Autore
artist = Disegnatore
language = Lingua
source = Fonte
rating = Voto
rating-none = Senza voto
date = Data
size = Dimensione
status = Stato
version = Versione
folder = Cartella
file = File
page = Pagina
pages = Pagine
chapter = Capitolo
chapters = Capitoli
volume = Volume
loading = Caricamento
working = Lavoro in corso
learn-more = Maggiori informazioni
not-now = Non ora
do-not-ask-again = Non chiedere più
copied = Copiato
saved = Salvato
minimize = Riduci a icona
maximize = Ingrandisci
restore = Ripristina
ascending = Crescente
descending = Decrescente
drag-to-reorder = Trascina per cambiare l’ordine
move-up = Sposta su
move-down = Sposta giù
titles-count = { $count ->
    [one] 1 titolo
   *[other] { NUMBER($count) } titoli
}
chapters-count = { $count ->
    [one] 1 capitolo
   *[other] { NUMBER($count) } capitoli
}
pages-count = { $count ->
    [one] 1 pagina
   *[other] { NUMBER($count) } pagine
}
volumes-count = { $count ->
    [one] 1 volume
   *[other] { NUMBER($count) } volumi
}
sources-count = { $count ->
    [one] 1 fonte
   *[other] { NUMBER($count) } fonti
}
results-count = { $count ->
    [0] Nessun risultato
    [one] 1 risultato
   *[other] { NUMBER($count) } risultati
}
errors-count = { $count ->
    [one] 1 errore
   *[other] { NUMBER($count) } errori
}
days-count = { $count ->
    [one] 1 giorno
   *[other] { NUMBER($count) } giorni
}
hours-count = { $count ->
    [one] 1 ora
   *[other] { NUMBER($count) } ore
}
minutes-count = { $count ->
    [one] 1 minuto
   *[other] { NUMBER($count) } minuti
}
of-total = { $done } di { $total }
languages-count = { $count ->
    [one] 1 lingua
   *[other] { NUMBER($count) } lingue
}
list-and-more = { $list } e altre { $count }
latency-ms = { $time } ms
latency-s = { $time } s

## Navigation

nav-home = Inizio
nav-library = Libreria
nav-collections = Raccolte
nav-updates = Novità
nav-history = Cronologia
nav-discover = Scopri
nav-sources = Fonti
nav-extensions = Estensioni
nav-downloads = Download
nav-statistics = Statistiche
nav-marks = Segnalibri
nav-settings = Impostazioni
nav-search = Ricerca
nav-main = Navigazione principale
new-tab = Nuova scheda
close-tab = Chiudi scheda
close-other-tabs = Chiudi le altre schede
duplicate-tab = Duplica scheda
move-to-new-window = Sposta in una nuova finestra
open-in-new-tab = Apri in una nuova scheda
open-in-new-window = Apri in una nuova finestra
offline-mode-on = Modalità offline
incognito-on = Incognito
press-to-turn-off = Premi per disattivare
drop-to-open = Rilascia per aprire
comic-files = Fumetti e immagini

## Commands

# Shown in the palette, in menus and in the list of shortcuts.
palette-hint = Cerca un titolo o un comando
search-everywhere-for = Cerca “{ $text }” in tutte le fonti
command-palette = Cerca titoli e comandi
command-home = Vai all’inizio
command-library = Vai alla libreria
command-updates = Vai alle novità
command-history = Vai alla cronologia
command-discover = Vai a Scopri
command-search = Cerca in tutte le fonti
command-sources = Vai alle fonti
command-collections = Vai alle raccolte
command-marks = Vai ai segnalibri
command-extensions = Vai alle estensioni
command-downloads = Vai ai download
command-statistics = Vai alle statistiche
command-settings = Apri le impostazioni
command-open-file = Apri un file
command-open-folder = Apri una cartella
command-back = Indietro
command-forward = Avanti
command-new-tab = Nuova scheda
command-close-tab = Chiudi la scheda
command-next-tab = Scheda successiva
command-previous-tab = Scheda precedente
command-new-window = Nuova finestra
command-fullscreen = Schermo intero
command-sidebar = Riduci o espandi la barra laterale
command-incognito = Attiva o disattiva l’incognito
command-offline = Attiva o disattiva la modalità offline
command-keyboard-help = Scorciatoie da tastiera
command-quit = Esci da Sumiya
command-find = Cerca in questa pagina
command-refresh = Aggiorna questa pagina
command-resume = Riprendi l’ultima lettura
command-update-library = Cerca nuovi capitoli
command-pause-downloads = Metti in pausa i download
command-resume-downloads = Riprendi i download
command-backup = Crea un backup
command-sync = Sincronizza adesso
command-switch-profile = Cambia profilo
command-page-next = Pagina successiva
command-page-previous = Pagina precedente
command-page-first = Prima pagina
command-page-last = Ultima pagina
command-page-go = Vai alla pagina
command-chapter-next = Capitolo successivo
command-chapter-previous = Capitolo precedente
command-chapter-list = Elenco dei capitoli
command-page-list = Miniature delle pagine
command-zoom-in = Aumenta lo zoom
command-zoom-out = Riduci lo zoom
command-zoom-reset = Zoom normale
command-lens = Lente
command-next-mode = Cambia disposizione
command-direction = Cambia direzione di lettura
command-fit = Cambia adattamento
command-rotate = Ruota la pagina
command-shift-pairs = Sposta l’accoppiamento di una pagina
command-crop = Taglia i margini
command-bookmark = Aggiungi o togli il segnalibro
command-favourite = Aggiungi o togli dalle pagine preferite
command-advance = Avanzamento automatico
command-immersive = Mostra o nascondi le barre
command-reader-options = Opzioni di lettura
command-upscale = Mostra originale o migliorata
command-compare = Confronta con l’originale
command-guided = Lettura per vignette
command-translate = Traduci la pagina
command-copy-page = Copia la pagina
command-save-page = Salva la pagina come immagine
command-mark-read = Segna il capitolo come letto
command-diagnostics = Mostra o nascondi i dati tecnici
command-reader-next = Avanti nella lettura
command-reader-previous = Indietro nella lettura
command-reader-forward = Avanti di una schermata
command-reader-backward = Indietro di una schermata
command-reader-left = A sinistra
command-reader-right = A destra
command-reader-up = In su
command-reader-down = In giù
command-reader-first = Prima pagina
command-reader-last = Ultima pagina
command-reader-go = Vai alla pagina
command-reader-return = Torna dov’eri prima del salto
command-reader-return-forward = Ripeti il salto
command-reader-chapter-next = Capitolo successivo
command-reader-chapter-previous = Capitolo precedente
command-reader-advance = Avanzamento automatico
command-reader-advance-slower = Avanzamento più lento
command-reader-advance-faster = Avanzamento più veloce
command-reader-zoom-in = Aumenta lo zoom
command-reader-zoom-out = Riduci lo zoom
command-reader-zoom-reset = Zoom normale
command-reader-peek = Ingrandisci finché tieni premuto
command-reader-lens = Lente
command-reader-guided = Lettura per vignette
command-reader-single = Pagina singola
command-reader-vertical = Pagina singola, in verticale
command-reader-double = Doppia pagina
command-reader-strip = Striscia continua
command-reader-mode = Cambia disposizione
command-reader-direction = Cambia direzione di lettura
command-reader-fit = Cambia adattamento
command-reader-crop = Taglia i margini
command-reader-split = Dividi le tavole doppie
command-reader-shift-pairs = Sposta l’accoppiamento di una pagina
command-reader-immersive = Mostra o nascondi le barre
command-reader-present = Presentazione
command-reader-chapters = Elenco dei capitoli
command-reader-pages = Miniature delle pagine
command-reader-upscale = Mostra originale o migliorata
command-reader-compare = Confronta con l’originale
command-reader-compare-side = Originale e migliorata affiancate
command-reader-compare-pages = Affianca due pagine
command-reader-text = Mostra il testo della pagina
command-reader-translate = Traduci la pagina
command-reader-bookmark = Aggiungi o togli il segnalibro
command-reader-favourite = Aggiungi o togli dalle pagine preferite
command-reader-note = Scrivi una nota sulla pagina
command-reader-copy = Copia la pagina
command-reader-save = Salva la pagina come immagine
command-reader-cover = Usa la pagina come copertina
command-reader-folder = Mostra il capitolo nella cartella
command-reader-download = Scarica il capitolo
command-reader-mark-read = Segna il capitolo come letto
command-reader-window = Apri in un’altra finestra
command-reader-title = Vai alla scheda del titolo
command-reader-retry = Ricarica le pagine non riuscite
command-reader-restart = Ricomincia il capitolo

## Keyboard help

shortcuts-title = Scorciatoie da tastiera
shortcuts-general = Generali
shortcuts-reader = Lettura
shortcuts-hint = Premi un tasto per sostituirlo
shortcuts-press = Premi i nuovi tasti
shortcuts-none = Nessun tasto
shortcuts-add = Aggiungi tasti
shortcuts-in-use = Già usati per “{ $command }”
shortcuts-reset = Ripristina i tasti predefiniti
shortcuts-reset-all = Ripristina tutte le scorciatoie
key-ctrl = Ctrl
key-shift = Maiusc
key-alt = Alt
key-space = Spazio
key-enter = Invio
key-escape = Esc
key-backspace = Backspace
key-delete = Canc
key-insert = Ins
key-tab = Tab
key-home = Inizio
key-end = Fine
key-pageup = Pag su
key-pagedown = Pag giù
key-left = Freccia sinistra
key-right = Freccia destra
key-up = Freccia su
key-down = Freccia giù
key-browserback = Tasto indietro
key-browserforward = Tasto avanti
shortcuts-remove = Togli questi tasti
shortcuts-take = Usali qui
shortcuts-shared = Durante la lettura { $keys } fa “{ $command }”
shortcuts-filter = Cerca un comando o un tasto
shortcuts-print = Versione da stampare
shortcuts-reset-body = I tasti che hai scelto tornano quelli iniziali.

## Home

home-section-continue = Continua a leggere
home-section-releases = Nuovi capitoli
home-section-added = Aggiunti di recente
home-section-favourites = Preferiti
home-section-collections = Raccolte
home-section-suggestions = Suggerimenti
home-section-statistics = Questa settimana
home-edit = Modifica la pagina iniziale
home-edit-hint = Scegli cosa mostrare e in quale ordine
home-see-all = Vedi tutti
home-page-left = Pagina { $page } di { $pages }
home-because = Perché leggi { $title }
home-streak = { $count ->
    [one] 1 giorno di lettura
   *[other] { NUMBER($count) } giorni di lettura di fila
}
home-hide = Nascondi dalla pagina iniziale
home-new-count = { NUMBER($count) } nuovi capitoli, { $when }

## Library

library-search = Cerca nella libreria
library-shown = { $shown } di { $total }
library-update = Cerca nuovi capitoli
library-updating = Controllo { $done } di { $total }
library-updated = { $count ->
    [0] Nessun nuovo capitolo
    [one] 1 nuovo capitolo
   *[other] { NUMBER($count) } nuovi capitoli
}
library-update-failed = { $count ->
    [one] 1 titolo non aggiornato
   *[other] { NUMBER($count) } titoli non aggiornati
}
library-scanning = Lettura delle cartelle, { $done } di { $total }
library-add = Aggiungi alla libreria
library-in = In libreria
library-remove = Togli dalla libreria
library-folders = Cartelle della libreria
library-folders-hint = I fumetti in queste cartelle compaiono nella libreria. I file restano dove sono.
library-folder-add = Aggiungi cartella
library-folder-remove = Smetti di seguire la cartella
library-folder-scan = Controlla adesso
library-folder-missing = Cartella non raggiungibile
library-duplicates = Doppioni
library-duplicates-hint = Titoli che sembrano la stessa opera
library-duplicates-none = Nessun doppione trovato
library-duplicates-merge = Unisci
library-duplicates-ignore = Non sono la stessa opera
imported-titles = { $count ->
    [0] Nessun titolo importato
    [one] 1 titolo importato
   *[other] { NUMBER($count) } titoli importati
}
view-grid = Griglia
view-list = Elenco
view-compact = Compatta
view-detailed = Dettagliata
filter-all = Tutti
filter-unread = Da leggere
filter-reading = In lettura
filter-completed = Completati
filter-saved = Scaricati
filter-bookmarked = Con segnalibri
filter-favourites = Preferiti
filter-local = Dal computer
filter-clear = Togli i filtri
filter-active = { $count ->
    [one] 1 filtro attivo
   *[other] { NUMBER($count) } filtri attivi
}
filter-save-as-collection = Salva come raccolta
sort-title = Titolo
sort-last-read = Ultima lettura
sort-unread = Da leggere
sort-chapters = Numero di capitoli
sort-author = Autore
sort-added = Data di aggiunta
sort-updated = Ultimo capitolo
sort-rating = Voto
sort-year = Anno
sort-progress = Avanzamento
sort-source = Fonte
sort-artist = Disegnatore
sort-publication = Stato di pubblicazione
sort-random = Casuale
sort-manual = Ordine a mano
group-none = Nessun gruppo
group-category = Categoria
group-state = Stato di lettura
group-source = Fonte
group-author = Autore
group-genre = Genere
group-language = Lingua
group-publication = Pubblicazione
group-year = Anno
group-tag = Etichetta
group-work = Opera
group-rest = Senza gruppo
state-unset = Senza stato
state-planned = Da iniziare
state-reading = In lettura
state-completed = Completato
state-paused = In pausa
state-dropped = Abbandonato
publication-unknown = Stato sconosciuto
publication-ongoing = In corso
publication-completed = Conclusa
publication-licensed = Su licenza
publication-finished = Pubblicazione terminata
publication-cancelled = Interrotta
publication-hiatus = Sospesa
kind-unknown = Tipo sconosciuto
kind-manga = Manga
kind-manhwa = Manhwa
kind-manhua = Manhua
kind-comic = Fumetto
kind-artbook = Libro illustrato
kind-novel = Romanzo
library-random = Apri un titolo a caso
library-shuffle = Mescola di nuovo
library-look = Aspetto della libreria
library-on-covers = Sulle copertine
library-drop-here = Lascia qui i titoli per aggiungerli
library-duplicates-explain = Tieni un’edizione sola oppure collegale: restano tutte in libreria e ognuna rimanda alle altre.
duplicate-same-title = Stesso titolo
duplicate-same-alias = Uno è un altro nome dell’altro
duplicate-similar-title = Titolo simile, stesso autore
duplicate-join = Collega le edizioni
duplicate-keep = Tieni solo questo
imported-books = { $count ->
    [0] Nessun fumetto nuovo nella cartella
    [one] 1 fumetto aggiunto
   *[other] { NUMBER($count) } fumetti aggiunti
}
imported-books-failed = { $count ->
    [one] 1 file non si può leggere
   *[other] { NUMBER($count) } file non si possono leggere
}
filter-pinned = Fissati in alto
filter-bookmarked-short = Segnalibri
filter-search = Cerca un filtro
filter-without = Escluso: { $name }
filter-remove = Togli il filtro { $name }
filter-every = Tutti insieme
filter-more = Altri { NUMBER($count) }
filter-rating-from = Da { $stars } stelle
filter-year-from = Dal { $year }
filter-year-to = Al { $year }
group-by = Per { $name }
group-select = Seleziona il gruppo
groups-fold = Chiudi tutti i gruppi
groups-unfold = Apri tutti i gruppi
stars-count = { $count ->
    [one] 1 stella
   *[other] { $count } stelle
}
sources-local-short = Computer
duplicate-read = Letti
filter-ignore = Ignora
filter-include = Includi
filter-exclude = Escludi
filter-set-save = Salva questi filtri
filter-set-text = Li ritroverai in cima ai filtri di questa fonte. Un nome già usato sostituisce i filtri salvati con quel nome.
filter-set-lost = { $count ->
    [one] 1 filtro salvato non esiste più in questa fonte
   *[other] { NUMBER($count) } filtri salvati non esistono più in questa fonte
}

## Title page

title-read = Leggi
title-resume = Riprendi
title-resume-at = Riprendi da { $chapter }
title-read-again = Rileggi
title-synopsis = Trama
title-no-synopsis = Nessuna trama
title-genres = Generi
title-authors = Autori
title-year = Anno
title-publisher = Editore
title-aliases = Altri titoli
title-kind = Tipo
title-state = Stato di lettura
title-publication = Pubblicazione
title-notes = Note
title-notes-hint = Scrivi un appunto su questo titolo
title-time = Tempo di lettura
title-added = Aggiunto { $date }
title-last-read = Letto { $date }
title-checked = Controllato { $date }
title-favourite = Preferito
title-pin = Fissa in alto
title-unpin = Non fissare più
title-edit = Modifica i dati
title-edit-hint = Le modifiche restano sul computer e valgono anche dopo un aggiornamento
title-edit-reset = Torna ai dati della fonte
title-cover-change = Cambia copertina
title-cover-reset = Copertina originale
title-cover-save = Salva copertina
title-editions = Altre fonti
title-editions-hint = La stessa opera in altre fonti
title-editions-find = Cerca in altre fonti
title-link = Collega come stessa opera
title-unlink = Scollega
title-migrate = Passa a un’altra fonte
title-migrate-here = Passa a questa fonte
title-migrate-keeps = Categorie, voto, note e capitoli letti passano alla nuova fonte
title-migrated = Titolo passato a { $source }
title-similar = Titoli simili
title-open-site = Apri nel sito
title-copy-link = Copia indirizzo
title-refresh = Aggiorna dati e capitoli
title-source-missing = La fonte di questo titolo non è installata
title-source-find = Installa la fonte
title-go-on = Continua
title-left = { $count ->
    [one] 1 da leggere
   *[other] { NUMBER($count) } da leggere
}
title-no-chapters = Senza capitoli
title-by-person = Titoli di { $name }
title-progress = A che punto sei
title-pace = Ritmo
title-pace-value = { $pages } pagine al minuto
title-time-left = Tempo per finire
title-about = circa { $time }
title-first-read = Prima lettura
title-next-release = Prossimo capitolo
title-refreshed = Dati aggiornati
title-genres-hint = Generi separati da virgole
title-aliases-hint = Un titolo per riga
title-edit-many = { $count ->
    [one] Modifica 1 titolo
   *[other] Modifica { NUMBER($count) } titoli
}
title-edit-various = Valori diversi
title-edit-reset-field = Torna al dato della fonte
title-edit-returned = Tornerà al dato della fonte
title-cover-file = Da un file
title-cover-paste = Dagli appunti
title-cover-page = Da una pagina
title-cover-use = Usa come copertina
title-cover-no-pages = Scarica o apri un capitolo per scegliere una delle sue pagine
title-migrate-do = Passa a questa fonte
migrate-none = Nessun’altra fonte ha ancora questo titolo. Cercalo nelle altre fonti e collegalo.
migrate-comparing = Confronto dei capitoli
migrate-matched = { $count ->
    [0] Nessun capitolo corrisponde
    [one] 1 capitolo corrisponde
   *[other] { NUMBER($count) } capitoli corrispondono
}
migrate-left = { $count ->
    [one] 1 capitolo letto non c’è nell’altra fonte
   *[other] { NUMBER($count) } capitoli letti non ci sono nell’altra fonte
}
title-prefer = Usa come fonte preferita
title-prefer-this = Preferisci questa
title-preferred = Fonte preferita
title-open = Apri la pagina del titolo
title-synopsis-more = Mostra tutta la trama

## Chapters

chapter-search = Cerca un capitolo
chapter-number = Capitolo { $number }
chapter-volume-number = Volume { $volume }, capitolo { $number }
chapter-volume = Volume { $volume }
chapter-page-of = Pagina { $page } di { $pages }
chapter-unread = Da leggere
chapter-read = Letto
chapter-saved = Scaricato
chapter-new = Nuovo
chapter-group = Gruppo
chapter-all-groups = Tutti i gruppi
chapter-hide-groups = Nascondi gruppi di traduzione
chapter-newest-first = Prima i più recenti
chapter-oldest-first = Prima i più vecchi
chapter-mark-read = Segna come letto
chapter-mark-unread = Segna come da leggere
chapter-mark-earlier = Segna come letti i precedenti
chapter-mark-all = Segna tutti come letti
chapter-bookmark = Aggiungi segnalibro
chapter-unbookmark = Togli segnalibro
chapter-download = Scarica
chapter-download-next = { $count ->
    [one] Scarica il prossimo
   *[other] Scarica i prossimi { NUMBER($count) }
}
chapter-download-unread = Scarica i non letti
chapter-download-all = Scarica tutti
chapter-download-delete = Elimina i file scaricati
chapter-export = Esporta come CBZ
chapter-missing = { $count ->
    [one] Manca 1 capitolo
   *[other] Mancano { NUMBER($count) } capitoli
}
chapter-duplicate = Versioni dello stesso capitolo
chapter-from-start = Apri dall’inizio
chapter-go-current = Vai al capitolo a cui sei
chapter-mark-all-unread = Segna tutti come da leggere
chapter-mark-volume = Segna il volume come letto
chapter-no-volume = Fuori dai volumi
chapter-download-missing = Scarica quelli che mancano
chapter-download-volume = Scarica un volume
chapter-download-range = Scarica dal… al…
range-from = Dal capitolo
range-to = Al capitolo
page-not-available = Pagina non disponibile

## Collections, categories and tags

collection-new = Nuova raccolta
collection-new-smart = Nuova raccolta automatica
collection-smart = Raccolta automatica
collection-smart-hint = Si riempie da sola con i titoli che rispettano le regole
collection-name = Nome della raccolta
collection-add-to = Aggiungi a una raccolta
collection-remove-from = Togli dalla raccolta
collection-edit-rules = Modifica le regole
collection-matches = { $count ->
    [0] Nessun titolo corrisponde
    [one] 1 titolo corrisponde
   *[other] { NUMBER($count) } titoli corrispondono
}
category-new = Nuova categoria
category-name = Nome della categoria
category-none = Senza categoria
category-assign = Scegli le categorie
category-manage = Gestisci categorie
tag-new = Nuova etichetta
tag-name = Nome dell’etichetta
tag-color = Colore
tag-assign = Scegli le etichette
tag-manage = Gestisci etichette
rules-title = Regole
rules-all = Rispetta tutte le regole
rules-any = Rispetta almeno una regola
rules-not = Escludi
rules-add = Aggiungi regola
rules-add-group = Aggiungi gruppo di regole
rules-remove = Togli regola
rules-value = Valore
rule-field-title = Titolo
rule-field-author = Autore
rule-field-artist = Disegnatore
rule-field-genre = Genere
rule-field-tag = Etichetta
rule-field-category = Categoria
rule-field-collection = Raccolta
rule-field-language = Lingua
rule-field-source = Fonte
rule-field-scanlator = Gruppo
rule-field-notes = Note
rule-field-state = Stato di lettura
rule-field-publication = Stato di pubblicazione
rule-field-kind = Tipo
rule-field-rating = Voto
rule-field-year = Anno
rule-field-chapters = Capitoli
rule-field-unread = Capitoli da leggere
rule-field-saved = Capitoli scaricati
rule-field-bookmarks = Segnalibri
rule-field-progress = Percentuale letta
rule-field-added-days = Giorni dall’aggiunta
rule-field-read-days = Giorni dall’ultima lettura
rule-field-updated-days = Giorni dall’ultimo capitolo
rule-field-favorite = Preferito
rule-field-pinned = Fissato in alto
rule-field-local = Dal computer
rule-field-tracked = Collegato a un servizio
rule-op-is = è
rule-op-is-not = non è
rule-op-contains = contiene
rule-op-at-least = è almeno
rule-op-at-most = è al massimo
rule-op-empty = è vuoto
rule-op-not-empty = non è vuoto
assign-create = Crea “{ $name }”
assign-more = Scegli o crea
assign-none = Scrivi un nome per creare il primo gruppo
collection-edit = Modifica raccolta
collection-delete = Elimina raccolta
category-explain = Le categorie dividono la libreria in sezioni. Un titolo può stare in più di una. Trascinale per cambiarne l’ordine.
category-open = Mostra i titoli
tag-explain = Le etichette sono appunti brevi sui titoli: un umore, un regalo, una serie da rileggere.
rules-categories = Categorie
rules-tags = Etichette
rules-all-short = Tutte
rules-any-short = Almeno una
rules-none-short = Nessuna
rules-field = Dato
rules-op = Confronto
rules-days = giorni
rules-empty = Nessuna regola in questo gruppo
rules-start = Completa una regola per vedere i titoli

## Updates, history and bookmarks

updates-search = Cerca nelle novità
updates-mark-all = Segna tutto come visto
updates-last = Ultimo controllo { $date }
updates-next = Prossimo controllo { $date }
updates-errors = Titoli con problemi
history-search = Cerca nella cronologia
history-today = Oggi
history-yesterday = Ieri
history-remove = Togli dalla cronologia
history-clear = Cancella la cronologia
history-clear-day = Cancella questo giorno
history-paused = L’incognito è attivo e la cronologia non si aggiorna
marks-search = Cerca nei segnalibri
marks-note = Nota
marks-note-hint = Aggiungi una nota a questa pagina
mark-bookmark = Segnalibro
mark-favourite = Pagina preferita
marks-bookmarks = Segnalibri
marks-favourites = Pagine preferite
marks-remove = Togli
marks-save-image = Salva immagine
updates-skipped = Fonte non disponibile o sospesa dopo troppi errori
mark-place = { $chapter }, pagina { $page }
mark-go-title = Vai al titolo
marks-note-edit = Scrivi una nota
marks-export = Esporta come immagini
marks-exported = { $count ->
    [one] 1 immagine esportata
   *[other] { NUMBER($count) } immagini esportate
}
history-removed = { $count ->
    [0] Niente da togliere
    [one] 1 voce tolta dalla cronologia
   *[other] { NUMBER($count) } voci tolte dalla cronologia
}
history-page = Pagina { $page }
history-remove-title = Togli tutto il titolo dalla cronologia
history-clear-hour = Ultima ora
history-clear-today = Oggi
history-clear-week = Ultimi 7 giorni
history-clear-all = Tutta la cronologia
history-search-none = Nessuna lettura con queste parole
feed-show-chapters = Mostra i capitoli
feed-span = { $first } – { $last }
press-to-turn-off-short = Disattiva
updates-problems = { $count ->
    [one] 1 titolo con problemi
   *[other] { NUMBER($count) } titoli con problemi
}
updates-problems-explain = { $count ->
    [one] Restano i capitoli già trovati. Il titolo viene ricontrollato al prossimo aggiornamento.
   *[other] Restano i capitoli già trovati. I titoli vengono ricontrollati al prossimo aggiornamento.
}
updates-never = Nessun controllo finora
updates-by-hand = I controlli partono solo quando lo chiedi
updates-starting = Controllo in partenza
updates-scope-library = Tutta la libreria
updates-only-unseen = Da vedere
updates-mark-seen = Segna come visto
updates-mark-day = Segna il giorno come visto
updates-view-list = Elenco
updates-view-calendar = Calendario
updates-all-seen = Hai visto tutto
updates-all-seen-hint = I nuovi capitoli compaiono qui appena vengono trovati
updates-show-all = Mostra anche quelli visti
updates-search-none = Nessuna novità con queste parole
calendar-month = Mese
calendar-week = Settimana
calendar-out = Uscito
calendar-expected = Previsto
calendar-nothing = Nessuna uscita
calendar-guess = Previsto, di solito ogni { $days } giorni. Affidabilità { $sure }.
calendar-day-count = { $out } usciti, { $expected } previsti
calendar-more = Mostra gli altri { NUMBER($count) }

## Search, discover and sources

search-title = Titolo da cercare
search-everywhere = Cerca in tutte le fonti
search-running = Ricerca in { $done } fonti su { $total }
search-recent = Ricerche recenti
search-recent-clear = Cancella le ricerche recenti
search-only-pinned = Solo fonti preferite
search-hide-empty = Nascondi fonti senza risultati
search-source-failed = { $source } non ha risposto
search-in-source = Cerca in { $source }
discover-trending = Di tendenza
discover-popular = Più letti
discover-top = Più votati
discover-season = Di questa stagione
discover-for-you = Per te
discover-find-source = Trova nelle fonti
discover-hint = Titoli da AniList. Scegline uno per cercarlo nelle tue fonti.
sources-search = Filtra le fonti
sources-all-languages = Tutte le lingue
sources-popular = Più letti
sources-latest = Aggiornati di recente
sources-browse = Sfoglia
sources-filters = Filtri della fonte
sources-preferences = Preferenze della fonte
sources-no-preferences = Questa fonte non ha preferenze
sources-no-filters = Questa fonte non ha filtri
sources-favourite = Aggiungi alle fonti preferite
sources-unfavourite = Togli dalle fonti preferite
sources-enable = Attiva la fonte
sources-disable = Disattiva la fonte
sources-verify = Completa la verifica del sito
sources-verify-done = Verifica completata. Riprova.
sources-health-good = Funziona
sources-health-slow = Risponde lentamente
sources-health-bad = Non risponde
sources-health-unknown = Mai usata
sources-latency = Risponde in { $time } ms
sources-last-error = Ultimo errore { $date }
sources-clear-cookies = Cancella i cookie della fonte
sources-local = Dal computer
sources-load-more = Carica altri
sources-favourites = Preferite
sources-others = Tutte le altre
sources-trouble = Con problemi
sources-off = Spenta
sources-none-found = Nessuna fonte con questi filtri
sources-answers-in = risponde in { $time }
sources-last-success = ultima risposta { $date }
sources-health-shaky = Ora non risponde
sources-diagnose = Stato e diagnosi
sources-to-extension = Vai all’estensione
source-popular = Popolari
source-latest = Recenti
source-loading-more = Altri titoli in arrivo
source-end = { $count ->
    [one] 1 titolo, l’elenco finisce qui
   *[other] { NUMBER($count) } titoli, l’elenco finisce qui
}
source-search-clear = Torna ai popolari
source-select-many = Seleziona più titoli
source-add-to-category = Aggiungi e scegli la categoria
source-starting = Avvio dell’estensione. La prima volta richiede un paio di secondi.
source-wait-title = Il sito chiede una pausa
source-broken-title = L’estensione non riesce a leggere il sito
source-check-text = Vuole sapere se dall’altra parte c’è una persona. Apri il sito, completa la verifica e torna qui.
preferences-of = Preferenze di { $source }
preferences-saved = Preferenze salvate
preference-saved = Salvato. Scrivi per cambiarlo.
preference-cleared = Verrà cancellato quando salvi
preference-forget = Cancella il valore salvato
web-check-text = { $source } chiede una verifica che può superare solo una persona. Si apre una finestra con il sito. Completa la verifica, poi chiudi la finestra.
web-check-private = La finestra è privata e la usi solo tu. Alla chiusura ti chiede se dare all’estensione i cookie di questo sito, che servono a riconoscerti.
web-check-open = Finestra aperta. Chiudila quando hai finito.
web-check-start = Apri il sito
web-window-title = Completa la verifica e chiudi la finestra
web-window-question = Dare a { $source } i cookie di questo sito?
diagnosis-success = Ultima risposta
diagnosis-failure = Ultimo errore
diagnosis-answers = Richieste riuscite
diagnosis-answers-value = { $done } su { $total } ({ $share })
diagnosis-version-value = { $version }, interfaccia { $library }
diagnosis-compatibility = Compatibilità
diagnosis-fits = Compatibile con questa versione di Sumiya
diagnosis-process = Processo
diagnosis-isolation = Isolamento
diagnosis-test = Prova
diagnosis-run = Prova adesso
probe-start = Avvio dell’estensione
probe-list = Elenco dei titoli
probe-details = Scheda di un titolo
probe-cover = Copertina
probe-failed = Non riuscito
process-none = Non attivo. Parte alla prima richiesta.
process-starting = In avvio
process-busy = Al lavoro
process-idle = In attesa
process-crashed = Terminato in modo imprevisto. Riparte alla prossima richiesta.
online-needs-component = Per usare le fonti manca il componente che esegue le estensioni
online-component-title = Manca il componente per le fonti
online-component-text = Le estensioni sono programmi Java. Sumiya li esegue in un processo separato e isolato, con un componente che si installa una volta sola.
online-installing-title = Installazione del componente
online-preparing = Preparazione
online-install = Installa il componente
online-offline-mode = La modalità offline è attiva. Sumiya non fa richieste in rete.
online-offline-text = Hai attivato la modalità offline, quindi Sumiya non fa richieste in rete. I capitoli scaricati si leggono lo stesso.
online-go-online = Torna online
online-no-network = Il computer non è connesso a Internet
online-no-network-text = Il computer non è connesso a Internet. I capitoli scaricati si leggono lo stesso.
search-of = Ricerca: { $text }
search-intro = { $count ->
    [one] Scrivi un titolo. La libreria risponde mentre scrivi, Invio cerca anche nella tua fonte.
   *[other] Scrivi un titolo. La libreria risponde mentre scrivi, Invio cerca anche nelle tue { NUMBER($count) } fonti.
}
search-intro-library = Scrivi un titolo, un autore o una frase letta in una pagina. Per ora risponde solo la libreria.
search-not-remembered = Le ricerche non vengono ricordate, come hai scelto nella privacy.
search-forget-one = Dimentica questa ricerca
search-suggestions = Suggerimenti
search-ask-sources = { $count ->
    [one] Cerca “{ $text }” anche nella tua fonte
   *[other] Cerca “{ $text }” anche nelle tue { NUMBER($count) } fonti
}
search-not-in-library = In libreria non c’è niente di simile
search-finished = { $count ->
    [one] La fonte ha risposto
   *[other] { NUMBER($count) } fonti consultate
}
search-failed-count = { $count ->
    [one] 1 non riuscita
   *[other] { NUMBER($count) } non riuscite
}
search-slow-count = { $count ->
    [one] 1 lenta
   *[other] { NUMBER($count) } lente
}
search-waiting = In attesa del suo turno
search-asking = In attesa della risposta
search-slow = Ci mette più del solito
search-stopped = Fermata prima della risposta
search-sources-title = Risposte delle fonti
search-preview = Anteprima
search-all-sources = Tutte le fonti
search-sort-relevance = Più pertinenti
search-sort-sources = Più fonti
search-works = Opere
search-pages = Testo nelle pagine
search-none-kept = Nessuna di queste opere è in libreria
search-widen = Cerca in tutte le fonti e lingue
search-open-page = Apri la scheda
search-add-edition = Aggiungi anche da questa fonte
search-read-from = Leggi da
search-all-chapters = Tutti i { NUMBER($count) } capitoli
found-as-name = Conosciuta anche come “{ $name }”
found-as-person = Opera di { $name }
found-as-genre = Genere { $name }
found-as-alike = Titolo simile a quello che hai scritto
found-as-notes = Trovata nelle tue note
found-as-description = Trovata nella trama
edition-color = A colori
edition-official = Ufficiale
edition-omnibus = Omnibus
edition-novel = Romanzo
edition-anthology = Antologia
edition-doujin = Doujinshi
edition-pilot = Pilota
discover-in-sources = Popolari nelle tue fonti
discover-in-library = Già in libreria, ancora da iniziare
discover-because = Chi legge { $title } legge anche
discover-related = Vicini alle tue letture
discover-new = Appena iniziate
discover-completed = Concluse, da leggere d’un fiato
discover-by-genre = Per genere
discover-by-author = Degli autori che leggi
discover-nothing = Le fonti di questa pagina non hanno niente da mostrare qui
discover-missing = Senza risposta: { $sources }
discover-from = { $count ->
    [one] Da 1 fonte
   *[other] Da { NUMBER($count) } fonti
}
discover-score = { $score }/100
discover-catalogue-title = Vuoi vedere anche le classifiche pubbliche?
discover-catalogue-text = AniList è un catalogo gratuito con tendenze, voti e consigli basati su ciò che leggi. Riceve i titoli delle ultime letture, senza sapere chi sei. Non serve un account.
discover-catalogue-now = Mostra per questa volta
discover-catalogue-always = Mostra sempre
discover-other-names = Le fonti potrebbero conoscerla con un altro nome
discover-relations = Opere collegate
discover-open-page = Pagina su AniList
relation-prequel = Antefatto
relation-sequel = Seguito
relation-parent = Opera principale
relation-side-story = Storia parallela
relation-spin-off = Spin-off
relation-alternative = Altra versione
relation-adaptation = Adattamento
relation-source = Opera originale
relation-compilation = Raccolta
relation-other = Collegata
search-more-sources = { $count ->
    [one] 1 altra fonte
   *[other] Altre { NUMBER($count) } fonti
}

## Extensions

extensions-search = Filtra per nome o lingua
extensions-installed = Installate
extensions-available = Disponibili
extensions-updates = { $count ->
    [one] 1 aggiornamento
   *[other] { NUMBER($count) } aggiornamenti
}
extensions-update-all = Aggiorna tutte
extensions-installing = Installazione
extensions-mixed = Può contenere materiale per adulti
extensions-obsolete = Non è più nel repository
extensions-previous = Torna alla versione precedente
extensions-unsupported = Richiede una versione più recente di Sumiya
extensions-signature = Impronta del certificato
extensions-from = Da { $repository }
repository-title = Repository
repository-add = Aggiungi repository
repository-address = Indirizzo dell’indice
repository-address-hint = Incolla l’indirizzo che termina con index.pb o index.min.json
repository-refresh = Aggiorna l’elenco
repository-refreshed = Aggiornato { $date }
repository-count = { $count ->
    [one] 1 estensione
   *[other] { NUMBER($count) } estensioni
}
repository-trust = Ti fidi di questo editore?
repository-trust-body = Le estensioni eseguono codice sul computer. Confronta l’impronta con quella pubblicata dall’editore.
repository-key-changed = Il certificato del repository è cambiato. Per sicurezza le installazioni sono bloccate.
extensions-browse = Vedi le estensioni disponibili
extensions-none = Nessuna estensione installata
extensions-none-hint = Ogni estensione aggiunge una o più fonti da cui leggere
extensions-installed-one = Installata
extensions-not-installed = Da installare
extensions-hide-adult = Nascondi per adulti
extensions-waiting = { $count ->
    [one] 1 estensione ha una versione nuova
   *[other] { NUMBER($count) } estensioni hanno una versione nuova
}
extensions-automatic = Aggiorna le estensioni da sole
extensions-automatic-hint = Solo dai repository che hai autorizzato, e mai quelle che tieni a una versione
extension-off = Spenta
extension-pinned-at = ferma alla { $version }
extension-too-new = Non compatibile
extension-update-to = Aggiorna alla { $version }
extension-downloading = Download
extension-verifying = Controllo della firma
extension-loading = Primo avvio
extension-adult = Contiene materiale per adulti
extension-install-text = Prima di usarla Sumiya controlla che sia firmata dal suo repository. Poi la esegue in un processo isolato.
extension-package = Pacchetto
extension-interface = Interfaccia
extension-origin = Provenienza e firma
extension-signed-by = Viene da { $repository } ed è firmata con questo certificato, lo stesso che hai autorizzato. Sumiya rifiuta ogni versione firmata da altri.
extension-obsolete-text = Il repository non la offre più. Funziona finché il sito non cambia, ma non riceverà aggiornamenti.
extension-enabled = Attiva
extension-enabled-hint = Da spenta le sue fonti spariscono dagli elenchi. Titoli e impostazioni restano.
extension-pinned = Tieni questa versione
extension-pinned-hint = Non viene aggiornata, nemmeno in automatico
extension-pinned-hint-manual = Non compare tra le estensioni da aggiornare
extension-permissions = Cosa può fare
extension-this-computer = Può raggiungere questo computer
extension-this-computer-hint = Serve solo per un server di fumetti che gira qui
extension-this-computer-title = Allentare l’isolamento?
extension-this-computer-text = Potrà collegarsi ai programmi in ascolto su questo computer. Windows in questo caso le lascia anche leggere i tuoi file, senza poterli modificare. Attivalo solo se usi un tuo server.
extension-this-computer-text-linux = Potrà collegarsi ai programmi in ascolto su questo computer. In questo caso può anche leggere i tuoi file, senza poterli modificare. Attivalo solo se usi un tuo server.
extension-this-computer-yes = Consenti
isolation-container = Gira in un contenitore di Windows. Non vede i tuoi file, gli altri programmi né questo computer in rete, e può scrivere solo nella propria cartella.
isolation-container-linux = È chiusa in un recinto del kernel Linux. Non vede i tuoi file, gli altri programmi né questo computer in rete, e può scrivere solo nella propria cartella.
isolation-low = Gira con diritti ridotti. Non può modificare i tuoi file, però può leggerli.
isolation-job = Su questo computer Windows non permette di isolarla del tutto. Ha memoria limitata e non può avviare altri programmi, ma può leggere e scrivere i tuoi file.
isolation-job-linux = Su questo computer il kernel non permette di isolarla del tutto. Ha memoria limitata e non può avviare altri programmi, ma può leggere e scrivere i tuoi file.
isolation-network = Può collegarsi a Internet e alla rete di casa, perché le serve per leggere il sito.
extension-previous-title = Versione precedente
extension-previous-text = La { $version } è ancora sul computer. Torna indietro se quella nuova dà problemi.
extension-go-back = Torna alla { $version }
extension-go-back-title = Riportare “{ $name }” alla { $version }?
extension-go-back-text = Titoli, letture e impostazioni restano. Gli aggiornamenti automatici salteranno la versione attuale e aspetteranno la prossima.
extension-go-back-yes = Torna indietro
extension-went-back = “{ $name }” è tornata alla { $version }
extension-space = Spazio
extension-space-value = { $code } di codice, { $data } di impostazioni e cache
extension-installed-on = Installata il
extension-remove-text = I titoli restano in libreria, con i capitoli scaricati e le letture. Se la installi di nuovo si ricollegano da soli.
extension-remove-what = Cosa eliminare
extension-remove-keep = Solo l’estensione
extension-remove-keep-text = Impostazioni e accessi ai siti restano per la prossima volta. Libera { $size }.
extension-remove-all = Anche impostazioni, cookie e cache
extension-remove-all-text = Come se non l’avessi mai installata. Libera { $size }.
extension-removed = “{ $name }” è stata disinstallata
repository-hint = Un repository è un elenco di estensioni curato da qualcuno. Sumiya non ne include nessuno. Scegli tu di chi fidarti.
repository-add-text = Incolla l’indirizzo dell’indice, di solito finisce con index.pb. Prima di aggiungerlo vedrai chi lo firma.
repository-offers = Offre
repository-offers-value = { NUMBER($extensions) } estensioni, { NUMBER($sources) } fonti
repository-site = Sito
repository-trust-text = Le sue estensioni sono programmi che gireranno su questo computer, isolati. Confronta l’impronta con quella che l’editore pubblica sul proprio sito.
repository-trust-more = Da qui in poi Sumiya accetta solo estensioni firmate con questo certificato. Se cambia, si ferma e te lo dice.
repository-trust-yes = Autorizza
repository-known = Repository già presente
repository-known-text = { $name } è già tra i tuoi repository.
repository-added = { $name } aggiunto. Scegli le estensioni da installare.
repository-all = Tutti i repository
repository-copy = Copia l’indirizzo
repository-installed = { $count ->
    [one] 1 installata
   *[other] { NUMBER($count) } installate
}
repository-now = { $name } offre { NUMBER($count) } estensioni
repository-up-to-date = Elenchi delle estensioni aggiornati
repository-remove-unused = Nessuna estensione installata viene da qui. Potrai aggiungerlo di nuovo quando vuoi.
repository-remove-used = { $count ->
    [one] Con il repository si disinstalla anche l’estensione che viene da lì, perché non potrebbe più aggiornarsi:
   *[other] Con il repository si disinstallano anche le { NUMBER($count) } estensioni che vengono da lì, perché non potrebbero più aggiornarsi:
}
repository-remove-stay = Titoli, capitoli scaricati, letture e impostazioni delle estensioni restano.
repository-remove-both = Rimuovi e disinstalla
repository-removed = { $name } rimosso
start-title = Leggere online, in tre passi
start-text = Sumiya non offre fumetti propri. Li legge dai siti, tramite estensioni scritte da altri e scelte da te.
start-component = Installa il componente per le fonti
start-component-text = Esegue le estensioni in un processo isolato. Occupa { $size } e si installa una volta sola.
start-repository = Aggiungi un repository
start-repository-text = È un elenco di estensioni pubblicato da qualcuno. Ti serve il suo indirizzo, e ne vedrai la firma prima di accettarlo.
start-extension = Installa un’estensione
start-extension-text = Ognuna aggiunge un sito, spesso in più lingue.
start-extension-go = Scegli le estensioni
extension-partly-adult = In parte 18+

## Downloads

downloads-active = In corso
downloads-waiting = In attesa
downloads-finished = Completati
downloads-failed = Non riusciti
downloads-pause-all = Metti tutto in pausa
downloads-resume-all = Riprendi tutto
downloads-retry-all = Riprova i non riusciti
downloads-clear = Togli i completati dall’elenco
downloads-clear-hint = I capitoli scaricati restano sul computer
downloads-first = Scarica per primo
downloads-last = Scarica per ultimo
downloads-cancel = Togli dalla coda
downloads-progress = { $done } pagine su { $total }
downloads-speed = { $speed }, ancora { $time }
downloads-retry-at = Nuovo tentativo { $date }
downloads-retry-in = Nuovo tentativo tra { $time }
downloads-attempts = { $count ->
    [one] 1 tentativo
   *[other] { NUMBER($count) } tentativi
}
downloads-enhance = Migliora le pagine durante il download
downloads-space = Spazio usato { $used }, liberi { $free }
downloads-queued = { $count ->
    [0] Tutto già scaricato
    [one] 1 capitolo in coda
   *[other] { NUMBER($count) } capitoli in coda
}
downloads-check = Controlla i file scaricati
downloads-check-done = { $count ->
    [0] Tutti i file sono integri
    [one] 1 capitolo da scaricare di nuovo
   *[other] { NUMBER($count) } capitoli da scaricare di nuovo
}
downloads-outside-hours = In attesa dell’orario scelto
downloads-metered = In attesa di una rete senza limiti
downloads-battery = In attesa della corrente
download-queued = In coda
download-active = In corso
download-paused = In pausa
download-failed = Non riuscito
download-done = Completato
downloads-queue = Coda
downloads-space-view = Spazio
downloads-active-count = { $count ->
    [one] 1 in corso
   *[other] { NUMBER($count) } in corso
}
downloads-paused-count = { $count ->
    [one] 1 in pausa
   *[other] { NUMBER($count) } in pausa
}
downloads-rate = Velocità
downloads-left = Tempo rimasto
downloads-clear-one = Togli dall’elenco
downloads-offline = In attesa della rete
downloads-go-online = Torna online
downloads-go-anyway = Scarica comunque
downloads-make-room = Libera spazio
downloads-folder-profile = Usa la cartella del profilo
space-used = Spazio usato
space-free = Liberi sul disco
space-titles = Titoli
space-online = Letti online e tenuti
space-by-title = Per titolo
space-by-source = Per fonte
space-show-all = Mostra tutti i { NUMBER($count) } titoli
space-care = Manutenzione
space-verify-hint = Guarda ogni pagina e trova quelle mancanti o rovinate
space-verify-start = Controlla
space-verifying = Controllo dei file
space-repair = Scarica quello che manca
space-repairing = Riparazione dei capitoli
space-repaired = { $count ->
    [one] 1 capitolo riparato
   *[other] { NUMBER($count) } capitoli riparati
}
space-repair-failed = { $count ->
    [one] 1 capitolo resta incompleto.
   *[other] { NUMBER($count) } capitoli restano incompleti.
}
space-more = { $count ->
    [one] e un altro
   *[other] e altri { NUMBER($count) }
}
space-read = Capitoli già letti
space-read-none = Nessun capitolo letto da eliminare
space-read-kept = { $count ->
    [one] 1 resta perché ha un segnalibro
   *[other] { NUMBER($count) } restano perché hanno un segnalibro
}
space-online-title = Pagine lette online
space-online-note = { $size } tenuti per rileggere senza aspettare
space-export = Esporta come CBZ
space-export-hint = Copie leggibili da altri programmi. I capitoli restano anche in Sumiya.
space-exporting = Esportazione
space-moving = Spostamento dei capitoli
space-moved = { $count ->
    [0] Nessun capitolo da spostare
    [one] 1 capitolo spostato
   *[other] { NUMBER($count) } capitoli spostati
}
space-move-failed = { $count ->
    [one] 1 è rimasto dov’era.
   *[other] { NUMBER($count) } sono rimasti dov’erano.
}
export-title-of = Esporta “{ $title }”
export-where = Dove salvare i file
export-no-folder = Scegli una cartella
export-per-volume = Un file per volume
export-per-volume-hint = Altrimenti un file per capitolo
export-note = Solo i capitoli scaricati. I nomi seguono il modello scelto nelle impostazioni dei download e nessun file viene sostituito.
export-done = { $count ->
    [0] Nessun file da esportare
    [one] 1 file esportato
   *[other] { NUMBER($count) } file esportati
}
export-failed = { $count ->
    [one] 1 file non riuscito.
   *[other] { NUMBER($count) } file non riusciti.
}

## Reader

reader-page = Pagina { $page } di { $pages }
reader-page-go = Vai alla pagina
reader-chapters = Capitoli
reader-thumbnails = Miniature
reader-options = Opzioni di lettura
reader-layout = Disposizione
reader-image = Immagine
reader-behaviour = Comportamento
reader-end = Fine del capitolo
reader-end-last = Hai letto l’ultimo capitolo disponibile
reader-next = Prossimo: { $chapter }
reader-previous = Prima: { $chapter }
reader-first = Questo è il primo capitolo
reader-gap = { $count ->
    [one] Manca 1 capitolo prima del prossimo
   *[other] Mancano { NUMBER($count) } capitoli prima del prossimo
}
reader-page-failed = Pagina non caricata
reader-page-retry = Riprova la pagina
reader-fullscreen = Schermo intero
reader-fullscreen-exit = Esci da schermo intero
reader-advance = Avanzamento automatico
reader-advance-stop = Ferma l’avanzamento
reader-lens = Lente
reader-rotate = Ruota
reader-zoom = Zoom
reader-incognito = La lettura non viene ricordata
reader-bookmark-added = Segnalibro aggiunto a pagina { $page }
reader-bookmark-removed = Segnalibro tolto
reader-image-saved = Immagine salvata
reader-image-copied = Immagine copiata
reader-scope = Le modifiche valgono per
reader-scope-global = Tutti i titoli
reader-scope-source = Tutta la fonte
reader-scope-manga = Questo titolo
reader-scope-chapter = Questo capitolo
reader-scope-inherited = Come { $scope }
reader-scope-reset = Torna alle impostazioni generali
reader-preset = Adatta a
reader-left-to-right = Da sinistra a destra
reader-right-to-left = Da destra a sinistra
page-number = Pagina { $page }
bookmark-add = Aggiungi un segnalibro
bookmark-remove = Togli il segnalibro
favourite-add = Aggiungi alle pagine preferite
favourite-remove = Togli dalle pagine preferite
reader-advance-seconds = { $seconds } s
reader-advance-speed = { $points } pt/s
reader-around = Intorno alle pagine
reader-bars = Barre
reader-better-hint = Queste scelte valgono per tutti i titoli.
reader-chapter-failed = Il capitolo non si apre
reader-compare-edition = Confronta con { $name }
reader-cover-set = Copertina cambiata
reader-download-started = Capitolo in coda
reader-enhance = Migliora
reader-enhance-failed = Non riuscito
reader-enhancing = Miglioramento in corso
reader-finished = Finito: { $chapter }
reader-go-hint = Da 1 a { $pages }
reader-go-now = Vai
reader-incognito-short = Incognito
reader-levels = Livelli
reader-note-hint = Scrivi qui
reader-note-title = Nota su pagina { $page }
reader-page-failed-at = Pagina { $page } non caricata
reader-rate = Il tuo voto
reader-read = Letto
reader-saved = Su questo computer
reader-session = Sessione
reader-state-better = Pagina migliorata a { $factor }×
reader-state-original = Pagina originale
reader-state-working = Miglioramento in corso, { $done }
reader-tab-better = Miglioramento
reader-tab-hands = Comandi
reader-tab-image = Immagine
reader-tab-page = Pagina
reader-version = Versione
reader-version-better = Migliorata
reader-version-original = Originale
reader-compare-end = Chiudi il confronto

## Reading preferences

pref-layout = Disposizione
pref-layout-hint = Una pagina, due pagine o una striscia continua
pref-fit = Adattamento
pref-fit-hint = Come la pagina riempie la finestra
pref-rtl = Da destra a sinistra
pref-rtl-hint = Il verso di lettura dei manga giapponesi
pref-split = Dividi le tavole doppie
pref-split-hint = Mostra una metà alla volta quando si legge una pagina singola
pref-cover = Copertina da sola
pref-cover-hint = La prima pagina non viene affiancata alla seconda
pref-smart-pairs = Riconosci le tavole doppie
pref-smart-pairs-hint = Le pagine larghe restano da sole e le altre si accoppiano di conseguenza
pref-gap = Spazio tra le pagine
pref-gap-hint = In punti
pref-margin = Margini della striscia
pref-margin-hint = Spazio vuoto ai lati, in percentuale della finestra
pref-crop = Taglia i margini
pref-crop-hint = Toglie il bordo vuoto intorno alla pagina
pref-background = Sfondo
pref-background-hint = Il colore intorno alla pagina
pref-zones = Zone di clic
pref-zones-hint = Larghezza delle fasce laterali che voltano pagina. Zero le disattiva.
pref-preload = Pagine pronte in anticipo
pref-preload-hint = Quante pagine caricare prima di arrivarci
pref-continuous = Capitoli di seguito
pref-continuous-hint = Passa al capitolo successivo senza fermarsi
pref-separator = Tra un capitolo e l’altro
pref-separator-hint = Cosa mostrare quando si passa al capitolo successivo
pref-transition = Cambio pagina
pref-transition-hint = Il movimento quando si volta pagina
pref-guided = Lettura per vignette
pref-guided-hint = Passa da una vignetta all’altra invece che da una pagina all’altra
pref-preset = Tipo di opera
pref-preset-hint = Imposta insieme direzione, disposizione e adattamento
adjust-title = Regolazioni
adjust-reset = Azzera le regolazioni
adjust-brightness = Luminosità
adjust-contrast = Contrasto
adjust-gamma = Mezzitoni
adjust-saturation = Saturazione
adjust-temperature = Temperatura del colore
adjust-sharpness = Nitidezza
adjust-black = Punto di nero
adjust-white = Punto di bianco
adjust-tone = Filtro colore
mode-single = Pagina singola
mode-vertical = Pagina singola, in verticale
mode-double = Doppia pagina
mode-strip = Striscia continua
fit-page = Pagina intera
fit-width = Larghezza
fit-height = Altezza
fit-original = Dimensione originale
fit-smart = Automatico
tone-none = Nessuno
tone-sepia = Seppia
tone-invert = Colori invertiti
tone-grayscale = Scala di grigi
tone-night = Notte
backdrop-black = Nero
backdrop-white = Bianco
backdrop-gray = Grigio
backdrop-auto = Come Windows
backdrop-auto-linux = Come il sistema
backdrop-page = Colore della pagina
backdrop-theme = Come il tema
separator-card = Scheda con il titolo
separator-line = Linea
separator-none = Niente
turn-none = Immediato
turn-slide = Scorrimento
turn-fade = Dissolvenza

## Page enhancement

upscaling-title = Miglioramento delle pagine
upscaling-enhance = Migliora la pagina
upscaling-original = Mostra l’originale
upscaling-enhanced = Mostra la versione migliorata
upscaling-compare = Confronta
upscaling-running = Elaborazione, { $done } parti su { $total }
upscaling-paused = Miglioramento in pausa dopo un errore. Premi per riprovare.
upscaling-no-gpu = Serve una scheda grafica compatibile con DirectX 12
upscaling-no-gpu-linux = Serve una scheda grafica con Vulkan
upscaling-factor-value = { $factor }×
upscaling-model-auto = Scelta automatica
upscaling-calibrate = Misura questa scheda grafica
upscaling-calibrating = Misura in corso
upscaling-speed = { $time } s per pagina
upscaling-prepare = Prepara le pagine scaricate
upscaling-prepared = { $count ->
    [one] 1 pagina pronta
   *[other] { NUMBER($count) } pagine pronte
}
auto-mode-off = Mai
auto-mode-needed = Quando la pagina viene ingrandita
auto-mode-always = Sempre
noise-off = Spenta
noise-detect = Quando serve
noise-on = Sempre
profile-saver = Risparmio
profile-speed = Velocità
profile-quality = Qualità
profile-maximum = Massima
profile-saver-hint = Solo la pagina visibile, con il minor consumo
profile-speed-hint = Pagine pronte in poco tempo
profile-quality-hint = Più dettagli, con tempi più lunghi
profile-maximum-hint = Il miglior risultato possibile, senza badare ai tempi
provider-auto = Scelta automatica
upscaling-prepare-here = Migliora le pagine adesso
upscaling-preparing = Preparazione delle pagine
upscaling-preparing-hint = Le pagine vengono preparate in secondo piano. L’avanzamento è in Download, alla voce Spazio.
export-enhanced = Pagine migliorate
export-enhanced-hint = Passa ogni pagina dalla scheda grafica. I file sono più grandi e servono più tempo.
upscaling-offer = La tua scheda grafica può rendere più nitide le pagine
upscaling-offer-look = Scopri come

## Text, translation and panels

text-recognise = Riconosci il testo
text-recognising = Riconoscimento del testo
text-none = Nessun testo in questa pagina
text-copy = Copia il testo
text-search = Cerca nel testo delle pagine
text-search-hint = Trova solo i capitoli con il testo già riconosciuto
text-indexed = { $count ->
    [one] 1 pagina riconosciuta
   *[other] { NUMBER($count) } pagine riconosciute
}
translate-page = Traduci la pagina
translate-running = Traduzione in corso
translate-show = Mostra la traduzione
translate-hide = Mostra il testo originale
translate-from-to = Da { $from } a { $to }
translate-unavailable = Questa coppia di lingue non è disponibile
translate-local = La traduzione avviene su questo computer
dictionary-title = Dizionario
dictionary-search = Cerca una parola
dictionary-none = Parola non trovata
dictionary-reading = Lettura
dictionary-meaning = Significato
panels-find = Trova le vignette
panels-finding = Ricerca delle vignette
panels-none = Nessuna vignetta riconosciuta. La pagina viene mostrata intera.
panels-of = Vignetta { $panel } di { $panels }
dictionary-form-negative = Negativo
dictionary-form-polite = Cortese
dictionary-form-past = Passato
dictionary-form-te = Forma in -te
dictionary-form-progressive = In corso
dictionary-form-completed = Compiuto
dictionary-form-wish = Desiderio
dictionary-form-potential = Potenziale
dictionary-form-passive = Passivo
dictionary-form-causative = Causativo
dictionary-form-volitional = Esortativo
dictionary-form-conditional = Condizionale
dictionary-form-imperative = Imperativo
dictionary-form-prohibition = Divieto
dictionary-form-adverb = Avverbio
dictionary-form-noun = Forma nominale
dictionary-form-too-much = Troppo
dictionary-form-seems = Sembra
dictionary-form-while = Mentre
dictionary-form-easy = Facile da fare
dictionary-form-hard = Difficile da fare
dictionary-form-request = Richiesta
dictionary-form-trying = Prova a fare
dictionary-form-preparing = Fatto in anticipo
dictionary-form-coming = Verso o via da chi parla
dictionary-form-suru = Con suru
dictionary-credit = JMdict e KANJIDIC2, © Electronic Dictionary Research and Development Group, CC BY-SA 4.0
text-original = Testo
text-translation = Traduzione
text-balloon = Testo della vignetta
text-revert = Torna al riconosciuto
text-copied = Testo copiato

## Statistics

statistics-week = Settimana
statistics-month = Mese
statistics-year = Anno
statistics-all = Da sempre
statistics-time = Tempo di lettura
statistics-chapters = Capitoli letti
statistics-pages = Pagine lette
statistics-titles = Titoli letti
statistics-sessions = Sessioni
statistics-session-average = Durata media di una sessione
statistics-page-average = Tempo medio per pagina
statistics-day-average = Media al giorno
statistics-streak = Giorni di fila
statistics-streak-best = Serie più lunga
statistics-by-day = Giorno per giorno
statistics-by-weekday = Giorni della settimana
statistics-by-hour = Ore del giorno
statistics-by-genre = Generi più letti
statistics-by-title = Titoli più letti
statistics-by-author = Autori più letti
statistics-by-source = Fonti più usate
statistics-by-state = Stato della libreria
statistics-ratings = Voti
statistics-compared = { $change } rispetto al periodo precedente
statistics-off = Le statistiche sono spente
statistics-off-hint = Attivale nelle impostazioni della privacy
statistics-local = I dati restano su questo computer
statistics-export = Esporta le statistiche
statistics-clear = Cancella le statistiche
year-title = Il tuo { $year }
year-open = Apri il riepilogo dell’anno
year-time = Hai letto per { $time }
year-chapters = { $count ->
    [one] Un capitolo letto
   *[other] { NUMBER($count) } capitoli letti
}
year-top-title = Il titolo che ti ha accompagnato di più
year-top-genre = Il genere dell’anno
year-busiest-day = Il giorno di lettura più lungo
year-busiest-month = Il mese più intenso
year-new = { $count ->
    [one] Un titolo iniziato
   *[other] { NUMBER($count) } titoli iniziati
}
year-finished = { $count ->
    [one] Un titolo completato
   *[other] { NUMBER($count) } titoli completati
}
year-save = Salva come immagine
year-too-little = Servono più letture per un riepilogo
statistics-custom = Altri giorni
statistics-custom-title = Quali giorni
statistics-time-short = Tempo
statistics-volumes = Volumi finiti
statistics-active-average = Media nei giorni di lettura
statistics-compared-days = { $count ->
    [one] { $change } rispetto al giorno prima
   *[other] { $change } rispetto ai { NUMBER($count) } giorni prima
}
statistics-against-before = Rispetto al periodo precedente
statistics-over-time = Nel tempo
statistics-days = Giorni
statistics-weeks = Settimane
statistics-months = Mesi
statistics-years = Anni
statistics-nothing = Nessuna lettura
statistics-none-here = Nessuna lettura in questi giorni
statistics-hour-of = { $weekday }, dalle { $from } alle { $to }
statistics-calendar = Un anno di letture
statistics-days-read = { $count ->
    [one] 1 giorno di lettura negli ultimi dodici mesi
   *[other] { NUMBER($count) } giorni di lettura negli ultimi dodici mesi
}
statistics-less = Meno
statistics-more-read = Più
statistics-best-hour = Soprattutto dalle { $from } alle { $to }
statistics-by-artist = Disegnatori più letti
statistics-by-language = Lingue
statistics-completion = Stato della libreria
statistics-completion-chapters = Letti { $read } capitoli su { $total }, il { $part }
statistics-finished = Finiti
statistics-begun = Iniziati
statistics-untouched = Mai aperti
statistics-milestones = Traguardi
statistics-latest = Ultime sessioni
statistics-and-others = { $count ->
    [one] e un altro titolo
   *[other] e altri { NUMBER($count) } titoli
}
statistics-binges = Maratone
statistics-goals = Obiettivi
statistics-last-days = Ultimi { NUMBER($count) } giorni
statistics-turn-on = Attiva le statistiche
statistics-off-more = Sumiya può contare tempo, pagine e capitoli mentre leggi. I dati restano su questo computer e puoi cancellarli quando vuoi.
statistics-collect = Raccogli le statistiche
statistics-cleared = Statistiche cancellate
statistics-export-csv = Esporta le sessioni in CSV
statistics-export-json = Esporta tutto in JSON
goal-minutes = Minuti
goal-day = { $amount } al giorno
goal-week = { $amount } a settimana
goal-year = { $amount } all’anno
goal-every-day = Ogni giorno
goal-every-week = Ogni settimana
goal-every-year = Ogni anno
goal-amount = Quanto
goal-add = Nuovo obiettivo
goal-edit = Modifica l’obiettivo
goal-reached = Raggiunto
goal-none = Scegli quanto leggere al giorno, a settimana o all’anno. Sumiya tiene il conto.
goal-needs-number = Scrivi un numero da 1 a 1.000.000
goal-replaces = Sostituisce l’obiettivo che hai già per questo periodo
milestone-hours = { $count ->
    [one] 1 ora di lettura
   *[other] { NUMBER($count) } ore di lettura
}
milestone-pages = { $count ->
    [one] 1 pagina
   *[other] { NUMBER($count) } pagine
}
milestone-chapters = { $count ->
    [one] Il primo capitolo
   *[other] { NUMBER($count) } capitoli
}
milestone-titles = { $count ->
    [one] Il primo titolo finito
   *[other] { NUMBER($count) } titoli finiti
}
milestone-streak = { $count ->
    [one] 1 giorno di fila
   *[other] { NUMBER($count) } giorni di fila
}
picker-year-before = Anno precedente
picker-end = Ora scegli l’ultimo giorno
month-title = Il tuo { $month }
unit-hours = { $count ->
    [one] ora
   *[other] ore
}
unit-minutes = { $count ->
    [one] minuto
   *[other] minuti
}
unit-and-minutes = { $count ->
    [one] e 1 minuto
   *[other] e { $count } minuti
}
unit-chapters = { $count ->
    [one] capitolo
   *[other] capitoli
}
unit-pages = { $count ->
    [one] pagina
   *[other] pagine
}
unit-volumes = { $count ->
    [one] volume
   *[other] volumi
}
unit-titles = { $count ->
    [one] titolo
   *[other] titoli
}
unit-days = { $count ->
    [one] giorno di lettura
   *[other] giorni di lettura
}
story-your-year = Il tuo
story-your-month = Il tuo mese
story-dots-year = Ogni punto è un giorno. Più è grande, più hai letto.
story-dots-month = Ogni punto è un giorno del mese. Più è grande, più hai letto.
story-time-lead = Hai letto per
story-time-days = { $count ->
    [one] È più di un giorno intero.
   *[other] Sono { NUMBER($count) } giorni interi, uno dietro l’altro.
}
story-compared = { $change } rispetto a { $period }
story-count-lead = Pagina dopo pagina
story-title-year = Il titolo dell’anno
story-title-month = Il titolo del mese
story-rhythm-lead = Il tuo momento per leggere
story-night = Di notte
story-morning = La mattina
story-afternoon = Il pomeriggio
story-evening = La sera
story-rhythm-share = { $part } del tempo, soprattutto dalle { $from } alle { $to }
story-weekday = Il giorno preferito: { $weekday }
story-streak-lead = La serie più lunga
story-streak-days = { $count ->
    [one] giorno di fila
   *[other] giorni di fila
}
story-busiest-day = Il giorno più pieno: { $date }, { $time }
story-genre-year = Il genere dell’anno
story-genre-month = Il genere del mese
story-genre-line = Genere preferito: { $name }
story-author = L’autore più letto: { $name }, { $time }
story-binge-lead = In un giorno solo
story-binge = “{ $title }”, { $date }
story-longest-lead = Senza mai fermarti
story-longest = La sessione più lunga: { $time } con “{ $title }”, { $date }
story-discovered = { $count ->
    [one] titolo scoperto
   *[other] titoli scoperti
}
story-completed = { $count ->
    [one] titolo finito
   *[other] titoli finiti
}
story-cards = Schede del riepilogo
story-save-one = Salva questa scheda
story-copy = Copia questa scheda
story-save-each = Salva tutte le schede
story-save-tall = Salva un’unica immagine lunga
story-saved-each = { $count ->
    [one] 1 scheda salvata
   *[other] { NUMBER($count) } schede salvate
}
story-save-failed = Impossibile disegnare l’immagine
story-too-little-hint = Servono almeno tre giorni di lettura e mezz’ora in tutto

## Settings, sections

settings-search = Cerca nelle impostazioni
settings-general = Generali
settings-appearance = Aspetto
settings-home = Pagina iniziale
settings-library = Libreria
settings-reader = Lettura
settings-upscaling = Miglioramento
settings-downloads = Download
settings-updates = Aggiornamenti
settings-network = Rete e fonti
settings-cache = Memoria e spazio
settings-notifications = Notifiche
settings-privacy = Privacy
settings-power = Energia
settings-windows = Windows
settings-windows-linux = Desktop
settings-tracking = Servizi collegati
settings-backup = Backup e sync
settings-ai = Testo e traduzione
settings-shortcuts = Scorciatoie
settings-components = Componenti
settings-diagnostics = Diagnostica
settings-profiles = Profili
settings-about = Informazioni
settings-reset-section = Ripristina questa sezione
settings-restart = Si applica al prossimo avvio
settings-environment = Deciso da una variabile di ambiente
set-language = Lingua
set-language-hint = La lingua dei testi di Sumiya
set-language-system = Come Windows
set-language-system-linux = Come il sistema
settings-section = Sezione
settings-changed = Riporta al valore iniziale
settings-restored = Valori iniziali ripristinati
settings-reset-all = Ripristina tutte le impostazioni
settings-search-none = Prova con un’altra parola, per esempio “tema” o “memoria”
settings-text-and-room = Testo e spazio
settings-sidebar = Barra laterale
settings-covers = Copertine
settings-home-hint = Scegli cosa mostrare nella pagina iniziale e in quale ordine. Trascina le righe oppure usa le frecce.
settings-shelf = Come si presenta
settings-movement = Movimento e controlli
settings-on-page = Sulla pagina
settings-lens = Lente
settings-advance = Avanzamento automatico
settings-presets = Preferenze per tipo di opera
settings-presets-hint = Valgono per i titoli senza preferenze proprie. Mentre leggi puoi cambiarle per un titolo, un capitolo o una fonte.
settings-presets-general = Hai salvato preferenze valide per tutti i titoli, e queste vengono dopo.
settings-kind-other = Altro
settings-zones-picture = Zone di clic sulla pagina
settings-saved-pages = Capitoli scaricati
settings-hardware = Hardware
settings-engine-missing = Il miglioramento delle pagine non è disponibile su questo computer. Le scelte restano salvate.
settings-by-itself = In automatico
settings-speed = Velocità e orari
settings-pattern-hint = Segnaposto: { "{source}, {title}, {volume}, {number}, {chapter}, {group}" }. La barra / crea una cartella.
settings-pattern-source = Nome della fonte
settings-pattern-title = Titolo dell’opera
settings-pattern-wrong = Serve almeno { "{chapter}" } o { "{number}" }, altrimenti i capitoli avrebbero tutti lo stesso nome
settings-on-request = Solo a richiesta
settings-connection = Connessione
settings-cache-now = Spazio usato dai file temporanei
settings-on-disk = Limiti su disco
settings-in-memory = Limiti in memoria
settings-auto-now = Automatico ({ $size })
settings-toast-test = Notifica di prova
settings-toast-test-hint = Controlla che Windows le mostri
settings-toast-test-hint-linux = Controlla che il desktop le mostri
settings-toast-send = Invia
settings-toast-title = Le notifiche funzionano
settings-toast-body = Qui arriveranno i nuovi capitoli
settings-remembered = Cosa viene ricordato
settings-erase = Cancella
settings-erased = Cancellato
settings-discord = Discord
settings-power-now = In questo momento
settings-saving = Risparmio attivo
settings-not-saving = Nessun risparmio
settings-what-to-send = Cosa inviare
settings-at-once = Subito
settings-conflicts = Da decidere
settings-conflicts-hint = Questi valori sono cambiati sia qui sia sul servizio. Scegli quale tenere.
settings-unsent = Modifiche in attesa
settings-live-hint = Memoria, tempi di disegno e lavori in corso, aggiornati ogni secondo
settings-other-copy = Altra copia
settings-languages-all = Tutte
settings-models = Modelli
app-name = Sumiya
graphics-ready = Pronta
graphics-driver = Driver { $version }
graphics-needed = Per migliorare le pagine servono ancora alcune parti
graphics-more = Parti consigliate per questa scheda
graphics-licence = I modelli MangaJaNai e IllustrationJaNai sono solo per uso non commerciale (CC BY-NC 4.0).
graphics-measure = Misura
graphics-measure-hint = Prova i modelli installati per circa un minuto. Da lì in poi la scelta automatica usa la combinazione più veloce.
graphics-tile = { $time } ms per riquadro
graphics-failed = Non funziona
graphics-again = Riprova le combinazioni non riuscite
graphics-again-hint = Utile dopo un aggiornamento del driver
model-gray = Bianco e nero
model-colour = Colore
model-add = Aggiungi un modello
model-add-hint = Un file ONNX per l’ingrandimento, a 1 o 3 canali. Viene provato sulla tua scheda prima di essere copiato.
model-add-button = Scegli file
model-remove-body = Il file viene tolto dal profilo. Le pagine già pronte restano.
translation-draft = La traduzione automatica è sperimentale: aiuta a capire il senso, ma può sbagliare nomi, tempi e intere frasi.
cache-results = Pagine migliorate
app-update-title = Versione
app-update-by-hand = Questa copia si aggiorna a mano, dalla pagina delle versioni.
app-update-page = Apri la pagina
app-update-check = Controlla
app-update-download = Scarica, { $size }
app-update-restart = Riavvia
app-update-back = Torna alla versione precedente
app-update-back-hint = Disponibile dopo un aggiornamento. I tuoi dati restano.
app-update-back-button = Torna indietro

## Settings, appearance

set-appearance-theme = Tema
set-appearance-theme-hint = I colori della finestra
set-appearance-accent = Colore in evidenza
set-appearance-accent-hint = Segna ciò che è attivo o selezionato
set-appearance-custom-accent = Colore scelto
set-appearance-custom-accent-hint = Usato quando il colore in evidenza è personalizzato
set-appearance-custom-ground = Colore di fondo
set-appearance-custom-ground-hint = Il fondo del tema personalizzato
set-appearance-custom-ink = Colore del testo
set-appearance-custom-ink-hint = Il testo del tema personalizzato
set-appearance-motion = Animazioni
set-appearance-motion-hint = Quanto si muove l’interfaccia
set-appearance-text-scale = Dimensione del testo
set-appearance-text-scale-hint = Si somma alla dimensione scelta in Windows
set-appearance-text-scale-hint-linux = Si somma alla dimensione scelta nelle impostazioni del desktop
set-appearance-cover-width = Larghezza delle copertine
set-appearance-cover-width-hint = Nella griglia della libreria e delle fonti
set-appearance-density = Densità
set-appearance-density-hint = Lo spazio tra gli elementi degli elenchi
set-appearance-sidebar-width = Larghezza della barra laterale
set-appearance-sidebar-width-hint = Puoi anche trascinarne il bordo
set-appearance-sidebar-collapsed = Barra laterale ridotta
set-appearance-sidebar-collapsed-hint = Mostra solo le icone
set-appearance-sidebar-hidden = Voci della barra laterale
set-appearance-sidebar-hidden-hint = Scegli quali mostrare
set-appearance-show-unread = Capitoli da leggere
set-appearance-show-unread-hint = Mostra quanti ne restano sulla copertina
set-appearance-show-saved = Capitoli scaricati
set-appearance-show-saved-hint = Mostra quanti sono sul computer sulla copertina
set-appearance-show-language = Lingua del titolo
set-appearance-show-language-hint = Mostra la lingua sulla copertina
set-appearance-show-source = Fonte del titolo
set-appearance-show-source-hint = Mostra la fonte sulla copertina
set-appearance-show-progress = Avanzamento
set-appearance-show-progress-hint = Mostra una linea con la parte già letta
set-appearance-hover-preview = Anteprima al passaggio
set-appearance-hover-preview-hint = Mostra trama e dati quando il puntatore si ferma su una copertina
set-appearance-mica = Sfondo della finestra
set-appearance-mica-hint = Lascia trasparire i colori dello sfondo di Windows. Rallenta un po’ l’avvio e vale dal prossimo
set-appearance-mica-hint-linux = Lascia trasparire quello che c’è dietro la finestra, dove il desktop sa sfocarlo. Rallenta un po’ l’avvio e vale dal prossimo
theme-dark = Scuro
theme-light = Chiaro
theme-amoled = Nero
theme-system = Come Windows
theme-system-linux = Come il sistema
theme-custom = Personalizzato
accent-saffron = Zafferano
accent-sky = Cielo
accent-bubblegum = Bubblegum
accent-windows = Come Windows
accent-windows-linux = Come il sistema
accent-dynamic = Dalla copertina
accent-custom = Personalizzato
motion-system = Come Windows
motion-system-linux = Come il sistema
motion-full = Complete
motion-reduced = Ridotte
density-airy = Ampia
density-normal = Normale
density-tight = Compatta
contrast-good = Contrasto { $ratio }:1, si legge bene
contrast-poor = Contrasto { $ratio }:1, si legge poco.
contrast-accent-note = Per testi e icone Sumiya ne usa una versione più leggibile.
colour-hue = Tinta
colour-saturation = Saturazione
colour-lightness = Luminosità

## Settings, library

set-library-view = Vista iniziale
set-library-view-hint = Come si presenta la libreria
set-library-sort = Ordine
set-library-sort-hint = Come vengono ordinati i titoli
set-library-descending = Ordine inverso
set-library-descending-hint = Dall’ultimo al primo
set-library-group = Raggruppa per
set-library-group-hint = Divide la libreria in sezioni
set-library-start-home = Apri la pagina iniziale
set-library-start-home-hint = Altrimenti all’avvio si apre la libreria
set-library-watch-folders = Segui le cartelle
set-library-watch-folders-hint = I file aggiunti o tolti si vedono subito nella libreria
set-library-auto-state = Stato automatico
set-library-auto-state-hint = Un titolo passa in lettura quando ne apri un capitolo
folders-scanning = Controllo delle cartelle
folders-none = Nessuna cartella. Aggiungine una per vedere qui i tuoi fumetti.
folders-scan-all = Controlla tutte
folder-books = { $count ->
    [one] 1 fumetto
   *[other] { NUMBER($count) } fumetti
}
folder-missing = { $count ->
    [one] 1 non trovato
   *[other] { NUMBER($count) } non trovati
}
folder-scanned = Controllata { $date }
folder-never-scanned = Mai controllata
folder-keep-titles = Tieni i titoli in libreria
folder-keep-hint = I titoli restano con i loro progressi, ma le novità della cartella non arrivano più
folders-forget = { $count ->
    [one] Togli 1 file mancante
   *[other] Togli { NUMBER($count) } file mancanti
}
folders-forgotten = { $count ->
    [0] Nessun file da togliere
    [one] 1 file tolto dalla libreria
   *[other] { NUMBER($count) } file tolti dalla libreria
}

## Settings, reading

set-reader-wheel = Rotella del mouse
set-reader-wheel-hint = Cosa fa la rotella sopra la pagina
set-reader-double-click = Doppio clic
set-reader-double-click-hint = Cosa fa il doppio clic sulla pagina
set-reader-scroll-speed = Velocità di scorrimento
set-reader-scroll-speed-hint = Quanto si sposta la pagina a ogni scatto della rotella
set-reader-inertia = Inerzia
set-reader-inertia-hint = Quanto continua lo scorrimento dopo averlo lasciato
set-reader-zoom-at-pointer = Zoom verso il puntatore
set-reader-zoom-at-pointer-hint = Altrimenti lo zoom parte dal centro della pagina
set-reader-lens-zoom = Ingrandimento della lente
set-reader-lens-zoom-hint = Quante volte ingrandisce
set-reader-lens-size = Dimensione della lente
set-reader-lens-size-hint = Diametro in punti
set-reader-immersive = Nascondi le barre
set-reader-immersive-hint = Tornano quando il puntatore si avvicina al bordo
set-reader-show-clock = Ora
set-reader-show-clock-hint = Mostra l’ora durante la lettura
set-reader-show-battery = Batteria
set-reader-show-battery-hint = Mostra la carica durante la lettura
set-reader-show-page = Numero di pagina
set-reader-show-page-hint = Mostra la pagina anche con le barre nascoste
set-reader-show-chapter = Nome del capitolo
set-reader-show-chapter-hint = Mostra il capitolo nella barra in alto
set-reader-show-progress-line = Linea di avanzamento
set-reader-show-progress-line-hint = Mostra in basso quanto manca alla fine del capitolo
set-reader-advance-seconds = Pausa su ogni pagina
set-reader-advance-seconds-hint = Secondi prima di voltare pagina nell’avanzamento automatico
set-reader-advance-speed = Velocità della striscia
set-reader-advance-speed-hint = Punti al secondo nell’avanzamento automatico
set-reader-keep-awake = Tieni acceso lo schermo
set-reader-keep-awake-hint = Lo schermo non si spegne mentre leggi
set-reader-controller = Controller
set-reader-controller-hint = Volta pagina e scorri con un controller da gioco
wheel-scroll-then-turn = Scorri, poi volta pagina
wheel-turn = Volta pagina
wheel-zoom = Zoom
wheel-scroll = Scorri soltanto
double-click-zoom = Zoom
double-click-fullscreen = Schermo intero
double-click-fit-width = Adatta alla larghezza
double-click-none = Niente

## Settings, page enhancement

set-upscaling-mode = Migliora in automatico
set-upscaling-mode-hint = Quando elaborare le pagine senza che tu lo chieda
set-upscaling-factor = Ingrandimento
set-upscaling-factor-hint = In automatico dipende dallo spazio sullo schermo
set-upscaling-profile = Qualità
set-upscaling-profile-hint = Quanto tempo e quanta energia può richiedere una pagina
set-upscaling-noise = Pulizia dell’immagine
set-upscaling-noise-hint = Toglie i difetti di compressione dalle pagine a colori
set-upscaling-provider = Motore di calcolo
set-upscaling-provider-hint = In automatico viene scelto il più veloce per la tua scheda grafica
set-upscaling-ahead = Pagine in anticipo
set-upscaling-ahead-hint = Quante pagine preparare oltre a quella visibile
set-upscaling-tile = Dimensione dei riquadri
set-upscaling-tile-hint = Riquadri più piccoli usano meno memoria grafica. In automatico decide la misura della scheda.
set-upscaling-downloads = Migliora i capitoli scaricati
set-upscaling-downloads-hint = Le pagine vengono elaborate durante il download
set-upscaling-download-factor = Ingrandimento dei download
set-upscaling-download-factor-hint = Con 4× i file occupano più spazio
set-upscaling-idle = Lavora quando il computer è libero
set-upscaling-idle-hint = Prepara i capitoli scaricati quando non usi il computer
set-upscaling-schedule = Orario
set-upscaling-schedule-hint = Prepara i capitoli scaricati solo in queste ore
set-upscaling-on-battery = Anche con la batteria
set-upscaling-on-battery-hint = Continua a elaborare le pagine senza corrente
set-upscaling-gray-model = Modello per il bianco e nero
set-upscaling-gray-model-hint = Sostituisce la scelta automatica per le pagine in bianco e nero
set-upscaling-color-model = Modello per il colore
set-upscaling-color-model-hint = Sostituisce la scelta automatica per le pagine a colori

## Settings, downloads

set-downloads-workers = Capitoli insieme
set-downloads-workers-hint = Quanti capitoli scaricare nello stesso momento
set-downloads-per-source = Capitoli per fonte
set-downloads-per-source-hint = Valori bassi evitano blocchi da parte dei siti
set-downloads-bandwidth = Limite di velocità
set-downloads-bandwidth-hint = Per tutti i download insieme
set-downloads-schedule = Orario
set-downloads-schedule-hint = Scarica solo in queste ore
set-downloads-new-chapters = Scarica i nuovi capitoli
set-downloads-new-chapters-hint = Per i titoli in lettura, appena vengono trovati
set-downloads-keep-ahead = Capitoli di scorta
set-downloads-keep-ahead-hint = Quanti capitoli da leggere tenere scaricati per ogni titolo in lettura
set-downloads-remove-read-days = Elimina i capitoli letti
set-downloads-remove-read-days-hint = Dopo questi giorni. I capitoli con segnalibro restano.
set-downloads-folder = Cartella dei download
set-downloads-folder-hint = Se non la scegli, i capitoli stanno nella cartella del profilo
set-downloads-as-cbz = Salva come CBZ
set-downloads-as-cbz-hint = Ogni capitolo diventa un file leggibile da altri programmi
set-downloads-name-pattern = Nome dei file
set-downloads-name-pattern-hint = Puoi usare { "{source} {title} {volume} {number} {chapter} {group}" }
schedule-from = Dalle
schedule-to = Alle

## Settings, updates

set-updates-library-hours = Cerca nuovi capitoli
set-updates-library-hours-hint = Quando Sumiya è aperto
set-updates-skip-completed = Salta le opere concluse
set-updates-skip-completed-hint = Quelle per cui la fonte non prevede altri capitoli
set-updates-skip-unread = Salta i titoli con capitoli da leggere
set-updates-skip-unread-hint = Il controllo riprende quando sei in pari
set-updates-only-reading = Solo i titoli in lettura
set-updates-only-reading-hint = Gli altri si aggiornano quando li apri
set-updates-extensions = Aggiorna le estensioni
set-updates-extensions-hint = Installa da sola le nuove versioni dagli editori già autorizzati
set-updates-application = Cerca nuove versioni di Sumiya
set-updates-application-hint = Ti avvisa quando ce n’è una e chiede prima di installarla
set-updates-feed = Indirizzo degli aggiornamenti
set-updates-feed-hint = Dove cercare le nuove versioni

## Settings, network and memory

set-network-offline = Modalità offline
set-network-offline-hint = Sumiya non usa la rete. Restano i capitoli scaricati e i file del computer.
set-network-timeout-seconds = Attesa massima
set-network-timeout-seconds-hint = Secondi prima di rinunciare a una risposta
set-network-retries = Tentativi
set-network-retries-hint = Quante volte riprovare dopo un errore di rete
set-network-languages = Lingue delle ricerche
set-network-languages-hint = Mostra solo fonti in queste lingue. Nessuna scelta significa tutte.
set-network-workers = Estensioni attive insieme
set-network-workers-hint = In automatico dipende dalla memoria libera
set-network-idle-minutes = Chiudi le estensioni inattive
set-network-idle-minutes-hint = Minuti senza richieste prima di liberare la memoria
set-cache-ram-mib = Pagine in memoria
set-cache-ram-mib-hint = Più memoria rende più veloce tornare indietro
set-cache-texture-mib = Memoria grafica
set-cache-texture-mib-hint = Quanta può usarne Sumiya per le pagine pronte
set-cache-results-mib = Pagine migliorate su disco
set-cache-results-mib-hint = Evita di elaborare di nuovo la stessa pagina
set-cache-covers-mib = Copertine su disco
set-cache-covers-mib-hint = Le più vecchie vengono eliminate per prime
set-cache-online-mib = Pagine lette online
set-cache-online-mib-hint = Pagine viste e non scaricate, tenute per rileggerle
set-cache-folder = Cartella dei file temporanei
set-cache-folder-hint = Contiene solo dati che Sumiya può ricreare
cache-used = { $used } usati su { $limit }
cache-clear = Svuota
cache-cleared = Liberati { $size }
set-network-catalogues = Dati dai cataloghi pubblici
set-network-catalogues-hint = Completa da sola i titoli in libreria chiedendo ad AniList. Altrimenti solo quando lo chiedi.
cache-covers = Copertine
cache-online = Pagine lette online
cache-archives = Indici degli archivi
cache-answers = Risposte delle fonti
cache-clear-all = Svuota tutto
cache-items = { $count ->
    [one] 1 file
   *[other] { NUMBER($count) } file
}

## Settings, notifications, privacy, power and Windows

set-notifications-enabled = Notifiche di Windows
set-notifications-enabled-linux = Notifiche del desktop
set-notifications-enabled-hint = Avvisi anche quando la finestra è ridotta a icona
set-notifications-releases = Nuovi capitoli
set-notifications-releases-hint = Quando escono capitoli dei titoli in libreria
set-notifications-downloads = Download
set-notifications-downloads-hint = Avanzamento e fine dei download
set-notifications-errors = Problemi
set-notifications-errors-hint = Quando un download o un aggiornamento non riesce
set-privacy-incognito = Incognito
set-privacy-incognito-hint = Niente avanzamento, cronologia, statistiche o invii ai servizi collegati
set-privacy-statistics = Statistiche
set-privacy-statistics-hint = Conta tempo, pagine e capitoli. I dati restano su questo computer.
set-privacy-search-history = Ricerche recenti
set-privacy-search-history-hint = Ricorda cosa hai cercato
set-privacy-history-days = Conserva la cronologia
set-privacy-history-days-hint = Per quanto tempo restano le letture
set-privacy-clear-cache-on-exit = Svuota alla chiusura
set-privacy-clear-cache-on-exit-hint = Elimina le pagine lette online quando chiudi Sumiya
set-privacy-discord = Stato su Discord
set-privacy-discord-hint = Mostra ai tuoi contatti che stai leggendo
set-privacy-discord-title = Titolo su Discord
set-privacy-discord-title-hint = Mostra anche cosa stai leggendo
set-power-save-on-battery = Risparmia con la batteria
set-power-save-on-battery-hint = Riduce il lavoro in secondo piano senza corrente
set-power-always-save = Risparmia sempre
set-power-always-save-hint = Riduce il lavoro in secondo piano in ogni caso
set-windows-close = Alla chiusura della finestra
set-windows-close-hint = Restare nell’area di notifica tiene attivi download e aggiornamenti
set-windows-jump-list = Titoli recenti nella barra delle applicazioni
set-windows-jump-list-hint = Si vedono con il tasto destro sull’icona di Sumiya
set-windows-jump-list-hint-linux = Si vedono con il tasto destro sull’icona di Sumiya, quando è nel menu delle applicazioni
set-windows-taskbar-progress = Avanzamento nella barra delle applicazioni
set-windows-taskbar-progress-hint = Mostra i download sull’icona di Sumiya
set-windows-taskbar-progress-hint-linux = Mostra i download sull’icona di Sumiya, quando è nel menu delle applicazioni
close-quit = Esci da Sumiya
close-tray = Resta nell’area di notifica
notify-off-everywhere = Le notifiche sono spente per tutto Windows
notify-off-everywhere-linux = Questo desktop non mostra notifiche
erase-searches-hint = Le parole cercate in Sumiya
erase-recent = File recenti di Windows
erase-recent-linux = File recenti del desktop
erase-recent-hint = L’elenco nel menu di Sumiya sulla barra delle applicazioni
erase-recent-hint-linux = I fumetti nell’elenco comune a tutti i programmi

## Settings, tracking, backup, text and diagnostics

set-tracking-progress = Capitoli letti
set-tracking-progress-hint = Invia l’avanzamento ai servizi collegati
set-tracking-scores = Voti
set-tracking-scores-hint = Invia i voti che dai
set-tracking-states = Stati di lettura
set-tracking-states-hint = Invia le modifiche allo stato di un titolo
set-tracking-dates = Date
set-tracking-dates-hint = Invia le date di inizio e di fine
set-tracking-interval-minutes = Frequenza di invio
set-tracking-interval-minutes-hint = Quanto aspettare tra un invio e l’altro
set-tracking-clients = Identificativi delle applicazioni
set-tracking-clients-hint = Il codice che ottieni registrando un’applicazione sul sito del servizio
set-backup-every-hours = Backup automatico
set-backup-every-hours-hint = Quanto spesso copiare i tuoi dati
set-backup-keep = Copie da conservare
set-backup-keep-hint = Le più vecchie vengono eliminate
set-backup-folder = Cartella dei backup
set-backup-folder-hint = Meglio su un altro disco
set-backup-sync-target = Dove sincronizzare
set-backup-sync-target-hint = Una cartella condivisa oppure un indirizzo WebDAV
set-backup-sync-minutes = Frequenza
set-backup-sync-minutes-hint = Minuti tra una sincronizzazione e l’altra
set-backup-sync-library = Libreria
set-backup-sync-library-hint = Titoli, categorie, raccolte e note
set-backup-sync-progress = Letture
set-backup-sync-progress-hint = Capitoli letti, pagina raggiunta e segnalibri
set-backup-sync-settings = Impostazioni
set-backup-sync-settings-hint = Aspetto, lettura e scorciatoie
set-backup-sync-statistics = Statistiche
set-backup-sync-statistics-hint = Somma le letture di tutti i computer
set-ai-from = Lingua delle pagine
set-ai-from-hint = In automatico è la lingua del titolo
set-ai-to = Traduci in
set-ai-to-hint = In automatico è la lingua di Sumiya
set-ai-font = Carattere delle traduzioni
set-ai-font-hint = Usato per il testo tradotto sulla pagina
set-ai-font-scale = Dimensione delle traduzioni
set-ai-font-scale-hint = In percentuale della dimensione calcolata
set-ai-index-saved = Riconosci il testo dei capitoli scaricati
set-ai-index-saved-hint = Permette di cercare le parole dentro le pagine
set-ai-furigana = Lettura dei kanji
set-ai-furigana-hint = Mostra la pronuncia sopra i caratteri giapponesi
set-diagnostics-level = Dettaglio del registro
set-diagnostics-level-hint = Più dettagli aiutano a capire un problema e occupano più spazio
set-diagnostics-keep-days = Conserva i registri
set-diagnostics-keep-days-hint = Giorni prima di eliminarli
set-diagnostics-overlay = Dati tecnici durante la lettura
set-diagnostics-overlay-hint = Mostra tempi di disegno e memoria sopra la pagina
log-error = Solo errori
log-warn = Errori e avvisi
log-info = Normale
log-debug = Dettagliato
log-trace = Completo

## Tracking services

tracking-title = Servizi collegati
tracking-connect = Collega { $service }
tracking-disconnect = Scollega
tracking-connected-as = Collegato come { $name }
tracking-expired = Accesso scaduto. Collega di nuovo { $service }.
tracking-waiting = Completa l’accesso nel browser
tracking-client-needed = Prima inserisci l’identificativo dell’applicazione
tracking-queue = { $count ->
    [0] Tutto inviato
    [one] 1 modifica da inviare
   *[other] { NUMBER($count) } modifiche da inviare
}
tracking-send = Invia adesso
tracking-link = Collega a { $service }
tracking-unlink = Togli il collegamento
tracking-search = Cerca su { $service }
tracking-progress-of = { $done } capitoli su { $total }
tracking-started = Iniziato
tracking-finished = Finito
tracking-conflict = Su { $service } l’avanzamento è diverso
tracking-keep-here = Usa quello di Sumiya
tracking-keep-there = Usa quello di { $service }
tracking-import = Importa l’elenco da { $service }
tracking-off = Non collegato
tracking-synced = Ultimo scambio { $date }
tracking-import-short = Importa l’elenco
tracking-importing = Importazione dell’elenco
tracking-imported = Titoli aggiunti: { $added }. Collegati: { $linked }.
tracking-import-failed = { $count ->
    [one] 1 non riuscito.
   *[other] { NUMBER($count) } non riusciti.
}
tracking-step-register = Su { $service } registra un’applicazione personale: è gratuito e serve una volta sola.
tracking-register = Apri la pagina di registrazione
tracking-step-address = Dove chiede l’indirizzo di ritorno, incolla questo, identico:
tracking-step-client = Copia qui l’identificativo che ti dà il servizio. Il codice segreto serve solo se è previsto.
tracking-client = Identificativo (client ID)
tracking-secret = Codice segreto, facoltativo
tracking-by-hand = Il browser non ritorna a Sumiya?
tracking-step-code = Dopo l’accesso copia l’indirizzo o il codice mostrato dal browser e incollalo qui.
tracking-code = Indirizzo o codice
tracking-score = Voto { $score } su 100
conflict-here = Tieni il mio: { $value }
conflict-there = Tieni quello di { $service }: { $value }

## Backup, sync and profiles

backup-create = Crea un backup
backup-restore = Ripristina un backup
backup-last = Ultimo backup { $date }
backup-none = Nessun backup
backup-created = Backup creato
backup-contents = Contenuto del backup
backup-merge = Unisci ai dati attuali
backup-replace = Sostituisci i dati attuali
backup-merge-hint = I titoli si aggiungono alla libreria e nulla viene eliminato
backup-replace-hint = Prima viene creata una copia dei dati attuali
backup-restored = { $count ->
    [one] 1 titolo ripristinato
   *[other] { NUMBER($count) } titoli ripristinati
}
backup-missing-sources = { $count ->
    [one] 1 fonte da installare
   *[other] { NUMBER($count) } fonti da installare
}
backup-mihon-import = Importa da Mihon
backup-mihon-export = Esporta per Mihon
backup-mihon-hint = Libreria, categorie, capitoli letti e collegamenti ai servizi. File e password restano esclusi.
sync-title = Sincronizzazione
sync-now = Sincronizza adesso
sync-running = Sincronizzazione in corso
sync-last = Ultima sincronizzazione { $date }
sync-never = Mai sincronizzato
sync-off = Non configurata
sync-folder = Cartella condivisa
sync-webdav = Indirizzo WebDAV
sync-user = Nome utente
sync-password = Password
sync-test = Prova il collegamento
sync-test-ok = Il collegamento funziona
sync-devices = Computer collegati
sync-this-device = Questo computer
sync-device-forget = Dimentica questo computer
sync-changes = { $count ->
    [0] Nessuna modifica
    [one] 1 modifica
   *[other] { NUMBER($count) } modifiche
}
profile-title = Profili
profile-hint = Ogni profilo ha libreria, cronologia e impostazioni proprie
profile-new = Nuovo profilo
profile-name = Nome del profilo
profile-first = Principale
profile-current = In uso
profile-switch = Passa a questo profilo
profile-delete = Elimina il profilo
backup-made = Creato
backup-titles = Titoli
backup-read = Capitoli letti
backup-chapters = Capitoli
backup-extensions = Estensioni
backup-known = Già in libreria
backup-without-source = { $count ->
    [one] 1 titolo aspetta la sua fonte
   *[other] { NUMBER($count) } titoli aspettano la loro fonte
}
backup-exported = { $count ->
    [one] 1 titolo esportato
   *[other] { NUMBER($count) } titoli esportati
}
sync-password-hint = Resta su questo computer, protetta da Windows
sync-password-hint-linux = Resta su questo computer, protetta dal portachiavi del desktop
sync-words = Frase segreta
sync-forget-words = Dimenticare la frase segreta salvata?
sync-forget-words-body = Questa posizione non è cifrata. Se sincronizzi qui, le modifiche verranno inviate senza cifratura. Per tornare a una posizione cifrata, inserisci di nuovo la sua frase segreta.
sync-words-hint = Facoltativa: cifra tutto ciò che esce da questo computer. Serve la stessa su ogni computer.
sync-save = Salva e sincronizza
sync-stop = Scollega
sync-met = Modifiche incrociate
sync-met-hint = Quando la stessa cosa cambia su due computer vince la modifica più recente. Qui vedi le ultime.
sync-kept-here = Tenuta quella di qui, non di { $device }
sync-kept-there = Tenuta quella di { $device }
profile-switch-body = Sumiya si riavvia con il profilo scelto.

## Components

components-title = Componenti
components-hint = Parti facoltative di Sumiya. Si scaricano solo quando le installi.
component-online = Fonti online
component-online-hint = Serve per usare le estensioni
component-upscaling = Miglioramento delle pagine
component-upscaling-hint = Modelli che rendono più nitide le pagine
component-gpu = Calcolo sulla scheda grafica
component-gpu-hint = Il motore più veloce per la tua scheda
component-ocr = Riconoscimento del testo
component-ocr-hint = Legge le parole dentro le pagine
component-translation = Traduzione
component-translation-hint = Traduce sul computer, senza inviare le pagine
component-panels = Riconoscimento delle vignette
component-panels-hint = Serve per la lettura per vignette
component-dictionary = Dizionario giapponese
component-dictionary-hint = Significato e lettura delle parole
component-installed = Installato
component-missing = Non installato
component-update = Aggiornamento disponibile
component-downloading = Download, { $done } di { $total }
component-verifying = Verifica dei file
component-installing = Installazione
component-ready = { $name } è pronto
component-removed = { $name } è stato rimosso
component-size = Occupa { $size }
component-licence = Licenza { $licence }
component-needed = Per questa funzione serve “{ $name }”
component-install-now = Installa, { $size }
app-update-available = Sumiya { $version } è disponibile
app-update-install = Installa e riavvia
app-update-ready = L’aggiornamento è pronto. Riavvia quando vuoi.
app-update-none = Hai la versione più recente
app-update-notes = Novità di questa versione
component-java = Java
component-java-text = L’ambiente in cui funzionano le estensioni
component-suwayomi = Compatibilità con le estensioni
component-suwayomi-text = Fa funzionare su Windows le estensioni nate per Android, grazie al progetto Suwayomi
component-suwayomi-text-linux = Fa funzionare su Linux le estensioni nate per Android, grazie al progetto Suwayomi
component-bridge = Fonti online
component-bridge-text = Collega Sumiya alle estensioni. Installa anche le parti che servono.
component-directml = DirectML
component-directml-text = Migliora le pagine su qualsiasi scheda grafica recente
component-webgpu = WebGPU
component-webgpu-text = Migliora le pagine su qualsiasi scheda grafica con Vulkan: AMD, Intel, NVIDIA, Apple, Qualcomm
component-onnxruntime = ONNX Runtime
component-onnxruntime-text = Il motore che fa lavorare i modelli
component-tensorrt-rtx = TensorRT per schede RTX
component-tensorrt-rtx-text = Il modo più veloce sulle schede NVIDIA RTX
component-cuda = CUDA
component-cuda-text = Per le schede NVIDIA senza TensorRT
component-cudnn = cuDNN
component-cudnn-text = Librerie di calcolo che servono a CUDA
component-models-manga = Modelli per manga in bianco e nero
component-models-manga-text = MangaJaNai, solo per uso non commerciale
component-models-illustration = Modelli per pagine a colori
component-models-illustration-text = IllustrationJaNai, solo per uso non commerciale
component-needs-nvidia = Serve una scheda NVIDIA
component-needs-gpu = Serve una scheda grafica con DirectX 12
component-needs-gpu-linux = Serve una scheda grafica con Vulkan
component-needs-compute = La scheda NVIDIA è troppo vecchia
component-needs-driver = Serve un driver NVIDIA più recente
component-bundled = Incluso in Sumiya
component-check = Verifica
component-intact = { $count ->
    [one] 1 file controllato, è intatto
   *[other] { NUMBER($count) } file controllati, sono intatti
}
component-damaged = { $count ->
    [one] 1 file danneggiato o mancante
   *[other] { NUMBER($count) } file danneggiati o mancanti
}
component-again = Installa di nuovo
component-leftovers = Download interrotti
component-leftovers-hint = Occupano { $size }. Se li tieni, la prossima installazione riparte da lì.
component-ocr-text = Legge giapponese, cinese, coreano, inglese e italiano sulla scheda grafica
component-translation-text = Traduce tra tutte queste lingue sulla scheda grafica. Le pagine restano sul computer.
component-translation-manga = Traduzione dal giapponese
component-translation-manga-text = Un secondo modello, addestrato sui dialoghi dei manga
component-panels-text = Trova le vignette guardando il disegno
component-cleaning = Pulizia dei disegni
component-cleaning-text = Ricostruisce il disegno dietro le scritte tradotte
component-dictionary-text = JMdict e KANJIDIC2, con i significati in inglese

## Diagnostics

diagnostics-title = Diagnostica
diagnostics-computer = Computer
diagnostics-processor = Processore
diagnostics-cores = { $cores } core, { $threads } thread
diagnostics-memory = Memoria
diagnostics-graphics = Scheda grafica
diagnostics-graphics-memory = Memoria grafica
diagnostics-free = { $free } liberi su { $total }
diagnostics-shared = { $free } disponibili su { $total } condivisi
diagnostics-screen = Schermo
diagnostics-screen-value = { $width } × { $height }, { $rate } Hz, scala { $scale }
diagnostics-hdr = HDR
diagnostics-power = Alimentazione
diagnostics-power-mains = Corrente
diagnostics-power-battery = Batteria al { $charge }
diagnostics-power-saver = Risparmio energetico attivo
diagnostics-network = Rete
diagnostics-online = Collegato
diagnostics-metered = Connessione a consumo
diagnostics-disconnected = Non collegato
diagnostics-program = Sumiya
diagnostics-program-memory = Memoria usata da Sumiya
diagnostics-startup = Avvio completato in { $time } ms
diagnostics-frames = Fluidità
diagnostics-frame-time = Tempo per immagine
diagnostics-cache = Dati pronti
diagnostics-cache-hits = Trovati { $percent } delle volte
diagnostics-queues = Lavori in attesa
diagnostics-database = Archivio dei dati
diagnostics-database-check = Controlla l’archivio
diagnostics-database-ok = L’archivio è integro
diagnostics-database-bad = L’archivio è danneggiato. Ripristina un backup.
diagnostics-database-compact = Compatta l’archivio
diagnostics-extensions = Processi delle estensioni
diagnostics-logs = Registri
diagnostics-open-logs = Apri la cartella dei registri
diagnostics-export = Salva un rapporto
diagnostics-export-hint = Contiene dati tecnici, senza titoli, indirizzi o percorsi
diagnostics-copy = Copia i dati
unit-milliseconds = { $time } ms
diagnostics-not-yet = Ancora nessuna misura
diagnostics-pages-kept = Pagine pronte: { $size } su { $limit }
diagnostics-textures = Memoria grafica
diagnostics-textures-detail = { $count ->
    [one] 1 immagine, limite { $limit }
   *[other] { NUMBER($count) } immagini, limite { $limit }
}
diagnostics-page-turn = Cambio di pagina
diagnostics-slowest = 99 volte su 100 entro { $time }
diagnostics-again = Ricomincia le misure
diagnostics-hits-memory = Pagine già in memoria
diagnostics-hits-disk = Pagine già su disco
diagnostics-ahead = Pagine preparate in anticipo
diagnostics-ahead-value = { $used } usate su { $done }
diagnostics-pool = { $running } in corso su { $threads }, { $waiting } in attesa
diagnostics-pool-cpu = Calcolo
diagnostics-pool-disk = Disco
diagnostics-workers = { $count ->
    [0] Nessuno in funzione
    [one] 1 in funzione
   *[other] { NUMBER($count) } in funzione
}
diagnostics-timings = Durate
diagnostics-count = Volte
diagnostics-median = Di solito
diagnostics-most = 95 su 100
diagnostics-worst = 99 su 100
diagnostics-longest = Massimo
diagnostics-saved = Rapporto salvato
diagnostics-database-size = Dimensione
diagnostics-database-free = Spazio recuperabile
diagnostics-database-rows = Voci principali
diagnostics-database-schema = Versione { $sqlite }, struttura { $schema }
log-only-errors = Errori
log-only-warnings = Avvisi
log-word-error = Errore
log-word-warning = Avviso
log-word-info = Informazione
log-copy = Copia le righe mostrate
log-nothing = Niente da segnalare
log-more = { $count ->
    [one] Mostra 1 altra riga
   *[other] Mostra altre righe, ne restano { NUMBER($count) }
}
metric-ai-ocr = Riconoscimento del testo
metric-ai-translate = Traduzione
metric-db-read = Lettura dal database
metric-db-wait = Attesa del database
metric-db-write = Scrittura nel database
metric-download-page = Download di una pagina
metric-gpu-page = Miglioramento di una pagina
metric-gpu-save = Salvataggio di una pagina migliorata
metric-gpu-session-open = Avvio di un modello
metric-gpu-tile-blend = Unione dei riquadri
metric-gpu-tile-pack = Preparazione di un riquadro
metric-gpu-tile-run = Calcolo di un riquadro
metric-library-cover = Copertina pronta
metric-library-filter = Filtri della libreria
metric-library-query = Lettura della libreria
metric-library-search = Ricerca
metric-net-http = Richiesta di rete
metric-pool-wait = Attesa di un lavoro
metric-reader-archive-index = Apertura di un archivio
metric-reader-archive-read = Lettura da un archivio
metric-reader-decode = Decodifica di una pagina
metric-reader-page-ready = Pagina pronta
metric-reader-page-turn = Cambio di pagina
metric-render-frame = Disegno della finestra
metric-render-prepare = Adattamento alla dimensione
metric-render-upload = Invio alla scheda grafica
metric-source-request = Risposta di una fonte
metric-source-worker-start = Avvio di un’estensione

## Notifications

notify-new-chapters = { $count ->
    [one] Nuovo capitolo
   *[other] { NUMBER($count) } nuovi capitoli
}
notify-new-chapters-title = { $title }
notify-new-chapters-many = { $titles } e altri { $count }
notify-heading-releases = Nuovi capitoli
notify-heading-downloads = Download
notify-open = Apri
notify-read = Leggi
notify-download = Scarica
notify-mark-read = Segna come letto
notify-pause = Pausa
notify-downloading = Download dei capitoli
notify-download-done = { $count ->
    [one] 1 capitolo scaricato
   *[other] { NUMBER($count) } capitoli scaricati
}
notify-download-failed = { $count ->
    [one] 1 capitolo non scaricato
   *[other] { NUMBER($count) } capitoli non scaricati
}
notify-update-failed = Controllo dei nuovi capitoli non riuscito
notify-extension-updates = { $count ->
    [one] 1 estensione da aggiornare
   *[other] { NUMBER($count) } estensioni da aggiornare
}
notify-off-in-windows = Le notifiche di Sumiya sono spente nelle impostazioni di Windows
notify-off-in-windows-linux = Le notifiche di Sumiya sono spente nelle impostazioni del desktop
notify-open-windows-settings = Apri le impostazioni di Windows
notify-open-windows-settings-linux = Apri le impostazioni del desktop

## Taskbar, tray and Explorer

jump-recent = Letti di recente
jump-resume = Riprendi l’ultima lettura
jump-library = Libreria
jump-downloads = Download
tray-open = Apri Sumiya
tray-pause = Metti in pausa i download
tray-resume = Riprendi i download
tray-quit = Esci
tray-hint = Sumiya resta attivo nell’area di notifica
badge-updates = { $count ->
    [one] 1 nuovo capitolo
   *[other] { NUMBER($count) } nuovi capitoli
}
explorer-title = Esplora file
explorer-title-linux = Gestore dei file
explorer-files = Apri i fumetti con Sumiya
explorer-files-hint = Aggiunge Sumiya ad “Apri con” per CBZ, CBR, CB7, CBT ed EPUB. Il programma predefinito non cambia.
explorer-folders = Voce nel menu delle cartelle
explorer-folders-hint = Aggiunge “Apri con Sumiya” al tasto destro sulle cartelle
explorer-thumbnails = Copertine al posto delle icone
explorer-thumbnails-hint = Mostra la prima pagina dei fumetti nelle cartelle di Windows
explorer-thumbnails-hint-linux = Mostra la prima pagina dei fumetti nelle cartelle del gestore dei file
explorer-other-copy = Registrato da un’altra copia di Sumiya in { $path }
explorer-open-with = Apri con Sumiya
explorer-file-kind = Fumetto { $kind }
explorer-description = Legge fumetti dal computer e dalle fonti online
explorer-default-apps = Scegli il programma predefinito
tray-downloading = { $count ->
    [one] Un capitolo da scaricare
   *[other] { $count } capitoli da scaricare
}
presence-reading = Sta leggendo
discord-now = Adesso
discord-on = Attivo
discord-hidden = Non visibile
discord-off = Lo stato è spento
discord-incognito = In incognito non si mostra niente
discord-ready = Comparirà quando apri un capitolo
discord-shown = I tuoi contatti vedono che stai leggendo
discord-absent = Discord non è aperto su questo computer. Sumiya riprova ogni tanto
discord-refused = Discord ha rifiutato lo stato. Prova a riavviarlo
sign-in-page-title = Sumiya
sign-in-page-done = Accesso riuscito. Puoi chiudere questa pagina e tornare a Sumiya.
sign-in-page-failed = Accesso non riuscito. Torna a Sumiya e riprova.
explorer-links = Collegamenti a Sumiya
explorer-links-linux = Menu delle applicazioni e collegamenti
explorer-links-hint = Permette a notifiche e browser di aprire un titolo o un capitolo
explorer-links-hint-linux = Aggiunge Sumiya e la sua icona al menu, e permette ai browser di aprire un titolo o un capitolo

## Dialogs

dialog-remove-title = Togliere “{ $title }” dalla libreria?
dialog-remove-title-body = I capitoli scaricati restano sul computer.
dialog-remove-titles = { $count ->
    [one] Togliere 1 titolo dalla libreria?
   *[other] Togliere { NUMBER($count) } titoli dalla libreria?
}
dialog-remove-files = Elimina anche i capitoli scaricati
dialog-delete-chapters = { $count ->
    [one] Eliminare 1 capitolo scaricato?
   *[other] Eliminare { NUMBER($count) } capitoli scaricati?
}
dialog-delete-chapters-body = Potrai scaricarli di nuovo finché la fonte li offre.
dialog-queue-unread = Scaricare i capitoli non letti?
dialog-queue-unread-body = { $count ->
    [one] Un capitolo si aggiunge alla coda.
   *[other] { NUMBER($count) } capitoli si aggiungono alla coda.
}
dialog-migrate = Passare a { $source }?
dialog-migrate-body = Categorie, voto, note e capitoli letti passano alla nuova fonte. Il titolo attuale esce dalla libreria.
dialog-install-extension = Installare “{ $name }”?
dialog-install-extension-body = L’estensione esegue codice sul computer con i tuoi permessi. Controlla che l’impronta sia quella dell’editore.
dialog-remove-extension = Rimuovere “{ $name }”?
dialog-remove-extension-body = I titoli e i capitoli scaricati restano.
dialog-remove-repository = Rimuovere il repository “{ $name }”?
dialog-remove-repository-body = Le estensioni installate restano, senza altri aggiornamenti.
dialog-remove-folder = Smettere di seguire questa cartella?
dialog-remove-folder-body = I suoi titoli escono dalla libreria. I file non vengono toccati.
dialog-delete-collection = Eliminare la raccolta “{ $name }”?
dialog-delete-category = Eliminare la categoria “{ $name }”?
dialog-delete-tag = Eliminare l’etichetta “{ $name }”?
dialog-delete-group-body = I titoli restano in libreria.
dialog-clear-history = Cancellare la cronologia?
dialog-clear-history-body = I capitoli letti restano segnati come letti.
dialog-clear-statistics = Cancellare le statistiche?
dialog-clear-statistics-body = Tempi e sessioni di lettura vengono eliminati per sempre.
dialog-delete-profile = Eliminare il profilo “{ $name }”?
dialog-delete-profile-body = Libreria, cronologia e capitoli scaricati di questo profilo vengono eliminati per sempre.
dialog-restore-backup = Sostituire i dati attuali?
dialog-restore-backup-body = Prima viene creato un backup, così puoi tornare indietro.
dialog-remove-component = Rimuovere “{ $name }”?
dialog-remove-component-body = Si liberano { $size }. Puoi installarlo di nuovo quando vuoi.
dialog-reset-settings = Ripristinare le impostazioni predefinite?
dialog-reset-settings-body = Libreria e letture non cambiano.
dialog-quit-downloads = Uscire con dei download in corso?
dialog-quit-downloads-body = Riprenderanno al prossimo avvio.
dialog-challenge = Il sito chiede una verifica
dialog-challenge-body = Si apre una finestra del browser. Completa la verifica e chiudila per continuare.
dialog-cookies = Condividere i cookie con l’estensione?
dialog-cookies-body = Servono a { $site } per riconoscere che hai completato la verifica.
dialog-remove-files-size = { $count ->
    [one] 1 capitolo, { $size }
   *[other] { NUMBER($count) } capitoli, { $size }
}
dialog-cancel-downloads = { $count ->
    [one] Togliere 1 capitolo dalla coda?
   *[other] Togliere { NUMBER($count) } capitoli dalla coda?
}
dialog-cancel-downloads-body = Le pagine già arrivate restano per un po’, così riprendere costa poco.
dialog-remove-component-body-short = Si liberano { $size }.
dialog-move-downloads = Spostare anche i capitoli già scaricati?
dialog-move-downloads-body = { $count ->
    [one] 1 capitolo, { $size }. Se dici di no resta dov’è e si legge lo stesso.
   *[other] { NUMBER($count) } capitoli, { $size }. Se dici di no restano dove sono e si leggono lo stesso.
}
dialog-move-downloads-yes = Sposta
dialog-clear-searches = Cancellare le ricerche recenti?
dialog-clear-recent = Cancellare i file recenti?
dialog-forget-missing = { $count ->
    [one] Togliere 1 file mancante?
   *[other] Togliere { NUMBER($count) } file mancanti?
}
dialog-forget-missing-body = Escono dalla libreria insieme ai loro progressi. Se il disco è solo scollegato, ricollegalo e controlla di nuovo le cartelle.

## Empty states

empty-library = La libreria è vuota
empty-library-hint = Apri un file, aggiungi una cartella o cerca un titolo nelle fonti
empty-library-filter = Nessun titolo con questi filtri
empty-home = Qui troverai le tue letture
empty-home-hint = Inizia aprendo un fumetto
empty-updates = Nessuna novità
empty-updates-hint = I nuovi capitoli dei titoli in libreria compaiono qui
empty-history = Nessuna lettura
empty-history-hint = I capitoli che apri compaiono qui
empty-marks = Nessun segnalibro
empty-marks-hint = Aggiungine uno durante la lettura
empty-collections = Nessuna raccolta
empty-collections-hint = Riunisci i titoli a mano o lascia fare alle regole
empty-collection = Questa raccolta è vuota
empty-search = Nessun risultato
empty-search-hint = Prova con un titolo più corto o in un’altra lingua
empty-sources = Nessuna fonte installata
empty-sources-hint = Le fonti arrivano dalle estensioni
empty-source = Questa fonte non ha restituito titoli
empty-extensions = Nessun repository
empty-extensions-hint = Aggiungi l’indirizzo di un repository per vedere le estensioni
empty-extensions-filter = Nessuna estensione trovata
empty-downloads = Nessun download
empty-downloads-hint = Scarica un capitolo per leggerlo senza rete
empty-chapters = Nessun capitolo
empty-chapters-filter = Nessun capitolo con questi filtri
empty-statistics = Ancora nessun dato
empty-statistics-hint = Le statistiche si riempiono mentre leggi
empty-offline = Sei offline
empty-offline-hint = I capitoli scaricati si leggono lo stesso
empty-discover = Suggerimenti non disponibili
empty-home-library = Inizia un titolo della libreria e lo ritroverai qui
empty-collection-hint = Trascina qui i titoli dalla libreria, oppure usa il loro menu
empty-collection-smart-hint = Nessun titolo rispetta le sue regole per ora
empty-marks-filter = Nessun segnalibro corrisponde
empty-statistics-more = Tempo, pagine e abitudini compaiono qui mentre leggi. I dati restano su questo computer.
empty-source-hint = Il sito ha risposto con un elenco vuoto. Riprova, oppure controlla le preferenze della fonte.

## First start

welcome-title = Benvenuto in Sumiya
welcome-body = Un posto solo per i fumetti sul computer e per quelli online
welcome-language = Scegli la lingua
welcome-theme = Scegli l’aspetto
welcome-folder = Dove sono i tuoi fumetti?
welcome-folder-hint = Aggiungi una cartella. I file restano dove sono.
welcome-sources = Vuoi leggere anche online?
welcome-sources-hint = Serve un componente da scaricare e un repository di estensioni scelto da te
welcome-upscaling = Vuoi pagine più nitide?
welcome-upscaling-hint = La scheda grafica può migliorare le immagini mentre leggi. I modelli occupano { $size }.
welcome-import = Hai un backup?
welcome-import-hint = Puoi importare quelli di Sumiya e di Mihon
welcome-later = Potrai cambiare tutto dalle impostazioni
welcome-start = Inizia
welcome-file-hint = Leggi subito un fumetto. Resta nella cronologia, non in libreria.
welcome-repository = Aggiungi un repository di estensioni
welcome-drop = Puoi anche trascinare file e cartelle in questa finestra

## Messages

notice-title-added = “{ $title }” è in libreria
notice-title-removed = “{ $title }” è uscito dalla libreria
notice-marked-read = { $count ->
    [one] 1 capitolo segnato come letto
   *[other] { NUMBER($count) } capitoli segnati come letti
}
notice-marked-unread = { $count ->
    [one] 1 capitolo segnato come da leggere
   *[other] { NUMBER($count) } capitoli segnati come da leggere
}
notice-deleted-chapters = { $count ->
    [one] 1 capitolo eliminato, { $size } liberati
   *[other] { NUMBER($count) } capitoli eliminati, { $size } liberati
}
notice-exported = Esportato in { $path }
notice-extension-installed = “{ $name }” è installata
notice-offline = Rete non disponibile
notice-online = Rete di nuovo disponibile
notice-controller-connected = Controller collegato
notice-controller-disconnected = Controller scollegato
notice-controller-battery = Il controller è quasi scarico
notice-download-space = Download in pausa, il disco è quasi pieno
notice-extension-restored = “{ $name }” è tornata alla versione precedente perché la nuova non si avvia
notice-extensions-updated = { $count ->
    [one] 1 estensione aggiornata
   *[other] { NUMBER($count) } estensioni aggiornate
}
notice-titles-set = { $count ->
    [one] 1 titolo: { $value }
   *[other] { NUMBER($count) } titoli: { $value }
}
notice-titles-changed = { $count ->
    [one] 1 titolo modificato
   *[other] { NUMBER($count) } titoli modificati
}
notice-titles-pinned = { $count ->
    [one] 1 titolo fissato in alto
   *[other] { NUMBER($count) } titoli fissati in alto
}
notice-titles-unpinned = { $count ->
    [one] 1 titolo non è più fissato
   *[other] { NUMBER($count) } titoli non sono più fissati
}
notice-titles-added = { $count ->
    [one] 1 titolo aggiunto alla libreria
   *[other] { NUMBER($count) } titoli aggiunti alla libreria
}
notice-titles-removed = { $count ->
    [one] 1 titolo tolto dalla libreria
   *[other] { NUMBER($count) } titoli tolti dalla libreria
}
notice-titles-read = { $count ->
    [one] 1 titolo segnato come letto
   *[other] { NUMBER($count) } titoli segnati come letti
}
notice-titles-unread = { $count ->
    [one] 1 titolo segnato come da leggere
   *[other] { NUMBER($count) } titoli segnati come da leggere
}
notice-order-changed = Ordine cambiato
notice-collection-created = Raccolta creata
notice-collection-saved = Raccolta salvata
notice-deleted = “{ $name }” è stata eliminata
notice-marks-removed = { $count ->
    [one] 1 segnalibro tolto
   *[other] { NUMBER($count) } segnalibri tolti
}
notice-editions-joined = Edizioni collegate
notice-edition-parted = Edizione scollegata
notice-editions-kept = { $count ->
    [one] Tenuta una sola edizione, 1 tolta dalla libreria
   *[other] Tenuta una sola edizione, { NUMBER($count) } tolte dalla libreria
}
notice-cover-changed = Copertina cambiata
notice-no-image-copied = Negli appunti non c’è un’immagine

## Errors

# One for every kind of error; a more specific message replaces it where there is one.
error-title = Qualcosa non ha funzionato
error-details = Dettagli tecnici
error-cancelled = Operazione annullata
error-timeout = Nessuna risposta entro il tempo previsto. Riprova tra poco.
error-network = Il sito non risponde come previsto. Riprova tra poco.
error-offline = Serve una connessione. Controlla la rete o la modalità offline.
error-challenge = Il sito chiede una verifica nel browser
error-rate-limited = Troppe richieste al sito. Riprova tra qualche minuto.
error-auth = L’accesso non è valido o è scaduto. Accedi di nuovo.
error-not-found = Contenuto non trovato
error-unsupported = Operazione non disponibile qui
error-invalid = I dati inseriti non sono validi
error-corrupt = I dati sono danneggiati
error-conflict = Qualcos’altro ha modificato gli stessi dati. Riprova.
error-storage = Impossibile leggere o scrivere un file. Controlla lo spazio libero.
error-database = Impossibile aggiornare l’archivio dei dati
error-gpu = La scheda grafica non ha completato l’operazione
error-worker = Un processo di Sumiya si è fermato. Riprova.
error-load = L’estensione non si avvia. Aggiornala o installala di nuovo.
error-component = Prima installa il componente necessario
error-permission = Windows non permette questa operazione
error-permission-linux = Il sistema non permette questa operazione
error-integrity = Il file non corrisponde a quello pubblicato e non è stato usato
error-busy = Sumiya è occupato. Riprova tra poco.
error-internal = Errore imprevisto. I dettagli sono nel registro.
error-library-folder = Impossibile leggere la cartella { $path }
error-archive-damaged = Il file è danneggiato o incompleto
error-archive-method = Il file usa una compressione o una protezione che Sumiya non legge
error-archive-volume = Serve la parte { $number } di questo archivio, nella stessa cartella
error-book-changed = Il file è cambiato durante la lettura. Aprilo di nuovo.
error-book-missing = Il file non c’è più. È stato spostato o eliminato.
error-book-too-many = Il file contiene troppe pagine
error-book-unreachable = Il disco o la rete con questo file non è raggiungibile
error-page-damaged = L’immagine di questa pagina è danneggiata
error-page-dimensions = L’immagine di questa pagina è troppo grande
error-page-format = Il formato di questa immagine non è supportato
error-codec-missing = Per questa immagine Windows ha bisogno di un’estensione dal Microsoft Store
error-codec-missing-linux = Per questa immagine serve la libreria libheif con i suoi decodificatori. Installala dalla tua distribuzione.
error-keyring = Il portachiavi del desktop è chiuso o non è attivo. Sbloccalo e riprova.
error-chapter-changed = La fonte ha cambiato le pagine di questo capitolo. Scaricalo di nuovo.
error-download-place = Impossibile usare la cartella dei download. Scegline un’altra.
error-download-space = Spazio insufficiente sul disco dei download
error-name-empty = Serve un nome
error-name-taken = “{ $name }” esiste già
error-shell-other-copy = Già registrato da un’altra copia di Sumiya in { $path }. Rimuovilo da quella copia.
error-shell-path = Sumiya è in una cartella con caratteri che Windows non accetta qui. Spostalo e riprova.
error-shell-path-linux = Sumiya è in una cartella con caratteri che il desktop non accetta qui. Spostalo e riprova.
error-archive-encrypted = Il file è protetto da password e Sumiya non può aprirlo
error-book-empty = Nessuna immagine in questo file
error-book-format = Sumiya non legge i file come “{ $name }”
error-book-series = Questa cartella contiene più volumi. Aggiungila alle cartelle della libreria.
error-epub-text = Questo libro è fatto di testo. Sumiya legge solo libri a immagini.
error-page-missing = La pagina { $page } non c’è
error-page-too-large = Questa pagina occupa { $mib } MB, più di quanto Sumiya possa aprire
error-page-too-tall = Questa pagina è troppo grande per essere ingrandita. Resta com’è.
error-file-exists = Esiste già un file in { $path }
error-library-unreachable = La cartella { $path } non è raggiungibile. I suoi titoli restano in libreria.
error-library-watch = Impossibile seguire le modifiche a una cartella. Usa il controllo manuale.
error-chapter-empty = La fonte non ha pagine per questo capitolo
error-extension-altered = I file dell’estensione sono stati modificati. Installala di nuovo.
error-extension-busy = Un’altra finestra sta usando questa estensione. Riprova tra poco.
error-extension-signature = La firma dell’estensione non è valida e l’estensione non è stata avviata
error-rate-limited-for = { $seconds ->
    [one] Il sito chiede di aspettare 1 secondo
   *[other] Il sito chiede di aspettare { $seconds } secondi
}
error-source-answer = L’estensione non ha capito la risposta del sito. Prova ad aggiornarla.
error-source-browser = Questa fonte richiede un browser integrato che Sumiya non offre
error-source-down = Il sito ha un problema (codice { $status }). Riprova più tardi.
error-source-gone = Questa pagina non esiste più sul sito
error-source-incompatible = Questa estensione non è compatibile con Sumiya. Cerca un aggiornamento.
error-source-login = Il sito chiede di accedere. Controlla le preferenze della fonte.
error-source-message = Messaggio della fonte: { $message }
error-source-missing = La fonte non fa più parte dell’estensione
error-source-refused = Il sito ha rifiutato la richiesta (codice { $status })
error-source-status = Il sito ha risposto con il codice { $status }
error-gpu-component = Per usare { $provider } installa prima il suo componente
error-gpu-driver = Il driver della scheda grafica è troppo vecchio. Hai la versione { $driver }, serve almeno la { $needed }.
error-gpu-failed = { $provider } non funziona su questa scheda grafica
error-gpu-memory = Memoria grafica insufficiente. Chiudi altri programmi o scegli una qualità più bassa.
error-gpu-none = Nessuna scheda grafica compatibile con DirectX 12
error-gpu-none-linux = Nessuna scheda grafica con Vulkan
error-gpu-provider = { $provider } non è compatibile con questa scheda grafica
error-models-missing = Il modello { $model } non è installato
error-tracking-client = Registra un’applicazione sul sito del servizio con l’indirizzo { $address }, poi inserisci qui il suo identificativo
error-tracking-code = Il testo incollato non contiene un codice di accesso
error-tracking-login = Accesso scaduto. Collega di nuovo il servizio.
error-tracking-port = L’accesso usa la porta { $port }, occupata da un altro programma. Chiudilo e riprova.
error-tracking-refused = Il servizio ha rifiutato l’accesso. Controlla l’identificativo e il codice segreto.
error-tracking-state = La risposta non corrisponde all’accesso avviato da Sumiya. Ricomincia.
error-tracking-token-wanted = Serve anche il codice segreto dell’applicazione
error-file-missing = Impossibile trovare { $path }
error-model-refused = Il modello { $model } non può essere usato con questa scheda grafica
error-root-nested = Questa cartella è già compresa in { $path }
error-catalogue-busy = { $seconds ->
    [one] AniList chiede di aspettare 1 secondo
   *[other] AniList chiede di aspettare { $seconds } secondi
}
error-catalogue-down = AniList non risponde. Riprova più tardi.
error-catalogue-off = Le richieste automatiche ai cataloghi pubblici sono spente nelle impostazioni
error-shell-thumbnails = Windows non mostra le copertine su questo computer. Nessuna modifica è rimasta.
error-shell-thumbnails-linux = Questo desktop non mostra le copertine fatte da Sumiya. Nessuna modifica è rimasta.
error-component-in-use = Il componente è in uso. Riavvia Sumiya e riprova.
error-component-needed = Un altro componente installato ne ha bisogno. Rimuovi prima quello.
error-disk-space = Servono { BYTES($needed) } e sul disco ne restano { BYTES($free) }
error-download-damaged = Il file scaricato è danneggiato ed è stato eliminato. Riprova.
error-package-unavailable = Questo componente non è disponibile per questa versione di Sumiya
error-no-previous-version = Non c’è una versione precedente a cui tornare
error-update-folder = Sumiya non può scrivere nella propria cartella. Spostala in un posto scrivibile e riprova.
error-update-swap = Aggiornamento non riuscito. È rimasta la versione attuale.
error-update-unsigned = Questa copia di Sumiya non può verificare gli aggiornamenti
error-signature = La firma non è valida e il contenuto non è stato usato
error-repository-format = Questo indirizzo non contiene un repository di estensioni leggibile
error-repository-key = Il repository usa una firma diversa da quella che hai autorizzato. Rimuovilo e aggiungilo di nuovo solo se conosci il motivo.
error-repository-used = { $count ->
    [one] 1 estensione installata viene da questo repository. Rimuovila prima.
   *[other] { NUMBER($count) } estensioni installate vengono da questo repository. Rimuovile prima.
}
error-extension-conflict = La fonte { $name } è già offerta da un’altra estensione installata
error-extension-disabled = L’estensione di questa fonte è disattivata
error-extension-library = L’estensione richiede la versione { $version } dell’interfaccia, che Sumiya non supporta
error-extension-missing = Il repository non contiene più questa estensione
error-extension-owner = Questa estensione è già installata da un altro repository
error-webview-empty = Il sito non ha salvato nessun cookie. Completa la verifica prima di chiudere la finestra.
error-webview-missing = Serve Microsoft Edge WebView2. Installalo dal sito di Microsoft.
error-webview-missing-linux = Serve la libreria WebKitGTK 4.1. Installala dalla tua distribuzione.
error-sync-folder = La cartella { $path } non è raggiungibile. Controlla che il disco sia collegato.
error-sync-insecure = L’indirizzo deve iniziare con https, altrimenti la password viaggerebbe in chiaro
error-sync-login = Nome utente o password non accettati
error-sync-passphrase = La frase segreta manca o non è giusta
error-sync-plain = I dati in questa posizione non sono cifrati. Togli la frase segreta o scegli un’altra posizione.
error-no-counterpart = Questo capitolo non si trova nell’altra edizione
error-backup-damaged = Il backup è danneggiato e non è stato usato
error-backup-format = Questo file non è un backup di Sumiya o di Mihon
error-backup-newer = Il backup viene da una versione più recente. Aggiorna Sumiya e riprova.
error-profile-name = Esiste già un profilo con questo nome
error-profile-open = Non puoi eliminare il profilo in uso. Passa prima a un altro.
error-source-this-computer = Questa estensione cerca un server su questo computer. Puoi consentirglielo dalla sua scheda tra le estensioni.
error-text-component = Per leggere il testo installa “Riconoscimento del testo” dai componenti
error-translation-component = Per tradurre installa “Traduzione” dai componenti
error-translation-provider = La traduzione funziona con DirectML o CUDA. Installane uno dai componenti.
error-translation-provider-linux = La traduzione funziona con WebGPU o CUDA. Installane uno dai componenti.
error-translation-memory = La traduzione richiede una scheda grafica con almeno 5 GB di memoria
error-panels-component = Per trovare le vignette installa il componente dedicato
error-dictionary-component = Per cercare le parole installa il dizionario dai componenti

## About

about-title = Informazioni su Sumiya
about-version = Versione { $version }
about-licences = Licenze
about-licences-hint = I progetti liberi usati da Sumiya
about-data-folder = Cartella dei dati
about-content = Sumiya non contiene e non distribuisce opere. Rispetta i diritti degli autori.
about-packages = Tutti i pacchetti
about-packages-search = Cerca un pacchetto o una licenza
about-work-rune = Disegna l’interfaccia
about-work-inter = Il carattere dei testi
about-work-sqlite = Conserva la libreria
