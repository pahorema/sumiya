//! Graphics cards, as Vulkan lists them. One instance is made the first time and kept: the
//! loader reads every driver of the computer to make it.
use ash::{Entry, Instance, ext, khr, vk};
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, FromBytesUntilNulError},
    fs,
    sync::OnceLock,
};
use sumiya_core::{Error, ErrorKind, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// The processor pretending to be a card.
    Software,
    Other,
    /// Lent by the computer a virtual machine runs on.
    Virtual,
    /// Shares the memory of the processor.
    Integrated,
    /// Has memory of its own.
    Discrete,
}

/// One graphics card and its driver.
#[derive(Clone, Debug)]
pub struct Card {
    /// The place in the list of Vulkan, which programs that use it share.
    pub index: u32,
    pub name: String,
    /// PCI vendor, or a number Khronos gave to those without one.
    pub vendor: u32,
    pub device: u32,
    pub kind: Kind,
    /// Stays the same for this card in this computer.
    pub uuid: [u8; 16],
    /// `NVIDIA`, `radv`, `Intel open-source Mesa driver`.
    pub driver: String,
    /// `580.95.05`, `Mesa 26.3.1`.
    pub version: String,
    /// The version of Vulkan it speaks.
    pub vulkan: (u32, u32),
    /// Bytes of the memory it works in: its own, or what it may take of the computer's.
    pub memory: u64,
    /// Bytes of the computer's memory a card with its own can reach as well.
    pub shared: u64,
    /// Has what WebGPU cannot do without.
    pub webgpu: bool,
    /// Calculates with 16 bits as well.
    pub halves: bool,
}
impl Card {
    /// Has memory nobody else uses.
    pub fn has_own_memory(&self) -> bool {
        self.kind == Kind::Discrete
    }
}

/// Bytes this process may use on a card, and uses now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub budget: u64,
    pub used: u64,
}

struct Vulkan {
    /// The library: the instance works only as long as it is loaded.
    _entry: Entry,
    instance: Instance,
    cards: Vec<(vk::PhysicalDevice, Card, bool)>,
}
// The instance is never destroyed: this lives as long as the process.
static VULKAN: OnceLock<Result<Vulkan>> = OnceLock::new();

fn failed(e: vk::Result, note: &'static str) -> Error {
    Error::from_cause(ErrorKind::Gpu, e).context(note)
}
fn text(raw: std::result::Result<&CStr, FromBytesUntilNulError>) -> String {
    raw.map(|text| text.to_string_lossy().trim().to_owned())
        .unwrap_or_default()
}

fn open() -> Result<Vulkan> {
    // SAFETY: `libvulkan.so.1` is the loader of the system, whose start and end have no
    // conditions.
    let entry = unsafe { Entry::load() }
        .map_err(|e| Error::from_cause(ErrorKind::NotFound, e).context("Vulkan"))?;
    let application = vk::ApplicationInfo::default()
        .application_name(c"Sumiya")
        .api_version(vk::API_VERSION_1_1);
    let info = vk::InstanceCreateInfo::default().application_info(&application);
    // SAFETY: the structures are complete and outlive the call; no extension is asked for.
    let instance =
        unsafe { entry.create_instance(&info, None) }.map_err(|e| failed(e, "Vulkan"))?;
    // SAFETY: the instance is alive, here and in every call below.
    let found = unsafe { instance.enumerate_physical_devices() }
        .map_err(|e| failed(e, "listing graphics cards"))?;
    let cards = found
        .into_iter()
        .zip(0..)
        .take(16)
        .map(|(device, index)| {
            let (card, budgets) = describe(&instance, device, index);
            (device, card, budgets)
        })
        .collect();
    Ok(Vulkan {
        _entry: entry,
        instance,
        cards,
    })
}

