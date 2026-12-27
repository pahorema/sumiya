//! The reader's data beyond one computer: backups, exchange with Mihon,
//! synchronisation, and several profiles on one machine.
#![forbid(unsafe_code)]

mod backups;
mod crypt;
mod engine;
mod mihon;
mod native;
mod profiles;
mod proto;
mod record;
mod remote;
mod restore;
mod service;
#[cfg(test)]
mod service_tests;
mod tables;
#[cfg(test)]
mod testing;

pub use backups::{AutomaticBackup, Backups};
pub use engine::LogEntry;
pub use mihon::{
    MihonContents, MihonExport, MihonRepository, MihonSource, MihonTitle, export_mihon,
    import_mihon, inspect_mihon,
};
pub use native::{
    BackupContents, BackupOptions, RestoreFiles, SavedExtension, Step, create_backup,
    inspect_backup, restore_backup, verify_backup,
};
pub use profiles::{DeletionToken, Profile, Profiles};
pub use record::{Field, Fields, Kind, Record, Section, merge};
pub use restore::{Choice, RestoreReport, Rule};
pub use service::{Device, SettingsSource, SyncReport, SyncService, SyncStatus};

/// Local stamp until a restored book is checked. Zero is a real date or an undated document.
pub const UNCHECKED_FILE: i64 = i64::MIN;
