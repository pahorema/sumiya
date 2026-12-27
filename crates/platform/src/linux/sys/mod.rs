//! The calls into Linux the compiler cannot check, and nothing else. Every function here is
//! safe to call with any argument; the rest of the crate has no `unsafe`.
#![allow(unsafe_code)]

pub mod heif;
pub mod input;
pub mod start;

/// glibc's localtime_r keeps using the old zone until tzset checks /etc/localtime.
pub fn refresh_time_zone() {
    unsafe extern "C" {
        fn tzset();
    }
    // SAFETY: tzset takes no arguments and serializes changes to the zone.
    unsafe { tzset() };
}
