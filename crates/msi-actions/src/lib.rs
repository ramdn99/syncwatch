//! Windows Installer custom actions for the SyncWatch MSI (ADR 0015).
//!
//! The install folder rule: a folder the user picks gets a `SyncWatch` folder inside it,
//! unless it is already named `SyncWatch`; folders that need administrator rights, network
//! folders and SyncWatch's own data folder are refused (the MSI is per-user and never asks for
//! elevation). [`rule`] is the pure logic; [`disk`] looks at the real folder; `msi` holds the
//! two DLL entry points that `apps/desktop/src-tauri/wix/main.wxs` calls.

pub mod rule;

#[cfg(windows)]
pub mod disk;
#[cfg(windows)]
mod msi;