fn describe(instance: &Instance, device: vk::PhysicalDevice, index: u32) -> (Card, bool) {
    let mut driver = vk::PhysicalDeviceDriverProperties::default();
    let mut id = vk::PhysicalDeviceIDProperties::default();
    let mut halves = vk::PhysicalDeviceShaderFloat16Int8Features::default();
    let mut storage = vk::PhysicalDevice16BitStorageFeatures::default();
    // SAFETY: the device belongs to the instance; every structure passed is complete, live
    // and known to devices of Vulkan 1.1. Older ones never see the longer form.
    let (properties, features, memory, extensions) = unsafe {
        let plain = instance.get_physical_device_properties(device);
        let extensions = instance
            .enumerate_device_extension_properties(device)
            .unwrap_or_default();
        if plain.api_version >= vk::API_VERSION_1_1 {
            let mut all = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
            if plain.api_version >= vk::API_VERSION_1_2 {
                all = all.push_next(&mut driver);
            }
            instance.get_physical_device_properties2(device, &mut all);
            let mut all = vk::PhysicalDeviceFeatures2::default().push_next(&mut storage);
            if plain.api_version >= vk::API_VERSION_1_2
                || has(&extensions, khr::shader_float16_int8::NAME)
            {
                all = all.push_next(&mut halves);
            }
            instance.get_physical_device_features2(device, &mut all);
        }
        let features = instance.get_physical_device_features(device);
        let memory = instance.get_physical_device_memory_properties(device);
        (plain, features, memory, extensions)
    };
    let kind = match properties.device_type {
        vk::PhysicalDeviceType::DISCRETE_GPU => Kind::Discrete,
        vk::PhysicalDeviceType::INTEGRATED_GPU => Kind::Integrated,
        vk::PhysicalDeviceType::VIRTUAL_GPU => Kind::Virtual,
        vk::PhysicalDeviceType::CPU => Kind::Software,
        _ => Kind::Other,
    };
    let heaps = &memory.memory_heaps[..memory.memory_heap_count as usize];
    let sum = |own: bool| {
        heaps
            .iter()
            .filter(|h| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL) == own)
            .map(|h| h.size)
            .sum::<u64>()
    };
    let card = Card {
        index,
        name: text(properties.device_name_as_c_str()),
        vendor: properties.vendor_id,
        device: properties.device_id,
        kind,
        uuid: id.device_uuid,
        driver: text(driver.driver_name_as_c_str()),
        version: version(
            properties.vendor_id,
            properties.driver_version,
            &text(driver.driver_info_as_c_str()),
        ),
        vulkan: (
            vk::api_version_major(properties.api_version),
            vk::api_version_minor(properties.api_version),
        ),
        memory: sum(true),
        shared: sum(false),
        webgpu: properties.api_version >= vk::API_VERSION_1_1 && enough(&features),
        halves: features.shader_int16 == vk::TRUE
            && halves.shader_float16 == vk::TRUE
            && storage.storage_buffer16_bit_access == vk::TRUE,
    };
    let budgets =
        properties.api_version >= vk::API_VERSION_1_1 && has(&extensions, ext::memory_budget::NAME);
    (card, budgets)
}

fn has(extensions: &[vk::ExtensionProperties], name: &CStr) -> bool {
    extensions
        .iter()
        .any(|e| e.extension_name_as_c_str() == Ok(name))
}
/// The requirements of Dawn, which is WebGPU for ONNX Runtime. It passes over a card without
/// them, and might end up on the processor.
fn enough(has: &vk::PhysicalDeviceFeatures) -> bool {
    [
        has.robust_buffer_access,
        has.texture_compression_bc
            | (has.texture_compression_etc2 & has.texture_compression_astc_ldr),
        has.shader_uniform_buffer_array_dynamic_indexing,
        has.shader_storage_buffer_array_dynamic_indexing,
        has.shader_sampled_image_array_dynamic_indexing,
        has.shader_storage_image_array_dynamic_indexing,
        has.fragment_stores_and_atomics,
        has.full_draw_index_uint32,
    ]
    .iter()
    .all(|feature| *feature == vk::TRUE)
}

/// The version as its makers write it. `info` is free text, such as `Mesa 26.3.1, radv` or
/// `580.95.05`.
fn version(vendor: u32, packed: u32, info: &str) -> String {
    const NVIDIA: u32 = 0x10de;
    let info = info.split([',', '(']).next().unwrap_or_default().trim();
    if info.bytes().any(|b| b.is_ascii_digit()) {
        return info.to_owned();
    }
    if vendor == NVIDIA {
        let (major, minor) = (packed >> 22, (packed >> 14) & 0xff);
        return format!("{major}.{minor:02}");
    }
    format!(
        "{}.{}.{}",
        vk::api_version_major(packed),
        vk::api_version_minor(packed),
        vk::api_version_patch(packed)
    )
}

fn vulkan() -> Result<&'static Vulkan> {
    VULKAN.get_or_init(open).as_ref().map_err(Clone::clone)
}

/// Every card, software included, in the order of the drivers. Slow the first time.
pub fn cards() -> Result<Vec<Card>> {
    Ok(vulkan()?.cards.iter().map(|(_, c, _)| c.clone()).collect())
}

