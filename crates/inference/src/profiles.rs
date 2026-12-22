//! What is known about the speed of this card, and which combinations failed on it.
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
};
use sumiya_core::{Error, Provider, Result, Timestamp};
use sumiya_database::{Database, params};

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

type Key = (Provider, String, u32);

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
        let map = rows
            .into_iter()
            .filter(|p| p.provider != Provider::Auto)
            .map(|p| ((p.provider, p.model.clone(), p.tile), p))
            .collect();
        *self.lock() = Some((device.to_owned(), map));
        Ok(())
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
    pub fn fail(&self, provider: Provider, model: &str, error: &Error) -> Option<GpuProfile> {
        let mut known = self.lock();
        let (device, map) = known.as_mut()?;
        let row = GpuProfile {
            device: device.clone(),
            provider,
            model: model.to_owned(),
            tile: 0,
            open_ms: 0.,
            tile_ms: 0.,
            error: Some(error.report().chars().take(600).collect()),
            measured: Timestamp::now(),
        };
        map.insert((provider, model.to_owned(), 0), row.clone());
        Some(row)
    }
    /// Blocks on the database.
    pub fn store(&self, rows: &[GpuProfile]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        self.db.write(|tx| {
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
        })
    }
    /// Forget failures, or everything, about the current card; also drops what was
    /// measured with drivers and libraries that are gone.
    pub fn reset(&self, only_failures: bool) -> Result<()> {
        let mut known = self.lock();
        let Some((device, map)) = known.as_mut() else {
            return Ok(());
        };
        self.db.write(|tx| {
            tx.execute(
                "DELETE FROM gpu_profile WHERE device<>?1 OR error IS NOT NULL OR ?2",
                params![*device, !only_failures],
            )?;
            Ok(())
        })?;
        map.retain(|_, p| only_failures && p.error.is_none());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::ErrorKind;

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
        let failed = profiles.fail(Provider::Cuda, "a", &e).unwrap();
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
        again.reset(true).unwrap();
        assert_eq!(again.all().len(), 1);
    }
}
