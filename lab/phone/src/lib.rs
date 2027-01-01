//! The lab's phone (README.md): a person's Android phone, worked over ADB in
//! its Wi-Fi settings alone.
//!
//! **What is not ours stays on the phone.** Its screen and its Wi-Fi state name
//! the networks around it and the one that it is joined to. Each script here
//! ([`script`]) cuts its answer down on the phone, to places on the screen and to
//! the link of a network of ours, before anything comes over the cable. What
//! comes is read by [`answer`], which takes that form alone, and no error of
//! either repeats what it read.
//!
//! **What is ours is written down before it is done** ([`owed`]), and taken back
//! at a lease's end ([`phone::Phone::settle`]). Beside that only windows of the
//! settings are closed.
#![forbid(unsafe_code)]

pub mod adb;
pub mod answer;
pub mod owed;
pub mod phone;
pub mod script;

pub type Result<T> = std::result::Result<T, String>;
