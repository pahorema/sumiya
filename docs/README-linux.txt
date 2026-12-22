Sumiya
======

Manga reader for 64-bit Linux, on Wayland or X11.

STARTING
  Extract the whole folder wherever you like and open "sumiya".
  Your data goes to the "data" folder beside the program. To use
  ~/.local/share/sumiya instead, delete portable.flag.
  Settings, Desktop puts Sumiya in the menu of applications, opens comics with it and
  shows covers in the file manager.

WHAT IT NEEDS
  glibc 2.35 or later. The rest is optional, and most desktops have it: a graphics driver
  with Vulkan 1.1 to enhance pages, libheif for AVIF and HEIC pictures, WebKitGTK 4.1 for
  the window in which you pass the check of a site by hand, a keyring for the passwords,
  a font with the letters you read.

WHAT WORKS AT ONCE
  Folders, pictures, CBZ, CBR, CB7, CBT and EPUB. No account and no network needed.

WHAT CAN BE ADDED
  Online sources, page enhancement, text recognition and translation are optional parts,
  installed from Settings, Components.

FROM THE TERMINAL
  ./sumiya --help

Licences are in the "licenses" folder. Sumiya contains no comics and distributes none.
