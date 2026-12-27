//! What is known about the speed of this card, and which combinations failed on it.
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
};
use sumiya_core::{Context, Ctl, Error, ErrorKind, Provider, Result, Timestamp};
use sumiya_database::{Database, Transaction, params};

/// One measured combination.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct GpuProfile {
    /// Card, driver and library versions the numbers belong to.
    pub device: String,
    pub provider: Provider,
    /// File name of the network. Empty in a row about the provider itself.
    pub model: String,
    pub tile: u32,
    /// Opening the session, when its compiled graph is already on disk.
    pub open_ms: f64,
    /// One tile, including both transfers.
    pub tile_ms: f64,
    /// Why this combination cannot be used. It is not tried again until the card, the
    /// driver or the libraries change, or a new calibration.
    pub error: Option<String>,
    pub measured: Timestamp,
}

impl GpuProfile {
    /// A busy card, a cancelled job or a missing component says nothing about the
    /// next attempt. This applies to calibration as well as ordinary pages.
    pub(crate) fn failure(
        device: &str,
        provider: Provider,
        model: &str,
        error: &Error,
    ) -> Option<Self> {
        if error.is_cancelled()
            || error.kind().is_transient()
            || crate::sessions::is_memory(error)
            || crate::sessions::device_lost(error)
            || matches!(error.kind(), ErrorKind::Component | ErrorKind::NotFound)
        {
            return None;
        }
        Some(Self {
            device: device.to_owned(),
            provider,
            model: model.to_owned(),
            tile: 0,
            open_ms: 0.,
            tile_ms: 0.,
            error: Some(error.report().chars().take(600).collect()),
            measured: Timestamp::now(),
        })
    }
}

type Key = (Provider, String, u32);

fn indexed(rows: Vec<GpuProfile>) -> HashMap<Key, GpuProfile> {
    rows.into_iter()
        .filter(|p| p.provider != Provider::Auto)
        .map(|p| ((p.provider, p.model.clone(), p.tile), p))
        .collect()
}

