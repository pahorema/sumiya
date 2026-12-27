//! The calls into Java and back, and nothing else. The compiler cannot check that both sides
//! agree; the rest of the folder has no `unsafe`.
#![allow(unsafe_code)]

pub mod java;
