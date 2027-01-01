//! The lab's phone (README.md): an Android phone, worked over ADB by the commands of
//! its Wi-Fi.
//!
//! **What is not ours stays on the phone.** Its Wi-Fi state and its lists name
//! the networks around it and the one that it is joined to. Each script here
//! ([`script`]) cuts its answer down on the phone, to the link of a network of ours
//! or a word, before anything comes over the cable. What comes is read by
//! [`answer`], which takes that form alone, and no error of either repeats what it
//! read.
//!
//! **What is ours is written down before it is done** ([`owed`]), and taken back
//! at a lease's end ([`phone::Phone::settle`]).
#![forbid(unsafe_code)]

pub mod adb;
pub mod answer;
pub mod owed;
pub mod phone;
pub mod script;

pub type Result<T> = std::result::Result<T, String>;