pub(crate) struct Profiles {
    db: Database,
    known: Mutex<Option<(String, HashMap<Key, GpuProfile>)>>,
}
impl Profiles {
    pub fn new(db: Database) -> Self {
        Self {
            db,
            known: Mutex::new(None),
        }
    }
    fn lock(&self) -> MutexGuard<'_, Option<(String, HashMap<Key, GpuProfile>)>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Read what earlier runs learned about `device`. Blocks on the database.
    pub fn load(&self, device: &str) -> Result<()> {
        if self.lock().as_ref().is_some_and(|(d, _)| d == device) {
            return Ok(());
        }
        let rows = self.db.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT provider,model,tile,open_ms,tile_ms,error,measured FROM gpu_profile WHERE device=?",
            )?;
            let rows = stmt
                .query_map([device], |r| {
                    Ok(GpuProfile {
                        device: device.to_owned(),
                        provider: r.get::<_, String>(0)?.parse().unwrap_or_default(),
                        model: r.get(1)?,
                        tile: r.get(2)?,
                        open_ms: r.get(3)?,
                        tile_ms: r.get(4)?,
                        error: r.get(5)?,
                        measured: Timestamp(r.get(6)?),
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })?;
        // Another worker may already have loaded this card and learned something.
        let mut known = self.lock();
        if known.as_ref().is_none_or(|(d, _)| d != device) {
            *known = Some((device.to_owned(), indexed(rows)));
        }
        Ok(())
    }
    pub fn device(&self) -> Result<String> {
        self.lock()
            .as_ref()
            .map(|(device, _)| device.clone())
            .or_kind(ErrorKind::Internal, "GPU profiles not loaded")
    }
    pub fn all(&self) -> Vec<GpuProfile> {
        let mut rows: Vec<GpuProfile> = self
            .lock()
            .iter()
            .flat_map(|(_, m)| m.values().cloned())
            .collect();
        rows.sort_by(|a, b| (a.provider, &a.model, a.tile).cmp(&(b.provider, &b.model, b.tile)));
        rows
    }
    /// A remembered reason not to use this combination.
    pub fn failure(&self, provider: Provider, model: &str) -> Option<String> {
        let known = self.lock();
        let (_, map) = known.as_ref()?;
        ["", model].iter().find_map(|name| {
            map.get(&(provider, (*name).to_owned(), 0))
                .and_then(|p| p.error.clone())
        })
    }

    /// Remember a measurement. Returns the row when it is new or differs enough from
    /// the stored one to be worth writing.
    pub fn learn(
        &self,
        provider: Provider,
        model: &str,
        tile: u32,
        open_ms: Option<f64>,
        tile_ms: Option<f64>,
    ) -> Option<GpuProfile> {
        let mut known = self.lock();
        let (device, map) = known.as_mut()?;
        let row = map
            .entry((provider, model.to_owned(), tile))
            .or_insert_with(|| GpuProfile {
                device: device.clone(),
                provider,
                model: model.to_owned(),
                tile,
                open_ms: 0.,
                tile_ms: 0.,
                error: None,
                measured: Timestamp(0),
            });
        let mut changed = false;
        for (slot, value) in [(&mut row.open_ms, open_ms), (&mut row.tile_ms, tile_ms)] {
            let Some(value) = value else { continue };
            // A busy card must not overwrite what a quiet one can do in one go.
            let next = if *slot == 0. {
                value
            } else {
                *slot * 0.7 + value * 0.3
            };
            changed |= *slot == 0. || (next - *slot).abs() > *slot * 0.1;
            *slot = next;
        }
        if changed {
            row.measured = Timestamp::now();
        }
        changed.then(|| row.clone())
    }
    pub fn fail(
        &self,
        provider: Provider,
        model: &str,
        tile: u32,
        error: &Error,
    ) -> Option<GpuProfile> {
        let mut known = self.lock();
        let (device, map) = known.as_mut()?;
        let mut row = GpuProfile::failure(device, provider, model, error)?;
        row.tile = tile;
        map.insert((provider, model.to_owned(), tile), row.clone());
        Some(row)
    }
    /// Blocks on the database.
    pub fn store(&self, rows: &[GpuProfile]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        // Disk jobs can finish in any order, even after a reset. Once we have the
        // writer, save the current values of these keys, never an old snapshot.
        self.db.write(|tx| {
            let known = self.lock();
            let Some((device, map)) = known.as_ref() else {
                return Ok(());
            };
            let current = rows
                .iter()
                .filter(|p| &p.device == device)
                .filter_map(|p| map.get(&(p.provider, p.model.clone(), p.tile)));
            persist(tx, current)
        })
    }

    /// Publish a complete calibration in one transaction. Until it commits, pages
    /// still use the previous measurements and cancellation leaves them intact.
    pub fn replace(&self, device: String, rows: Vec<GpuProfile>, ctl: &Ctl) -> Result<()> {
        let mut known = self.db.write(|tx| {
            let known = self.lock();
            if known.as_ref().is_none_or(|(d, _)| *d != device) {
                return Err(Error::cancelled());
            }
            ctl.check()?;
            tx.execute("DELETE FROM gpu_profile", [])?;
            persist(tx, &rows)?;
            ctl.check()?;
            Ok(known)
        })?;
        *known = Some((device, indexed(rows)));
        Ok(())
    }

    /// A replacement file with the same name is a different network.
    pub fn forget_model(&self, name: &str) -> Result<()> {
        let mut known = self.db.write(|tx| {
            let known = self.lock();
            tx.execute("DELETE FROM gpu_profile WHERE model=?", [name])?;
            Ok(known)
        })?;
        if let Some((_, map)) = known.as_mut() {
            map.retain(|_, p| p.model != name);
        }
        Ok(())
    }

    /// Drop failures and measurements from drivers and libraries that are gone.
    pub fn forget_failures(&self) -> Result<()> {
        let mut known = self.db.write(|tx| {
            let known = self.lock();
            if let Some((device, _)) = known.as_ref() {
                tx.execute(
                    "DELETE FROM gpu_profile WHERE device<>? OR error IS NOT NULL",
                    [device],
                )?;
            }
            Ok(known)
        })?;
        if let Some((_, map)) = known.as_mut() {
            map.retain(|_, p| p.error.is_none());
        }
        Ok(())
    }
}

fn persist<'a>(tx: &Transaction<'_>, rows: impl IntoIterator<Item = &'a GpuProfile>) -> Result<()> {
    let mut stmt = tx.prepare_cached(
        "INSERT INTO gpu_profile(device,provider,model,tile,open_ms,tile_ms,error,measured)
         VALUES(?,?,?,?,?,?,?,?)
         ON CONFLICT(device,provider,model,tile) DO UPDATE SET open_ms=excluded.open_ms,
            tile_ms=excluded.tile_ms,error=excluded.error,measured=excluded.measured",
    )?;
    for p in rows {
        stmt.execute(params![
            p.device,
            p.provider.as_str(),
            p.model,
            p.tile,
            p.open_ms,
            p.tile_ms,
            p.error,
            p.measured.0
        ])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::Priority;

    #[test]
    fn failures_belong_to_one_driver() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let profiles = Profiles::new(db.clone());
        assert!(
            profiles
                .learn(Provider::Rtx, "a", 512, None, Some(6.))
                .is_none()
        );
        profiles.load("card · 621.47").unwrap();
        let row = profiles
            .learn(Provider::Rtx, "a", 512, Some(200.), Some(6.))
            .unwrap();
        // The same number again is not worth a write.
        assert!(
            profiles
                .learn(Provider::Rtx, "a", 512, None, Some(6.1))
                .is_none()
        );
        let e = Error::new(ErrorKind::Gpu, "no kernel");
        let failed = profiles.fail(Provider::Cuda, "a", 0, &e).unwrap();
        profiles.store(&[row, failed]).unwrap();

        let again = Profiles::new(db.clone());
        again.load("card · 621.47").unwrap();
        assert_eq!(
            again.all().iter().map(|p| p.open_ms).fold(0., f64::max),
            200.
        );
        assert!(
            again
                .failure(Provider::Cuda, "a")
                .unwrap()
                .contains("no kernel")
        );
        assert!(again.failure(Provider::Cuda, "b").is_none());
        again.load("card · 630.00").unwrap();
        assert!(again.failure(Provider::Cuda, "a").is_none());
        assert!(again.all().is_empty());
        again.load("card · 621.47").unwrap();
        again.forget_failures().unwrap();
        assert_eq!(again.all().len(), 1);
    }

