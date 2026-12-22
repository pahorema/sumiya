//! Notifications.
//!
//! A click opens a `sumiya:` link, on the notification or on one of its buttons, whether
//! the application still runs or not. That needs the link type registered with
//! [`crate::Shell::register_identity`] and the running copy to receive the command line of
//! later ones.
use crate::{Launch, sys::Win};
use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use sumiya_core::{Result, digest};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::{DateTime, IReference, PropertyValue},
    UI::Notifications::{
        NotificationData, NotificationSetting, NotificationUpdateResult, ToastNotification,
        ToastNotificationManager, ToastNotifier,
    },
    Win32::Foundation::ERROR_NOT_FOUND,
    core::{HSTRING, Interface},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    /// Showing another one with the same tag and group replaces the first.
    pub tag: String,
    /// What can be taken away together, such as `releases`.
    pub group: String,
    pub title: String,
    pub body: String,
    /// Notifications with the same heading stand together in the notification centre.
    pub heading: Option<String>,
    /// A square picture beside the text: PNG or JPEG.
    pub picture: Option<PathBuf>,
    pub open: Launch,
    /// At most five.
    pub buttons: Vec<(String, Launch)>,
    pub sound: bool,
    pub expires: Option<Duration>,
}
impl Toast {
    pub fn new(
        group: impl Into<String>,
        tag: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
        open: Launch,
    ) -> Self {
        Self {
            tag: tag.into(),
            group: group.into(),
            title: title.into(),
            body: body.into(),
            heading: None,
            picture: None,
            open,
            buttons: Vec::new(),
            sound: false,
            expires: None,
        }
    }
}

