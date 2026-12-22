//! Secrets are sealed for the current Windows account before they are written anywhere.
use crate::Result;

/// Implemented by the platform layer.
pub trait SecretStore: Send + Sync + 'static {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>>;
    /// Fails with [`crate::ErrorKind::Auth`] when the value was sealed by another
    /// account or on another computer.
    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>>;
}
