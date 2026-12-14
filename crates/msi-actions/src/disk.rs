//! The checks that need the real disk: the drive, a file in the way, a portable copy, and
//! whether this user can write there (the MSI never asks for administrator rights, so a folder
//! the user can't write to would only fail later, half-way through the install).

use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::{GUID, PCWSTR};

use crate::rule::{FOLDER_NAME, Places, Refusal};

const DRIVE_UNKNOWN: u32 = 0;
const DRIVE_NO_ROOT_DIR: u32 = 1;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_CDROM: u32 = 5;

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn known_folder(id: &GUID) -> Option<String> {
    // SAFETY: a valid GUID pointer; the returned buffer is freed with CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// The refused places for this user. Program Files comes from the shell's known folders: the
/// MSI's own ProgramFiles64Folder points to `%LOCALAPPDATA%\Programs` in a per-user install.
pub fn places(local_app_data: &str, windows: &str) -> Places {
    let data_folder = if local_app_data.trim().is_empty() {
        String::new()
    } else {
        Path::new(local_app_data)
            .join(FOLDER_NAME)
            .to_string_lossy()
            .into_owned()
    };
    Places {
        program_files: [&FOLDERID_ProgramFiles, &FOLDERID_ProgramFilesX86]
            .into_iter()
            .filter_map(known_folder)
            .collect(),
        windows: windows.to_string(),
        data_folder,
    }
}

/// The drive, a file in the way, a portable copy, and permission to write. `final_dir` comes
/// from [`crate::rule::final_folder`] (absolute, local, normalized).
pub fn check_disk(final_dir: &str) -> Option<Refusal> {
    let root: String = final_dir
        .chars()
        .take(2)
        .chain(std::iter::once('\\'))
        .collect();
    let w = wide(&root);
    // SAFETY: a null-terminated UTF-16 string that outlives the call.
    let kind = unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) };
    match kind {
        DRIVE_UNKNOWN | DRIVE_NO_ROOT_DIR => return Some(Refusal::DriveMissing),
        DRIVE_REMOTE | DRIVE_CDROM => return Some(Refusal::NotLocalDrive),
        _ => {}
    }
    let dir = Path::new(final_dir);
    if dir.exists() && !dir.is_dir() {
        return Some(Refusal::IsAFile);
    }
    if dir.join("portable.flag").is_file() {
        return Some(Refusal::PortableCopy);
    }
    // The nearest folder that exists: Windows Installer creates the rest there.
    let mut base: PathBuf = dir.to_path_buf();
    while !base.exists() {
        match base.parent() {
            Some(p) => base = p.to_path_buf(),
            None => return Some(Refusal::DriveMissing),
        }
    }
    if !base.is_dir() {
        return Some(Refusal::IsAFile);
    }
    if can_write(&base) {
        None
    } else {
        Some(Refusal::NotWritable)
    }
}

/// Creates and removes an empty test folder in `dir`: the same right Windows Installer needs
/// to create the install folder (or to add files to it).
fn can_write(dir: &Path) -> bool {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let probe = dir.join(format!(
        ".syncwatch-write-test-{}-{nanos}",
        std::process::id()
    ));
    match std::fs::create_dir(&probe) {
        Ok(()) => {
            let _ = std::fs::remove_dir(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Storage::FileSystem::GetLogicalDrives;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sw-msi-actions-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn a_writable_folder_passes_and_nothing_is_left_behind() {
        let d = temp("ok");
        assert_eq!(check_disk(&s(&d.join("SyncWatch"))), None);
        assert_eq!(
            check_disk(&s(&d.join("a").join("b").join("SyncWatch"))),
            None
        );
        assert_eq!(
            std::fs::read_dir(&d).unwrap().count(),
            0,
            "the write test cleaned up"
        );
        std::fs::create_dir(d.join("SyncWatch")).unwrap();
        std::fs::write(d.join("SyncWatch").join("notes.txt"), "mine").unwrap();
        assert_eq!(check_disk(&s(&d.join("SyncWatch"))), None);
        assert_eq!(std::fs::read_dir(d.join("SyncWatch")).unwrap().count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_in_the_way_is_refused() {
        let d = temp("file");
        std::fs::write(d.join("SyncWatch"), "x").unwrap();
        assert_eq!(check_disk(&s(&d.join("SyncWatch"))), Some(Refusal::IsAFile));
        std::fs::write(d.join("Apps"), "x").unwrap();
        assert_eq!(
            check_disk(&s(&d.join("Apps").join("SyncWatch"))),
            Some(Refusal::IsAFile)
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_portable_copy_is_refused() {
        let d = temp("portable");
        std::fs::create_dir(d.join("SyncWatch")).unwrap();
        std::fs::write(d.join("SyncWatch").join("portable.flag"), "").unwrap();
        assert_eq!(
            check_disk(&s(&d.join("SyncWatch"))),
            Some(Refusal::PortableCopy)
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_missing_drive_is_refused() {
        // SAFETY: no arguments.
        let used = unsafe { GetLogicalDrives() };
        let free = (0..26u32).rev().find(|i| used & (1 << i) == 0);
        if let Some(i) = free {
            let letter = char::from(b'A' + i as u8);
            assert_eq!(
                check_disk(&format!(r"{letter}:\Apps\SyncWatch")),
                Some(Refusal::DriveMissing)
            );
        }
    }

    #[test]
    fn program_files_and_the_data_folder_come_from_windows() {
        let p = places(r"C:\Users\me\AppData\Local\", r"C:\WINDOWS\");
        assert!(
            p.program_files
                .iter()
                .any(|f| f.to_ascii_lowercase().ends_with("program files"))
        );
        assert!(
            p.program_files
                .iter()
                .any(|f| f.to_ascii_lowercase().ends_with("program files (x86)"))
        );
        assert_eq!(p.data_folder, r"C:\Users\me\AppData\Local\SyncWatch");
        assert_eq!(places("", "").data_folder, "");
    }

    #[test]
    fn program_files_is_refused_on_this_pc() {
        let p = places("", r"C:\Windows");
        let pf = p.program_files[0].clone();
        assert_eq!(crate::rule::decide(&pf, &p).1, Some(Refusal::ProgramFiles));
    }
}
