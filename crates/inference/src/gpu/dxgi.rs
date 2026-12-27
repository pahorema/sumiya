//! The only place that talks to DXGI.
#![allow(unsafe_code)]

use super::{Description, Memory, Vendor, windows_driver};
use windows::{
    Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIDevice,
        IDXGIFactory6,
    },
    core::{Interface, Result},
};

pub struct Adapter(IDXGIAdapter3);
pub fn fastest() -> Result<Option<(Adapter, Description)>> {
    // SAFETY: a plain COM factory call without arguments to get wrong.
    let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory1() }?;
    for index in 0.. {
        // SAFETY: the factory is alive; an index past the end is reported as an error.
        let found = unsafe {
            factory.EnumAdapterByGpuPreference::<IDXGIAdapter3>(
                index,
                DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            )
        };
        let Ok(adapter) = found else { break };
        // SAFETY: the adapter is alive and returns the description by value.
        let desc = unsafe { adapter.GetDesc1() }?;
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        // SAFETY: the interface identifier is a constant that outlives the call.
        let version =
            unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.unwrap_or(0) as u64;
        let length = desc
            .Description
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(desc.Description.len());
        let vendor = Vendor::from_pci(desc.VendorId);
        let driver = [48, 32, 16, 0].map(|shift| (version >> shift) as u16);
        // On integrated cards the local segment includes shared memory. On a
        // discrete card its budget may be below the installed memory.
        let adapter = Adapter(adapter);
        let dedicated = desc.DedicatedVideoMemory as u64;
        let memory = adapter
            .memory()
            .map_or(dedicated, |m| dedicated.max(m.budget));
        return Ok(Some((
            adapter,
            Description {
                name: String::from_utf16_lossy(&desc.Description[..length]),
                vendor,
                memory,
                driver: windows_driver(vendor, driver),
                cuda: vendor == Vendor::Nvidia,
                halves: true,
            },
        )));
    }
    Ok(None)
}

impl Adapter {
    pub fn memory(&self) -> Result<Memory> {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: `info` is a valid place for the one structure the call fills in.
        unsafe {
            self.0
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &raw mut info)
        }?;
        Ok(Memory {
            budget: info.Budget,
            used: info.CurrentUsage,
        })
    }
}
