//! The library as Windows uses it.
#![cfg(windows)]
use std::{
    ffi::c_void,
    io::Write as _,
    path::{Path, PathBuf},
};
use sumiya_thumbnails::ComicThumbnail;
use windows::{
    Win32::{
        Foundation::{E_POINTER, HMODULE},
        Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW, HBITMAP},
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, IClassFactory, STGM_READ},
            LibraryLoader::{GetProcAddress, LoadLibraryW},
        },
        UI::Shell::{
            IShellItemImageFactory, IThumbnailProvider, PropertiesSystem::IInitializeWithStream,
            SHCreateItemFromParsingName, SHCreateStreamOnFileEx, SIIGBF_THUMBNAILONLY,
            WTS_ALPHATYPE, WTSAT_ARGB, WTSAT_RGB,
        },
    },
    core::{GUID, HRESULT, HSTRING, IUnknown, Interface, s},
};

const CLASS: GUID = GUID::from_u128(0x6c1e0b1f_7f0b_4b8b_9c55_5b0e6d7a5a31);
const RED: [u8; 4] = [200, 30, 20, 255];

/// Without an alpha channel when the colour does not need one.
fn page(color: [u8; 4]) -> Vec<u8> {
    let picture =
        image::DynamicImage::from(image::RgbaImage::from_pixel(400, 600, image::Rgba(color)));
    let picture = if color[3] == 255 {
        picture.to_rgb8().into()
    } else {
        picture
    };
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}
fn comic(path: &Path, first: [u8; 4]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    // Out of order on purpose: the cover is the first by name.
    for (name, color) in [
        ("10.png", [0, 0, 0, 255]),
        ("2.png", [9, 9, 9, 255]),
        ("1.png", first),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&page(color)).unwrap();
    }
    zip.finish().unwrap();
}
fn setup() {
    // SAFETY: once per thread, never undone in a test.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}
/// Size of a bitmap and its middle pixel: blue, green, red, alpha.
fn look(bitmap: HBITMAP) -> ((i32, i32), [u8; 4]) {
    let mut about = BITMAP::default();
    // SAFETY: a bitmap with its own memory, read inside its bounds, then given back.
    unsafe {
        let size = size_of::<BITMAP>() as i32;
        assert_eq!(
            GetObjectW(bitmap.into(), size, Some((&raw mut about).cast())),
            size
        );
        assert_eq!(
            (about.bmBitsPixel, about.bmWidthBytes),
            (32, about.bmWidth * 4)
        );
        let at = (about.bmHeight / 2 * about.bmWidth + about.bmWidth / 2) as usize * 4;
        let pixel = about
            .bmBits
            .cast::<u8>()
            .add(at)
            .cast::<[u8; 4]>()
            .read_unaligned();
        assert!(DeleteObject(bitmap.into()).as_bool());
        ((about.bmWidth, about.bmHeight), pixel)
    }
}
fn thumbnail(
    provider: &IUnknown,
    file: &Path,
    side: u32,
) -> windows::core::Result<((i32, i32), [u8; 4], WTS_ALPHATYPE)> {
    let (mut bitmap, mut alpha) = (HBITMAP::default(), WTS_ALPHATYPE::default());
    // SAFETY: interfaces and results are live for the calls.
    unsafe {
        let stream = SHCreateStreamOnFileEx(&HSTRING::from(file), STGM_READ.0, 0, false, None)?;
        provider
            .cast::<IInitializeWithStream>()?
            .Initialize(&stream, STGM_READ.0)?;
        provider
            .cast::<IThumbnailProvider>()?
            .GetThumbnail(side, &mut bitmap, &mut alpha)?;
    }
    let (size, pixel) = look(bitmap);
    Ok((size, pixel, alpha))
}

#[test]
fn the_object_draws_the_cover() {
    setup();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Città 1.cbz");
    comic(&file, RED);
    let new = || -> IUnknown { ComicThumbnail::default().into() };
    let (size, pixel, alpha) = thumbnail(&new(), &file, 256).unwrap();
    assert_eq!(
        (size, pixel, alpha),
        ((171, 256), [20, 30, 200, 255], WTSAT_RGB)
    );
    // Half transparent: colours come multiplied.
    comic(&file, [200, 100, 50, 128]);
    let (_, pixel, alpha) = thumbnail(&new(), &file, 96).unwrap();
    assert_eq!(alpha, WTSAT_ARGB);
    assert!(
        pixel[3] == 128 && pixel[2].abs_diff(100) <= 1 && pixel[0].abs_diff(25) <= 1,
        "{pixel:?}"
    );

    // SAFETY: calls in the wrong order and without a place for the result.
    unsafe {
        let provider: IThumbnailProvider = new().cast().unwrap();
        let (mut bitmap, mut alpha) = (HBITMAP::default(), WTS_ALPHATYPE::default());
        assert!(
            provider.GetThumbnail(96, &mut bitmap, &mut alpha).is_err(),
            "no stream yet"
        );
        let e = provider
            .GetThumbnail(96, std::ptr::null_mut(), &mut alpha)
            .unwrap_err();
        assert_eq!(e.code(), E_POINTER);
    }
}

#[test]
fn damaged_files_get_no_cover_and_do_no_harm() {
    setup();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.cbz");
    comic(&file, RED);
    let good = std::fs::read(&file).unwrap();
    let new = || -> IUnknown { ComicThumbnail::default().into() };
    let mut cases = vec![
        Vec::new(),
        b"PK\x03\x04".to_vec(),
        vec![0xff; 5000],
        good[..good.len() / 2].to_vec(),
    ];
    // One byte wrong at a time, all over the file.
    for at in (0..good.len()).step_by(good.len() / 150) {
        let mut broken = good.clone();
        broken[at] ^= 0x5a;
        cases.push(broken);
    }
    let mut failures = 0;
    for bytes in cases {
        std::fs::write(&file, bytes).unwrap();
        failures += u32::from(thumbnail(&new(), &file, 96).is_err());
    }
    assert!(failures >= 4);
}

/// The library Cargo built last: beside the tests, or in a folder of its own near theirs.
fn library() -> PathBuf {
    const NAME: &str = "sumiya_thumbnails.dll";
    let tests = std::env::current_exe().unwrap();
    let near = tests.ancestors().skip(1).take(4).flat_map(|dir| {
        let inside = std::fs::read_dir(dir).into_iter().flatten().flatten();
        let inside = inside.map(|e| e.path().join("out").join(NAME));
        inside.chain([dir.join(NAME)]).collect::<Vec<_>>()
    });
    near.filter_map(|file| Some((file.metadata().ok()?.modified().ok()?, file)))
        .max()
        .expect("sumiya_thumbnails.dll was not built")
        .1
}

#[test]
fn the_library_offers_its_class_only() {
    setup();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.cbz");
    comic(&file, RED);
    type GetClass =
        unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
    // SAFETY: the functions have the signatures COM prescribes; the library stays loaded.
    unsafe {
        let module: HMODULE = LoadLibraryW(&HSTRING::from(library().as_path())).unwrap();
        let get: GetClass =
            std::mem::transmute(GetProcAddress(module, s!("DllGetClassObject")).unwrap());
        assert!(GetProcAddress(module, s!("DllCanUnloadNow")).is_some());
        let mut raw = std::ptr::null_mut();
        assert!(get(&GUID::zeroed(), &IClassFactory::IID, &mut raw).is_err() && raw.is_null());
        assert_eq!(
            get(&CLASS, &IClassFactory::IID, std::ptr::null_mut()),
            E_POINTER
        );
        get(&CLASS, &IClassFactory::IID, &mut raw).ok().unwrap();
        let factory = IClassFactory::from_raw(raw);
        let provider: IUnknown = factory.CreateInstance(None).unwrap();
        assert_eq!(
            thumbnail(&provider, &file, 256).unwrap().1,
            [20, 30, 200, 255]
        );
    }
}

/// Registers the class for a file type nobody else has, asks Windows for the picture as
/// Explorer does, and takes everything away.
fn through_windows(isolated: bool) -> windows::core::Result<((i32, i32), [u8; 4])> {
    setup();
    let ext = format!("sumiyatest{}{}", std::process::id(), u8::from(isolated));
    let shell = sumiya_platform::Shell::new(std::env::current_exe().unwrap());
    let library = library();
    let before = shell.thumbnails(&library);
    assert_eq!(
        before,
        sumiya_platform::Registered::No,
        "leave a real registration alone"
    );
    struct Undo<'a>(&'a sumiya_platform::Shell, &'a Path, &'a str);
    impl Drop for Undo<'_> {
        fn drop(&mut self) {
            let class = format!(
                r"Software\Classes\CLSID\{}",
                sumiya_platform::THUMBNAIL_CLASS
            );
            // Ours to remove, and unknown to the registration.
            let _ = windows_registry::CURRENT_USER
                .create(class)
                .and_then(|key| key.remove_value("DisableProcessIsolation"));
            self.0.try_thumbnails(self.1, self.2, true, false).unwrap();
        }
    }
    let _undo = Undo(&shell, &library, &ext);
    shell
        .try_thumbnails(&library, &ext, isolated, true)
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(format!("prova.{ext}"));
    comic(&file, RED);
    let started = std::time::Instant::now();
    // SAFETY: COM calls with live arguments; the bitmap is read and given back by `look`.
    let seen = unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(file.as_path()), None)?;
        let side = windows::Win32::Foundation::SIZE { cx: 256, cy: 256 };
        look(item.GetImage(side, SIIGBF_THUMBNAILONLY)?)
    };
    println!("{seen:?} in {:?}", started.elapsed());
    Ok(seen)
}
#[test]
#[ignore = "registers a made-up file type for the current user while it runs"]
fn windows_shows_the_cover() {
    assert_eq!(
        through_windows(false).unwrap(),
        ((171, 256), [20, 30, 200, 255])
    );
}
/// The way a release registers. Fails where COM starts no program registered by a single
/// user, which `Shell::register_thumbnails` finds out by itself.
#[test]
#[ignore = "needs a Windows that starts programs registered for one user"]
fn windows_shows_the_cover_from_a_process_of_its_own() {
    assert_eq!(
        through_windows(true).unwrap(),
        ((171, 256), [20, 30, 200, 255])
    );
}
/// The real registration, for the real types: either covers come, or nothing stays.
#[test]
#[ignore = "registers comic covers for the current user while it runs"]
fn registering_tells_the_truth() {
    use sumiya_platform::{Registered, Shell};
    let shell = Shell::new(std::env::current_exe().unwrap());
    let library = library();
    assert_eq!(
        shell.thumbnails(&library),
        Registered::No,
        "leave a real registration alone"
    );
    match shell.register_thumbnails(&library) {
        Ok(()) => {
            assert_eq!(shell.thumbnails(&library), Registered::Ours);
            shell.unregister_thumbnails(&library).unwrap();
            println!("covers work here");
        }
        Err(e) => {
            println!("no covers here: {e:#}");
            assert_eq!(e.message_key(), "error-shell-thumbnails");
        }
    }
    assert_eq!(shell.thumbnails(&library), Registered::No);
}
