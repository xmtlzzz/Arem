//! Shared, renderer-neutral runtime for Arem.
//!
//! This crate is deliberately free of GPUI and `raw-window-handle`: the Win32
//! service, the Studio process and the future headless runtime all resolve menus
//! through these types so there is exactly one implementation of the shell
//! pipeline.

pub mod diagnostics;
pub mod folders;
pub mod inspector;
pub mod message;
pub mod native_bridge;
pub mod notepad;
pub mod policy;
pub mod service;
pub mod settings;
pub mod taskbar;
pub mod ticket;
