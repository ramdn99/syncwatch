//! The two DLL entry points that the MSI calls (apps/desktop/src-tauri/wix/main.wxs).
//!
//! - `SwCheckFolder` (dialogs, and the UI sequence): reads INSTALLDIR and sets `SwFolderFinal`
//!   (the folder SyncWatch goes into, with a trailing backslash) and `SwFolderError` (the
//!   message, empty when the folder is fine). Never fails: the dialog shows the message and the
//!   user picks again.
//! - `SwApplyFolder` (execute sequence, before CostFinalize; also silent installs and the
//!   in-app update): applies the rule to INSTALLDIR, or fails the install with the message.
//!   An empty INSTALLDIR is the default per-user folder (`%LOCALAPPDATA%\Programs\SyncWatch`).

use windows::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLMESSAGE, INSTALLMESSAGE_ERROR, INSTALLMESSAGE_INFO, MSIHANDLE, MsiCloseHandle,
    MsiCreateRecord, MsiGetPropertyW, MsiProcessMessage, MsiRecordSetStringW, MsiSetPropertyW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::disk::{self, wide};
use crate::rule::{self, Refusal};

const ERROR_SUCCESS: u32 = 0;
const ERROR_MORE_DATA: u32 = 234;
const ERROR_INSTALL_FAILURE: u32 = 1603;
const MB_ICONWARNING: i32 = 0x30;

fn get(h: MSIHANDLE, name: &str) -> String {
    let n = wide(name);
    let mut buf = vec![0u16; 512];
    for _ in 0..2 {
        let mut cap = buf.len() as u32;
        // SAFETY: `n` is null-terminated; `buf` has `cap` u16s; MSI writes at most that.
        let r = unsafe {
            MsiGetPropertyW(
                h,
                PCWSTR(n.as_ptr()),
                Some(PWSTR(buf.as_mut_ptr())),
                Some(&mut cap),
            )
        };
        match r {
            ERROR_SUCCESS => {
                let len = (cap as usize).min(buf.len());
                return String::from_utf16_lossy(&buf[..len]);
            }
            ERROR_MORE_DATA => buf = vec![0u16; cap as usize + 1],
            _ => return String::new(),
        }
    }
    String::new()
}

fn set(h: MSIHANDLE, name: &str, value: &str) {
    let (n, v) = (wide(name), wide(value));
    // SAFETY: both strings are null-terminated and outlive the call.
    unsafe {
        MsiSetPropertyW(h, PCWSTR(n.as_ptr()), PCWSTR(v.as_ptr()));
    }
}

fn message(h: MSIHANDLE, kind: INSTALLMESSAGE, text: &str) {
    let (tpl, t) = (wide("[1]"), wide(text));
    // SAFETY: a fresh record handle, closed below; strings are null-terminated.
    unsafe {
        let rec = MsiCreateRecord(1);
        if rec.0 == 0 {
            return;
        }
        // Field 0 is the template, so text with [ ] in it (a folder name) is not formatted.
        MsiRecordSetStringW(rec, 0, PCWSTR(tpl.as_ptr()));
        MsiRecordSetStringW(rec, 1, PCWSTR(t.as_ptr()));
        MsiProcessMessage(h, kind, rec);
        MsiCloseHandle(rec);
    }
}

fn log(h: MSIHANDLE, text: &str) {
    message(h, INSTALLMESSAGE_INFO, &format!("SyncWatch: {text}"));
}

fn with_slash(mut s: String) -> String {
    if !s.ends_with('\\') {
        s.push('\\');
    }
    s
}

fn evaluate(h: MSIHANDLE, picked: &str) -> (Option<String>, Option<Refusal>) {
    let places = disk::places(&get(h, "LocalAppDataFolder"), &get(h, "WindowsFolder"));
    let (fin, refusal) = rule::decide(picked, &places);
    let refusal = refusal.or_else(|| fin.as_deref().and_then(disk::check_disk));
    (fin, refusal)
}

fn check_folder(h: MSIHANDLE) {
    let picked = get(h, "INSTALLDIR");
    if picked.trim().is_empty() {
        set(h, "SwFolderFinal", "");
        set(h, "SwFolderError", "");
        return;
    }
    let (fin, refusal) = evaluate(h, &picked);
    let fin = fin.map(with_slash).unwrap_or_default();
    set(h, "SwFolderFinal", &fin);
    set(
        h,
        "SwFolderError",
        refusal.map(Refusal::message).unwrap_or(""),
    );
    match refusal {
        None => log(
            h,
            &format!("install folder check: \"{picked}\" -> \"{fin}\""),
        ),
        Some(r) => log(
            h,
            &format!("install folder check: \"{picked}\" refused ({r:?})"),
        ),
    }
}

fn apply_folder(h: MSIHANDLE) -> u32 {
    let picked = get(h, "INSTALLDIR");
    if picked.trim().is_empty() {
        log(h, "install folder: the default per-user folder");
        return ERROR_SUCCESS;
    }
    match evaluate(h, &picked) {
        (Some(fin), None) => {
            let fin = with_slash(fin);
            set(h, "INSTALLDIR", &fin);
            log(h, &format!("install folder: \"{picked}\" -> \"{fin}\""));
            ERROR_SUCCESS
        }
        (_, refusal) => {
            let r = refusal.unwrap_or(Refusal::NotFullPath);
            log(
                h,
                &format!(
                    "install folder refused: \"{picked}\" ({r:?}): {}",
                    r.message()
                ),
            );
            message(
                h,
                INSTALLMESSAGE(INSTALLMESSAGE_ERROR.0 | MB_ICONWARNING),
                &format!("{picked}\n\n{}", r.message()),
            );
            ERROR_INSTALL_FAILURE
        }
    }
}

/// Custom action: the dialogs' folder check. Always returns success.
#[unsafe(no_mangle)]
pub extern "system" fn SwCheckFolder(h: MSIHANDLE) -> u32 {
    if std::panic::catch_unwind(|| check_folder(h)).is_err() {
        set(
            h,
            "SwFolderError",
            "The installer could not check that folder. Choose another one.",
        );
    }
    ERROR_SUCCESS
}

/// Custom action: applies the rule before the install starts, or fails it with the message.
#[unsafe(no_mangle)]
pub extern "system" fn SwApplyFolder(h: MSIHANDLE) -> u32 {
    std::panic::catch_unwind(|| apply_folder(h)).unwrap_or(ERROR_INSTALL_FAILURE)
}
