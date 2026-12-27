//! Notifications. Every group has a channel, which the person can silence on its own.
use super::sys::java::{self, Arg};
use crate::{Launch, Toast, ToastProgress, ToastStatus};
use sumiya_core::Result;

/// Android shows three buttons and hides the rest.
const BUTTONS: usize = 3;

pub(super) fn pack(toast: &Toast, under: &str) -> Vec<u8> {
    let picture = toast.picture.as_ref().and_then(|p| p.to_str());
    let link = |launch: &Launch| launch.link().unwrap_or_default();
    let mut said = vec![
        toast.group.clone(),
        toast.tag.clone(),
        toast.heading.clone().unwrap_or_default(),
        toast.title.clone(),
        toast.body.clone(),
        under.to_owned(),
        picture.unwrap_or_default().to_owned(),
        link(&toast.open),
    ];
    for (label, launch) in toast.buttons.iter().take(BUTTONS) {
        said.extend([label.clone(), link(launch)]);
    }
    for text in &mut said {
        text.retain(|c| c != '\0');
    }
    said.join("\0").into_bytes()
}

pub(super) fn bar(p: &ToastProgress) -> (i64, String) {
    let bar = p
        .fraction
        .map_or(-1, |f| (f64::from(f.clamp(0., 1.)) * 1000.) as i64);
    let under = [p.status.as_str(), p.amount.as_str()]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    (bar, under)
}

pub struct Toaster;
impl Toaster {
    pub fn new(_: &str) -> Result<Self> {
        Ok(Self)
    }
    pub fn status(&self) -> Result<ToastStatus> {
        Ok(if java::number("noticesAllowed", &[])? != 0 {
            ToastStatus::Enabled
        } else {
            ToastStatus::DisabledHere
        })
    }

    /// `bar`: thousandths, -1 for work with no known end, -2 for no bar at all.
    fn post(toast: &Toast, bar: i64, under: &str, quiet: bool) -> Result<()> {
        java::number(
            "notice",
            &[
                Arg::Bytes(&pack(toast, under)),
                Arg::Number(bar),
                Arg::Yes(toast.sound && !quiet),
                Arg::Number(toast.expires.map_or(0, |d| d.as_millis() as i64)),
            ],
        )?;
        Ok(())
    }
    pub fn show(&self, toast: &Toast) -> Result<()> {
        Self::post(toast, -2, "", false)
    }
    pub fn show_progress(&self, p: &ToastProgress, quiet: bool) -> Result<()> {
        let (bar, under) = bar(p);
        Self::post(&p.toast, bar, &under, quiet)
    }
    /// False when it is not there any more: somebody swiped it away.
    pub fn update_progress(&self, p: &ToastProgress) -> Result<bool> {
        let there = java::number(
            "noticeThere",
            &[Arg::Text(&p.toast.group), Arg::Text(&p.toast.tag)],
        )? != 0;
        if there {
            self.show_progress(p, true)?;
        }
        Ok(there)
    }
    fn cancel(group: &str, tag: &str) -> Result<()> {
        java::number("cancel", &[Arg::Text(group), Arg::Text(tag)])?;
        Ok(())
    }
    pub fn remove(&self, group: &str, tag: &str) -> Result<()> {
        Self::cancel(group, tag)
    }
    pub fn remove_group(&self, group: &str) -> Result<()> {
        Self::cancel(group, "")
    }
    pub fn remove_all(&self) -> Result<()> {
        Self::cancel("", "")
    }
    pub fn shown(&self) -> Result<u32> {
        Ok(java::number("noticesShown", &[])?.max(0) as u32)
    }
}