    #[test]
    fn cancelled_calibration_keeps_previous_measurements() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let profiles = Profiles::new(db.clone());
        profiles.load("card").unwrap();
        let old = profiles
            .learn(Provider::Webgpu, "span", 256, None, Some(40.))
            .unwrap();
        profiles.store(std::slice::from_ref(&old)).unwrap();
        let mut new = old.clone();
        new.tile_ms = 25.;
        let ctl = Ctl::new(Priority::Background);
        ctl.cancel.cancel();
        assert!(
            profiles
                .replace(profiles.device().unwrap(), vec![new], &ctl)
                .unwrap_err()
                .is_cancelled()
        );
        assert_eq!(profiles.all(), std::slice::from_ref(&old));
        let reopened = Profiles::new(db);
        reopened.load("card").unwrap();
        assert_eq!(reopened.all(), [old]);
    }

    #[test]
    fn delayed_saves_cannot_undo_calibration_or_restore_failures() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let profiles = Profiles::new(db.clone());
        profiles.load("card").unwrap();
        let old = profiles
            .learn(Provider::Rtx, "span", 512, None, Some(40.))
            .unwrap();
        let mut new = old.clone();
        new.tile_ms = 25.;
        let ctl = Ctl::new(Priority::Background);
        profiles
            .replace(profiles.device().unwrap(), vec![new.clone()], &ctl)
            .unwrap();
        let failure = profiles
            .fail(
                Provider::Cuda,
                "span",
                0,
                &Error::new(ErrorKind::Gpu, "no kernel"),
            )
            .unwrap();
        profiles.forget_failures().unwrap();
        profiles.store(&[old, failure]).unwrap();
        let reopened = Profiles::new(db);
        reopened.load("card").unwrap();
        assert_eq!(reopened.all(), [new]);
    }

    #[test]
    fn a_replacement_network_does_not_inherit_the_old_failures() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let profiles = Profiles::new(db.clone());
        profiles.load("card").unwrap();
        let error = Error::new(ErrorKind::Gpu, "no kernel");
        let bad = profiles.fail(Provider::Webgpu, "bad", 512, &error).unwrap();
        let other = profiles.fail(Provider::Webgpu, "other", 0, &error).unwrap();
        profiles.store(&[bad.clone(), other.clone()]).unwrap();
        profiles.forget_model("bad").unwrap();
        profiles.store(&[bad]).unwrap();
        assert_eq!(profiles.all(), std::slice::from_ref(&other));
        let reopened = Profiles::new(db);
        reopened.load("card").unwrap();
        assert_eq!(reopened.all(), [other]);
    }

    #[test]
    fn a_lost_device_is_not_a_failure_of_the_network() {
        for message in [
            "Failed to download data from buffer. [Device] is lost.",
            "VK_ERROR_DEVICE_LOST",
            "DXGI_ERROR_DEVICE_REMOVED",
            "DXGI_ERROR_DEVICE_HUNG",
            "HRESULT 0x887A0006",
            "HRESULT 0x887A0020",
        ] {
            let error = Error::new(ErrorKind::Gpu, message);
            assert!(GpuProfile::failure("card", Provider::Webgpu, "span", &error).is_none());
        }
    }

    #[test]
    fn contention_does_not_disable_a_provider() {
        let busy = Error::new(ErrorKind::Busy, "DirectML is still in use");
        assert!(GpuProfile::failure("card", Provider::Rtx, "span", &busy).is_none());
    }
}
