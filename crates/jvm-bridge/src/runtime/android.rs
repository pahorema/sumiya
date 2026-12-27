//! On Android the runtime is the system's own, and the classes of the extension host come with
//! the application: there is nothing to install, to find or to prepare.
use crate::{
    os::{Fence, Isolation},
    protocol::Setup,
};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};
use sumiya_core::Result;

/// The runtime of the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JvmRuntime;
impl JvmRuntime {
    pub fn is_present(&self) -> bool {
        true
    }
}

#[derive(Debug, Default)]
pub(crate) struct Prepared {
    pub archiving: crate::pool::Archiving,
}
impl Prepared {
    pub fn new(_: &JvmRuntime, _: &Path) -> Result<Self> {
        Ok(Self::default())
    }
    pub fn share(&self) -> Result<()> {
        Ok(())
    }
    pub fn places(&self) -> Result<Vec<&Path>> {
        Ok(Vec::new())
    }
    pub fn is_archived(&self) -> bool {
        true
    }
    pub fn setup(&self, home: &Path, _: u32, _: Isolation, fence: Fence) -> Setup {
        Setup {
            jvm_dll: PathBuf::new(),
            options: Vec::new(),
            home: home.to_owned(),
            fence,
        }
    }
    pub fn environment(&self, _: &Path) -> Result<BTreeMap<OsString, OsString>> {
        Ok(BTreeMap::new())
    }
    pub fn archive_classes(&self, _: &Path, _: &[OsString]) -> Result<()> {
        Ok(())
    }
}