/// A bar that moves inside one notification.
#[derive(Clone, Debug, PartialEq)]
pub struct ToastProgress {
    pub toast: Toast,
    /// 0 to 1; `None` for work with no known end.
    pub fraction: Option<f32>,
    /// Right of the bar: "3 of 12".
    pub amount: String,
    /// Under the bar: "Downloading".
    pub status: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastStatus {
    Enabled,
    /// The user switched them off for this application.
    DisabledHere,
    /// Switched off for everything, by the user or by the administrator.
    DisabledEverywhere,
}

fn escape(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // XML has no way to write the other control characters.
            '\n' => out.push_str("&#10;"),
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
}
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    escape(&mut out, text);
    out
}
fn file_uri(path: &Path) -> String {
    let mut out = "file:///".to_owned();
    for byte in path.to_string_lossy().replace('\\', "/").bytes() {
        if byte.is_ascii_alphanumeric() || b"/:-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// `progress` binds the bar to values sent later instead of writing them down.
fn xml(toast: &Toast, progress: bool) -> String {
    let link = |launch: &Launch| escaped(&launch.link().unwrap_or_default());
    let mut x = String::with_capacity(512);
    let _ = write!(
        x,
        r#"<toast activationType="protocol" launch="{}">"#,
        link(&toast.open)
    );
    if let Some(heading) = &toast.heading {
        let _ = write!(
            x,
            r#"<header id="{}" title="{}" activationType="protocol" arguments="{}"/>"#,
            &digest(heading.as_bytes())[..16],
            escaped(heading),
            link(&Launch::Home)
        );
    }
    x.push_str(r#"<visual><binding template="ToastGeneric">"#);
    if progress {
        // Braces in a title would be taken for bindings, so the words are values as well.
        x.push_str("<text>{title}</text><text>{body}</text>");
    } else {
        for text in [&toast.title, &toast.body] {
            if !text.is_empty() {
                let _ = write!(x, "<text>{}</text>", escaped(text));
            }
        }
    }
    if let Some(picture) = &toast.picture {
        let _ = write!(
            x,
            r#"<image placement="appLogoOverride" src="{}"/>"#,
            file_uri(picture)
        );
    }
    if progress {
        x.push_str(
            r#"<progress value="{value}" valueStringOverride="{amount}" status="{status}"/>"#,
        );
    }
    x.push_str("</binding></visual><actions>");
    for (label, launch) in toast.buttons.iter().take(5) {
        // A button whose link cannot be made would do nothing.
        if launch.link().is_some() {
            let _ = write!(
                x,
                r#"<action content="{}" activationType="protocol" arguments="{}"/>"#,
                escaped(label),
                link(launch)
            );
        }
    }
    x.push_str("</actions>");
    if !toast.sound {
        x.push_str(r#"<audio silent="true"/>"#);
    }
    x.push_str("</toast>");
    x
}

/// Windows keeps 64 characters of a tag, and drops the notification with a longer one.
fn short(tag: &str) -> HSTRING {
    if tag.encode_utf16().count() <= 64 {
        HSTRING::from(tag)
    } else {
        HSTRING::from(digest(tag.as_bytes()))
    }
}

pub struct Toaster {
    app: HSTRING,
    notifier: ToastNotifier,
}
impl Toaster {
    /// `app_id` is [`crate::APP_ID`], registered beforehand.
    pub fn new(app_id: &str) -> Result<Self> {
        let app = HSTRING::from(app_id);
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&app)
            .note("notification service")?;
        Ok(Self { app, notifier })
    }
    pub fn status(&self) -> Result<ToastStatus> {
        let setting = match self.notifier.Setting() {
            // Windows keeps no setting before the first notification: nobody said no yet.
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => NotificationSetting::Enabled,
            other => other.note("notification settings")?,
        };
        Ok(match setting {
            NotificationSetting::Enabled => ToastStatus::Enabled,
            NotificationSetting::DisabledForApplication
            | NotificationSetting::DisabledByManifest => ToastStatus::DisabledHere,
            _ => ToastStatus::DisabledEverywhere,
        })
    }
    pub fn show(&self, toast: &Toast) -> Result<()> {
        let made = self.make(toast, false).note("making a notification")?;
        self.notifier.Show(&made).note("showing a notification")
    }
    fn make(&self, toast: &Toast, progress: bool) -> windows::core::Result<ToastNotification> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(xml(toast, progress)))?;
        let made = ToastNotification::CreateToastNotification(&document)?;
        made.SetTag(&short(&toast.tag))?;
        made.SetGroup(&short(&toast.group))?;
        if let Some(life) = toast.expires {
            let when = DateTime {
                UniversalTime: ticks(SystemTime::now() + life),
            };
            let when: IReference<DateTime> = PropertyValue::CreateDateTime(when)?.cast()?;
            made.SetExpirationTime(&when)?;
        }
        Ok(made)
    }

    /// Show the bar. It appears quietly in the notification centre when `quiet` is set.
    pub fn show_progress(&self, p: &ToastProgress, quiet: bool) -> Result<()> {
        let show = || -> windows::core::Result<()> {
            let made = self.make(&p.toast, true)?;
            made.SetData(&data(p)?)?;
            made.SetSuppressPopup(quiet)?;
            self.notifier.Show(&made)
        };
        show().note("showing progress")
    }
    /// Move the bar of a notification already shown. Returns `false` when the reader put
    /// it away: then it should not be shown again for the same work.
    pub fn update_progress(&self, p: &ToastProgress) -> Result<bool> {
        let update = || -> windows::core::Result<bool> {
            let result = self.notifier.UpdateWithTagAndGroup(
                &data(p)?,
                &short(&p.toast.tag),
                &short(&p.toast.group),
            )?;
            Ok(result == NotificationUpdateResult::Succeeded)
        };
        update().note("updating progress")
    }

    /// Take one away from the screen and from the notification centre.
    pub fn remove(&self, group: &str, tag: &str) -> Result<()> {
        ToastNotificationManager::History()
            .and_then(|h| h.RemoveGroupedTagWithId(&short(tag), &short(group), &self.app))
            .note("removing a notification")
    }
    pub fn remove_group(&self, group: &str) -> Result<()> {
        ToastNotificationManager::History()
            .and_then(|h| h.RemoveGroupWithId(&short(group), &self.app))
            .note("removing notifications")
    }
    /// Everything this application ever showed, for incognito and for uninstalling.
    pub fn remove_all(&self) -> Result<()> {
        ToastNotificationManager::History()
            .and_then(|h| h.ClearWithId(&self.app))
            .note("removing notifications")
    }
    /// How many are in the notification centre.
    pub fn shown(&self) -> Result<u32> {
        ToastNotificationManager::History()
            .and_then(|h| h.GetHistoryWithId(&self.app))
            .and_then(|list| list.Size())
            .note("listing notifications")
    }
}

fn data(p: &ToastProgress) -> windows::core::Result<NotificationData> {
    let data = NotificationData::new()?;
    let values = data.Values()?;
    let value = p.fraction.map_or_else(
        || "indeterminate".to_owned(),
        |f| format!("{:.4}", if f.is_finite() { f.clamp(0., 1.) } else { 0. }),
    );
    for (key, text) in [
        ("title", &p.toast.title),
        ("body", &p.toast.body),
        ("value", &value),
        ("amount", &p.amount),
        ("status", &p.status),
    ] {
        values.Insert(&HSTRING::from(key), &HSTRING::from(text.as_str()))?;
    }
    // Zero always replaces what is shown: updates come from one place, in order.
    data.SetSequenceNumber(0)?;
    Ok(data)
}
/// Hundreds of nanoseconds since 1601.
fn ticks(time: SystemTime) -> i64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    (since.as_nanos() / 100) as i64 + 116_444_736_000_000_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::{ChapterId, MangaId};

    fn sample() -> Toast {
        Toast {
            heading: Some("Nuovi capitoli".into()),
            picture: Some(r"C:\Fumetti è\a b.png".into()),
            buttons: vec![
                ("Scarica".into(), Launch::Save(vec![ChapterId(4)])),
                // No link can be made, so no button either.
                ("Tutti".into(), Launch::Save(vec![ChapterId(4); 200])),
            ],
            ..Toast::new(
                "releases",
                "manga-1",
                "Tom & <Jerry> \"\u{1}",
                "Capitolo 1\nCapitolo 2",
                Launch::Manga(MangaId(1)),
            )
        }
    }
    #[test]
    fn hostile_titles_stay_text() {
        assert!(xml(&sample(), true).contains("<text>{title}</text>"));
        let x = xml(&sample(), false);
        assert!(x.contains("<text>Tom &amp; &lt;Jerry&gt; &quot;</text>"));
        assert!(x.contains("file:///C:/Fumetti%20%C3%A8/a%20b.png"));
        assert_eq!(x.matches("<action ").count(), 1);
        let document = XmlDocument::new().unwrap();
        document.LoadXml(&HSTRING::from(&x)).unwrap();
        assert_eq!(short(&"x".repeat(65)).len(), 64);
        assert_eq!(ticks(UNIX_EPOCH), 116_444_736_000_000_000);
    }
}
