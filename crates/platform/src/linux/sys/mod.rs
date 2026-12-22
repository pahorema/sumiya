//! The calls into Linux the compiler cannot check, and nothing else. Every function here is
//! safe to call with any argument; the rest of the crate has no `unsafe`.
#![allow(unsafe_code)]

pub mod heif;
pub mod input;
pub mod schedule;
pub mod start;
pub mod vulkan;
