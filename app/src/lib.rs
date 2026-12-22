//! JAFNA (Just Another Fucking Notes App): a dead simple notes app for Android.
//!
//! `note` and `store` are plain Rust. `list` and `editor` are the two screens, built from
//! Android's own widgets. The `Java_...` functions in them are methods of the two activity classes
//! that `xtask` generates; Android calls them on its UI thread.

#[cfg(target_os = "android")]
mod editor;
#[cfg(target_os = "android")]
mod list;
#[cfg(target_os = "android")]
mod lock;
#[cfg(target_os = "android")]
mod theme;
#[cfg(target_os = "android")]
mod ui;

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod note;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod store;
