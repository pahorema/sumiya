use std::path::Path;
use windows::{
    Win32::{
        Foundation::{RPC_E_CHANGED_MODE, SIZE},
        Graphics::Gdi::DeleteObject,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Shell::{
            ApplicationDestinations, IApplicationDestinations, IShellItem, IShellItemImageFactory,
            SHARD_APPIDINFO, SHARDAPPIDINFO, SHAddToRecentDocs, SHCNE_ASSOCCHANGED, SHCNF_FLUSH,
            SHCNF_IDLIST, SHChangeNotify, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
        },
    },
    core::{HSTRING, PCWSTR, Result},
};

/// COM on this thread for as long as the value lives.
pub struct Apartment(bool);
impl Apartment {
    pub fn enter() -> Result<Self> {
        // SAFETY: no pointers. A thread already set up differently keeps what it has.
        let code = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if code == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        code.ok()?;
        Ok(Self(true))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful call in `enter`, on the same thread: the
            // value is created and dropped inside one function.
            unsafe { CoUninitialize() };
        }
    }
}

/// Tell Explorer that file types changed.
pub fn associations_changed() {
    // SAFETY: this event takes no items.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSH, None, None) };
}

pub fn add_recent(path: &Path, app_id: &str) -> Result<()> {
    let _com = Apartment::enter()?;
    let app_id = HSTRING::from(app_id);
    // SAFETY: the shell item, the identifier and the structure outlive the call, which
    // copies what it keeps.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let info = SHARDAPPIDINFO {
            // Lent, not given: `item` stays the owner and releases it at the end.
            psi: std::mem::transmute_copy(&item),
            pszAppID: PCWSTR(app_id.as_ptr()),
        };
        SHAddToRecentDocs(SHARD_APPIDINFO.0 as u32, Some((&raw const info).cast()));
    }
    Ok(())
}

/// Forget every file this application added.
pub fn clear_recent(app_id: &str) -> Result<()> {
    let _com = Apartment::enter()?;
    // SAFETY: a COM object made and used on this thread.
    unsafe {
        let list: IApplicationDestinations =
            CoCreateInstance(&ApplicationDestinations, None, CLSCTX_INPROC_SERVER)?;
        list.SetAppID(&HSTRING::from(app_id))?;
        list.RemoveAllDestinations()
    }
}

/// Ask Windows for the thumbnail of a file, as Explorer does, and throw it away.
pub fn try_thumbnail(path: &Path) -> Result<()> {
    let _com = Apartment::enter()?;
    // SAFETY: a COM object made and used on this thread; the bitmap is ours to delete.
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let bitmap = item.GetImage(SIZE { cx: 96, cy: 96 }, SIIGBF_THUMBNAILONLY)?;
        let _ = DeleteObject(bitmap.into());
    }
    Ok(())
}