/// How much of the memory of a card there is for us, considering every other program.
pub fn memory(card: &Card) -> Option<Memory> {
    let vulkan = vulkan().ok()?;
    let (device, _, budgets) = vulkan.cards.get(card.index as usize)?;
    let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
    let mut all = vk::PhysicalDeviceMemoryProperties2::default();
    if *budgets {
        all = all.push_next(&mut budget);
        // SAFETY: the device belongs to the instance and has the extension the longer form
        // comes from; both structures are complete and live.
        unsafe {
            vulkan
                .instance
                .get_physical_device_memory_properties2(*device, &mut all);
        }
    }
    let heaps = all.memory_properties;
    let own = |at: &usize| {
        heaps.memory_heaps[*at]
            .flags
            .contains(vk::MemoryHeapFlags::DEVICE_LOCAL)
    };
    let heaps = 0..heaps.memory_heap_count as usize;
    let mut now = Memory {
        budget: heaps
            .clone()
            .filter(own)
            .map(|at| budget.heap_budget[at])
            .sum(),
        used: heaps.filter(own).map(|at| budget.heap_usage[at]).sum(),
    };
    if now.budget == 0 {
        now.budget = card.memory;
    }
    // The driver counts what this instance made; the kernel, what the whole process has.
    if let Some(used) = in_kernel(card.has_own_memory()) {
        now.used = now.used.max(used);
    }
    Some(now)
}

/// Bytes of graphics memory the kernel has on record for this process, on all cards.
/// Drivers from outside the kernel do not take part.
fn in_kernel(own: bool) -> Option<u64> {
    let mut clients: HashSet<String> = HashSet::new();
    let mut found = None;
    for entry in fs::read_dir("/proc/self/fdinfo").ok()?.flatten() {
        let Ok(text) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let Some((client, bytes)) = drm(&text, own) else {
            continue;
        };
        // Several files can belong to one client.
        if clients.insert(client) {
            found = Some(found.unwrap_or(0) + bytes);
        }
    }
    found
}
/// The client and its memory in one description of an open file, from
/// `Documentation/gpu/drm-usage-stats.rst`.
fn drm(text: &str, own: bool) -> Option<(String, u64)> {
    let lines: HashMap<&str, &str> = text
        .lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.starts_with("drm-"))
        .map(|(name, value)| (name, value.trim()))
        .collect();
    let client = format!(
        "{}/{}",
        lines.get("drm-pdev").unwrap_or(&""),
        lines.get("drm-client-id")?
    );
    let region = |prefix: &str| -> Option<u64> {
        let sizes: Vec<u64> = lines
            .iter()
            .filter_map(|(name, value)| Some((name.strip_prefix(prefix)?, value)))
            .filter(|(region, _)| !own || region.starts_with("vram") || region.starts_with("local"))
            .filter_map(|(_, value)| bytes(value))
            .collect();
        (!sizes.is_empty()).then(|| sizes.iter().sum())
    };
    // Older kernels have only the last one.
    let size = ["drm-resident-", "drm-total-", "drm-memory-"]
        .into_iter()
        .find_map(region)?;
    Some((client, size))
}
fn bytes(value: &str) -> Option<u64> {
    let mut parts = value.split_whitespace();
    let number: u64 = parts.next()?.parse().ok()?;
    let unit = match parts.next() {
        None => 1,
        Some("KiB") => 1 << 10,
        Some("MiB") => 1 << 20,
        Some(_) => return None,
    };
    number.checked_mul(unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_read_like_those_of_their_makers() {
        let packed = (580 << 22) | (95 << 14) | (5 << 6);
        assert_eq!(version(0x10de, packed, "580.95.05"), "580.95.05");
        assert_eq!(version(0x10de, packed, ""), "580.95");
        assert_eq!(
            version(0x1002, 0, "Mesa 26.3.1 (git-1234), x"),
            "Mesa 26.3.1"
        );
        assert_eq!(version(0x5143, 0x80_4000 | 7, ""), "2.4.7");
    }
    #[test]
    fn what_the_kernel_has_on_record() {
        let own = "pos:\t0\ndrm-driver:\tamdgpu\ndrm-pdev:\t0000:03:00.0\ndrm-client-id:\t9\n\
            drm-memory-vram:\t4096 KiB\ndrm-memory-gtt:\t1024 KiB\ndrm-engine-gfx:\t5 ns\n";
        let client = "0000:03:00.0/9".to_owned();
        assert_eq!(drm(own, true), Some((client.clone(), 4 << 20)));
        assert_eq!(drm(own, false), Some((client, 5 << 20)));
        let shared =
            "drm-client-id:\t195\ndrm-total-system:\t30 MiB\ndrm-resident-system:\t20 MiB\n";
        assert_eq!(drm(shared, false), Some(("/195".into(), 20 << 20)));
        assert_eq!(drm(shared, true), None);
        assert_eq!(drm("pos:\t0\nflags:\t02\n", false), None);
        assert_eq!(
            (bytes("7"), bytes("7 GiB?"), bytes("x KiB")),
            (Some(7), None, None)
        );
    }
    #[test]
    fn the_cards_of_this_computer() {
        // A build server may have no driver at all.
        let Ok(cards) = cards() else { return };
        for card in &cards {
            println!("{card:?} {:?}", memory(card));
            assert!(!card.name.is_empty());
            let now = memory(card).unwrap();
            assert!(now.budget > 0);
        }
    }
}
