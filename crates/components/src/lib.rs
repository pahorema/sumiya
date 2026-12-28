//! Parts of Sumiya that are installed only when wanted: the Java runtime for
//! extensions, the libraries for graphics cards, the networks. And updates of the
//! application itself.
//!
//! Everything downloaded is checked against a digest compiled into the program or
//! listed in a signed document, before anything uses it.
#![forbid(unsafe_code)]

mod catalogue;
mod fetch;
mod packages;
mod parts;
mod signed;
mod unpack;
mod update;

pub use catalogue::{Archive, Catalogue, Download, Hardware, Licence, Needs, PLATFORM, Part, Take};
pub use fetch::Fetcher;
pub use packages::{Package, PackageList, PackageSource, pack_folder, write_packages};
pub use parts::{
    BRIDGE_VERSION, Checked, Components, JavaParts, OrtParts, PartState, PartStatus, Space, Trust,
};
pub use signed::{PublicKey, SecretKey};
pub use update::{
    Applied, Available, Installation, UpdateArchive, UpdateFile, UpdateManifest, UpdateSystem,
    confirm, rollback, swap_pending,
};
