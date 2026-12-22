//! What an input device can do and how it stands now. The numbers are those of
//! `linux/input.h`.
use rustix::{
    fd::{AsFd, AsRawFd},
    io::{Errno, Result},
};

/// Bits, the lowest first: one for each key or axis.
pub struct Bits([u8; 96]);
impl Bits {
    pub fn has(&self, at: u16) -> bool {
        let at = usize::from(at);
        self.0
            .get(at / 8)
            .is_some_and(|byte| byte & (1 << (at % 8)) != 0)
    }
}

impl From<[u8; 96]> for Bits {
    fn from(bits: [u8; 96]) -> Self {
        Self(bits)
    }
}

/// `struct input_absinfo`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Axis {
    pub value: i32,
    pub lowest: i32,
    pub highest: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

impl Axis {
    #[cfg(test)]
    pub fn new(value: i32, lowest: i32, highest: i32) -> Self {
        Self {
            value,
            lowest,
            highest,
            ..Self::default()
        }
    }
}

/// The number of a request that reads `size` bytes from an input device.
const fn read(number: u32, size: usize) -> u32 {
    // Direction, size, `E`, number, on every architecture we build for.
    (2 << 30) | ((size as u32) << 16) | (0x45 << 8) | number
}
fn ask<T>(device: impl AsFd, number: u32, into: &mut T) -> Result<()> {
    let device = device.as_fd().as_raw_fd();
    // SAFETY: the request says how many bytes it writes, which is the size of `into`, made
    // of plain numbers. A file of another kind refuses it.
    let done = unsafe {
        libc::ioctl(
            device,
            read(number, size_of::<T>()) as _,
            std::ptr::from_mut(into),
        )
    };
    if done >= 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error()
            .raw_os_error()
            .map_or(Errno::IO, Errno::from_raw_os_error))
    }
}

/// The keys (1) or the axes (3) a device has.
pub fn has(device: impl AsFd, kind: u32) -> Result<Bits> {
    let mut bits = Bits([0; 96]);
    ask(device, 0x20 + kind, &mut bits.0)?;
    Ok(bits)
}
/// The keys held down.
pub fn held(device: impl AsFd) -> Result<Bits> {
    let mut bits = Bits([0; 96]);
    ask(device, 0x18, &mut bits.0)?;
    Ok(bits)
}
pub fn axis(device: impl AsFd, axis: u16) -> Result<Axis> {
    let mut found = Axis::default();
    ask(device, 0x40 + u32::from(axis), &mut found)?;
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requests_have_the_numbers_of_the_kernel() {
        assert_eq!(size_of::<Axis>(), 24);
        // EVIOCGABS(ABS_X) and EVIOCGKEY(96).
        assert_eq!(read(0x40, 24), 0x8018_4540);
        assert_eq!(read(0x18, 96), 0x8060_4518);
        let file = std::fs::File::open("/dev/null").unwrap();
        assert!(axis(&file, 0).is_err());
    }
}
