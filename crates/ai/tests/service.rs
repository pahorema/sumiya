//! The service of `sumiya-services` that stands on this crate, with a whole application
//! around it.
mod common;

use std::{io::Write, sync::Arc};
use sumiya_ai::{Ai, located};
use sumiya_core::{ChapterId, Ctl, ErrorKind, PageId, Paths, Priority};
use sumiya_inference::Engine;
use sumiya_services::{
    App, decode_picture, reading,
    text::{TextService, TextState},
};

/// An application with one book of two pages.
fn application(folder: &std::path::Path) -> App {
    let book = folder.join("book.cbz");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&book).unwrap());
    for (n, text) in ["それは秘密です！", "俺は絶対に諦めない。"]
        .iter()
        .enumerate()
    {
        let page = common::page(&[(text, &[])], "YuGothB.ttc", 0, true, 34.);
        let mut png = std::io::Cursor::new(Vec::new());
        let gray = image::GrayImage::from_raw(page.w as u32, page.h as u32, page.pixels).unwrap();
        gray.write_to(&mut png, image::ImageFormat::Png).unwrap();
        zip.start_file(format!("{n}.png"), zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(png.get_ref()).unwrap();
    }
    zip.finish().unwrap();
    let app = App::open(Paths::single(folder.join("profile"))).unwrap();
    app.database()
        .write(|tx| {
            tx.execute("INSERT INTO manga(id,package,source,url,title,language,favorite) VALUES(1,'local',0,?,'Libro','ja',1)", [
                folder.to_str().unwrap(),
            ])?;
            tx.execute("INSERT INTO chapter(id,manga,url,title,position,offline,pages) VALUES(5,1,?,'Uno',0,1,2)", [
                book.to_str().unwrap(),
            ])?;
            Ok(())
        })
        .unwrap();
    app
}
fn service(app: &App, installed: bool) -> TextService {
    let engine = Engine::new(
        app.exec().clone(),
        app.database().clone(),
        app.paths(),
        common::libraries(),
    );
    // A build server has no card. What is said about the parts is the same.
    let engine = match engine {
        Err(_) if !installed => None,
        engine => Some(engine.unwrap()),
    };
    let place = if installed {
        common::runtime()
    } else {
        app.paths().components()
    };
    let current = {
        let app = app.clone();
        Arc::new(move || app.settings())
    };
    let ai = Ai::new(
        app.exec().clone(),
        app.database().clone(),
        app.paths(),
        engine,
        current,
        located(&place),
    );
    TextService::new(app.clone(), Arc::new(TextState::new(ai)))
}

#[test]
fn without_the_parts_there_is_a_clear_answer() {
    if !common::has_font("YuGothB.ttc") {
        return println!("no Japanese font to draw a page with");
    }
    let folder = tempfile::tempdir().unwrap();
    let app = application(folder.path());
    let service = service(&app, false);
    assert!(service.panel_finder().is_none() && service.text_reader().is_none());
    let (ctl, page) = (Ctl::new(Priority::Visible), PageId::new(ChapterId(5), 0));
    let picture = sumiya_core::Picture::solid(20, 30, [255; 4]).unwrap();
    let error = app
        .exec()
        .block_on(service.page_text(page, &picture, &ctl))
        .unwrap_err();
    assert_eq!(
        (error.kind(), error.message_key()),
        (ErrorKind::Component, "error-text-component")
    );
    let error = app
        .exec()
        .block_on(service.page_translation(page, &picture, &ctl))
        .unwrap_err();
    assert_eq!(error.message_key(), "error-translation-component");
    let error = app
        .exec()
        .block_on(service.ai().look_up("猫".into(), 0, &ctl))
        .unwrap_err();
    assert_eq!(error.message_key(), "error-dictionary-component");
    assert!(
        app.exec()
            .block_on(service.read_chapter(ChapterId(5), 0))
            .is_err()
    );
    assert_eq!(service.progress(), None);
    app.shutdown();
}

#[test]
#[ignore = "GPU"]
fn a_chapter_is_read_and_found() {
    let folder = tempfile::tempdir().unwrap();
    let app = application(folder.path());
    let service = service(&app, true);
    let ctl = Ctl::new(Priority::Visible);
    assert_eq!(
        app.exec().block_on(service.ai().unread(9, &ctl)).unwrap(),
        [ChapterId(5)]
    );
    app.exec()
        .block_on(service.read_chapter(ChapterId(5), 1))
        .unwrap();
    assert!(
        app.exec()
            .block_on(service.ai().unread(9, &ctl))
            .unwrap()
            .is_empty()
    );
    assert_eq!(app.exec().block_on(service.ai().count(&ctl)).unwrap(), 2);
    let found = app.library().search("絶対に", 10).unwrap();
    assert_eq!(found.pages.iter().map(|p| p.page).collect::<Vec<_>>(), [1]);

    // Correct it, translate it, read it again.
    let page = PageId::new(ChapterId(5), 0);
    let bytes = app
        .exec()
        .block_on(reading::PageBytes::bytes(&app, page, &ctl))
        .unwrap();
    let picture = decode_picture(&bytes).unwrap();
    let text = app
        .exec()
        .block_on(service.page_text(page, &picture, &ctl))
        .unwrap();
    app.exec()
        .block_on(
            service
                .ai()
                .correct_text(text.regions[0].id, "それは嘘です！".into(), &ctl),
        )
        .unwrap();
    app.change_settings(|s| s.ai.to = "en".into());
    let shown = app
        .exec()
        .block_on(service.page_translation(page, &picture, &ctl))
        .unwrap();
    println!("{:?}", shown.text.regions[0].translation);
    assert_eq!(
        (
            shown.text.regions[0].text.as_str(),
            shown.sheet.letterings.len()
        ),
        ("それは嘘です！", 1)
    );
    let own = shown.text.regions[0].id;
    let to = service.target();
    app.exec()
        .block_on(
            service
                .ai()
                .correct_translation(own, "Liar!".into(), to, &ctl),
        )
        .unwrap();
    let reader = service.text_reader().unwrap();
    let words = app
        .exec()
        .block_on(reader.read(page, &picture, true, false, false, &ctl))
        .unwrap();
    assert!(words.sheet.is_some());
    assert_eq!(words.regions[0].translation.as_deref(), Some("Liar!"));
    let cropped = app
        .exec()
        .block_on(reader.read(page, &picture, true, true, false, &ctl))
        .unwrap();
    assert_eq!(cropped.regions.len(), words.regions.len());
    assert_eq!(cropped.regions[0].id, words.regions[0].id);
    assert_eq!(cropped.regions[0].translation.as_deref(), Some("Liar!"));
    let original = words.sheet.unwrap();
    let cropped = cropped.sheet.unwrap();
    let dx = original.letterings[0].lines[0].x - cropped.letterings[0].lines[0].x;
    assert!(
        (original.patches[0].0.x * original.size.0 as f32
            - cropped.patches[0].0.x * cropped.size.0 as f32
            - dx)
            .abs()
            < 0.01
    );
    assert_eq!(app.library().search("liar", 10).unwrap().pages.len(), 1);
    let finder = service.panel_finder().unwrap();
    assert!(
        app.exec()
            .block_on(finder.panels(page, &picture, &ctl))
            .is_ok()
    );
    app.shutdown();
}
