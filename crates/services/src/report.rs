//! What the application says about itself: the last lines of its logs, and a report of the
//! machine and of the measurements, without titles, addresses or paths.
use crate::App;
use serde::Deserialize;
use std::{collections::BTreeMap, fmt::Write, path::PathBuf};
use sumiya_core::{Ctl, Day, Priority, Result, Timestamp};
use sumiya_diagnostics::{logs, metrics};
use sumiya_platform::Machine;

/// One line of the logs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    pub at: Option<Timestamp>,
    /// 0 for errors, 4 for the finest detail.
    pub level: u8,
    pub text: String,
    /// The part of the program that wrote it.
    pub part: String,
    /// The line as it is in the file.
    pub raw: String,
}
#[derive(Deserialize)]
struct Written {
    #[serde(default)]
    timestamp: String,
    #[serde(default)]
    level: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    target: String,
    #[serde(flatten)]
    more: BTreeMap<String, serde_json::Value>,
}
/// `2026-12-21T21:58:43.081771Z`, always in UTC.
fn moment(text: &str) -> Option<Timestamp> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.splitn(3, '-');
    let (year, month, day) = (
        date.next()?.parse().ok()?,
        date.next()?.parse().ok()?,
        date.next()?.parse().ok()?,
    );
    let time = time.split(['.', 'Z']).next()?;
    let seconds = time
        .split(':')
        .try_fold(0u64, |sum, part| Some(sum * 60 + part.parse::<u64>().ok()?))?;
    Some(
        Day::from_civil(year, month, day)
            .start(0)
            .plus(std::time::Duration::from_secs(seconds)),
    )
}
fn read(raw: String) -> LogLine {
    let Ok(w) = serde_json::from_str::<Written>(&raw) else {
        return LogLine {
            at: None,
            level: 2,
            text: raw.clone(),
            part: String::new(),
            raw,
        };
    };
    let mut text = w.message;
    for (name, value) in &w.more {
        let value = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        let _ = write!(text, "  {name}={value}");
    }
    LogLine {
        at: moment(&w.timestamp),
        level: match w.level.as_str() {
            "ERROR" => 0,
            "WARN" => 1,
            "DEBUG" => 3,
            "TRACE" => 4,
            _ => 2,
        },
        text,
        part: w.target,
        raw,
    }
}

impl App {
    /// The last lines written, newest first.
    pub async fn recent_logs(&self, count: usize) -> Result<Vec<LogLine>> {
        let folder = self.paths().logs();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                Ok(logs::tail(&folder, count)
                    .into_iter()
                    .rev()
                    .map(read)
                    .collect())
            })
            .await
    }
    pub async fn machine(&self) -> Result<Machine> {
        self.wait_for_graphics().await?;
        self.exec()
            .disk(&Ctl::new(Priority::Visible), sumiya_platform::machine)
            .await
    }
    /// Everything that helps to understand a problem, as plain text.
    pub async fn technical_report(&self) -> Result<String> {
        let machine = self.machine().await?;
        let health = self.database_sizes().await?;
        let stats = self.exec().stats();
        let measured = metrics::snapshot();
        let settings = self.settings();
        let mut out = String::new();
        // Writing to a string cannot fail.
        let mut line = |text: String| {
            out.push_str(&text);
            out.push('\n');
        };
        line(format!("Sumiya {}", env!("CARGO_PKG_VERSION")));
        line(format!(
            "Processor: {}, {} cores, {} threads",
            machine.cpu.name, machine.cpu.cores, machine.cpu.threads
        ));
        line(format!(
            "Memory: {} MiB, {} free",
            machine.memory.ram_total >> 20,
            machine.memory.ram_free >> 20
        ));
        for a in machine.adapters.iter().filter(|a| !a.software) {
            line(format!(
                "Graphics: {}, dedicated {} MiB, shared {} MiB, budget {} MiB, used {} MiB",
                a.name,
                a.dedicated >> 20,
                a.shared >> 20,
                a.budget >> 20,
                a.used >> 20
            ));
        }
        for d in &machine.displays {
            line(format!(
                "Screen: {}×{}, {} Hz, scale {}, HDR {}",
                d.width, d.height, d.refresh_hz, d.scale, d.hdr
            ));
        }
        let memory = sumiya_platform::process_memory();
        line(format!(
            "Process: working set {} MiB, private {} MiB",
            memory.working_set >> 20,
            memory.private >> 20
        ));
        line(format!(
            "Provider {:?}, profile {:?}, mode {:?}",
            settings.upscaling.provider, settings.upscaling.profile, settings.upscaling.mode
        ));
        line(format!(
            "Database: schema {}, SQLite {}, {} bytes, log {} bytes, {} bytes to give back",
            health.schema, health.sqlite, health.bytes, health.wal_bytes, health.free_bytes
        ));
        for table in &health.tables {
            line(format!("  {}: {}", table.name, table.rows));
        }
        line(format!(
            "Pools: cpu {:?}, disk {:?}, tasks {}, services {}",
            stats.cpu, stats.disk, stats.tasks, stats.services
        ));
        line("Timings, ms (count, median, 95%, 99%, longest)".to_owned());
        for (name, s) in measured.timings.iter().filter(|(_, s)| s.count > 0) {
            line(format!(
                "  {name}: {}, {:.2}, {:.2}, {:.2}, {:.2}",
                s.count, s.p50_ms, s.p95_ms, s.p99_ms, s.max_ms
            ));
        }
        for (name, n) in measured.counters.iter().filter(|(_, n)| *n > 0) {
            line(format!("  {name}: {n}"));
        }
        for (name, n) in &measured.gauges {
            line(format!("  {name}: {n}"));
        }
        // The same mask the logs go through, in case a driver has a talkative name.
        Ok(logs::redact(&out))
    }
    pub async fn save_text(&self, path: PathBuf, text: String) -> Result<()> {
        self.exec()
            .disk(&Ctl::new(Priority::Adjacent), move || {
                crate::statistics::write_file(&path, text.as_bytes())
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn lines_are_taken_apart() {
        let line = read(r#"{"timestamp":"2026-12-21T21:58:43.081771Z","level":"WARN","message":"late","key":"a","ms":5,"target":"x::y"}"#.into());
        assert_eq!(line.at.map(Timestamp::get), Some(1_797_890_323));
        assert_eq!((line.level, line.part.as_str()), (1, "x::y"));
        assert_eq!(moment("yesterday"), None);
        assert_eq!(line.text, "late  key=a  ms=5");
        assert_eq!(read("not json".into()).text, "not json");
    }
    #[test]
    fn a_report_names_nobody() {
        let b = Bench::new(2);
        let text = b.run(b.app.technical_report()).unwrap();
        assert!(text.contains("Database: schema") && text.contains("Processor:"));
        assert!(!text.contains("Title 0") && !text.contains(r":\"), "{text}");
    }
}
