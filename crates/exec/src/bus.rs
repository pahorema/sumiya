//! Announcements from services to whoever listens.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};
use sumiya_core::Event;

type Wake = Arc<dyn Fn() + Send + Sync>;

/// Events a slow listener may leave unread before the oldest are folded away.
const LIMIT: usize = 1024;

struct Mailbox {
    events: Mutex<VecDeque<Event>>,
    accepts: fn(&Event) -> bool,
    wake: Option<Wake>,
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Default)]
pub struct Bus(Arc<Mutex<Vec<Weak<Mailbox>>>>);

/// Receives announcements while it exists.
pub struct Subscription(Arc<Mailbox>);

impl Bus {
    /// `wake` is called, from any thread, whenever something arrives in an empty box.
    pub fn subscribe(&self, wake: Option<Wake>) -> Subscription {
        self.subscribe_to(wake, |_| true)
    }

    /// Don't copy unrelated events or wake a service that would ignore them.
    pub fn subscribe_to(&self, wake: Option<Wake>, accepts: fn(&Event) -> bool) -> Subscription {
        let mailbox = Arc::new(Mailbox {
            events: Mutex::default(),
            accepts,
            wake,
        });
        lock(&self.0).push(Arc::downgrade(&mailbox));
        Subscription(mailbox)
    }

    pub fn emit(&self, event: Event) {
        let boxes: Vec<Arc<Mailbox>> = {
            let mut list = lock(&self.0);
            list.retain(|w| w.strong_count() > 0);
            list.iter().filter_map(Weak::upgrade).collect()
        };
        for mailbox in boxes {
            if !(mailbox.accepts)(&event) {
                continue;
            }
            let mut events = lock(&mailbox.events);
            // These ask for a fresh snapshot, even with other events in between.
            if matches!(event, Event::Library | Event::Queue) && events.contains(&event) {
                continue;
            }
            let quiet = events.is_empty();
            // Progress replaces the progress before it; only the newest matters.
            let same = events.back_mut().filter(|last| supersedes(&event, last));
            if let Some(last) = same {
                *last = event.clone();
            } else {
                if events.len() >= LIMIT {
                    while events.len() >= LIMIT {
                        events.pop_front();
                    }
                    // Something was lost: ask for a full refresh instead of guessing.
                    events.push_front(Event::Library);
                }
                events.push_back(event.clone());
            }
            drop(events);
            if quiet && let Some(wake) = &mailbox.wake {
                wake();
            }
        }
    }
}
fn supersedes(new: &Event, old: &Event) -> bool {
    match (new, old) {
        // A new attempt must not erase the outcome of the last one.
        (Event::Download(a), Event::Download(b)) => {
            a.chapter == b.chapter && b.state == sumiya_core::DownloadState::Active
        }
        (Event::Component { id: a, .. }, Event::Component { id: b, .. }) => a == b,
        (Event::LibraryUpdate { .. }, Event::LibraryUpdate { .. })
        | (Event::Scan { .. }, Event::Scan { .. })
        | (Event::Task, Event::Task)
        | (Event::Settings, Event::Settings)
        | (Event::Extensions, Event::Extensions) => true,
        _ => false,
    }
}

impl Subscription {
    pub fn drain(&self) -> Vec<Event> {
        lock(&self.0.events).drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use sumiya_core::MangaId;

    #[test]
    fn a_burst_of_refreshes_keeps_notices_and_leaves_other_listeners_asleep() {
        let bus = Bus::default();
        let sub = bus.subscribe(None);
        let updates = bus.subscribe_to(Some(Arc::new(|| panic!("unrelated wake"))), |event| {
            matches!(event, Event::Extensions)
        });
        let notice = Event::Notice(sumiya_core::Notice::new(
            sumiya_core::NoticeLevel::Info,
            "notice-online",
        ));
        bus.emit(notice.clone());
        for _ in 0..LIMIT {
            bus.emit(Event::Library);
            bus.emit(Event::Queue);
        }
        assert_eq!(sub.drain(), [notice, Event::Library, Event::Queue]);
        assert!(updates.drain().is_empty());
        bus.emit(Event::Queue);
        assert_eq!(sub.drain(), [Event::Queue]);
    }

    #[test]
    fn listeners_get_everything_and_progress_folds() {
        let bus = Bus::default();
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = wakes.clone();
        let sub = bus.subscribe(Some(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })));
        for done in 0..5 {
            bus.emit(Event::Scan { done, total: 5 });
        }
        bus.emit(Event::Manga(vec![MangaId(1)]));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(
            sub.drain(),
            [
                Event::Scan { done: 4, total: 5 },
                Event::Manga(vec![MangaId(1)])
            ]
        );
        for n in 0..3000 {
            bus.emit(Event::Manga(vec![MangaId(n)]));
        }
        let all = sub.drain();
        assert!(all.len() <= LIMIT + 1);
        assert_eq!(all[0], Event::Library);
        drop(sub);
        bus.emit(Event::Library);
    }
}
