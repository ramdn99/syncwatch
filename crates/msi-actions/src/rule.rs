//! The install folder rule, without any I/O.
//!
//! - `D:\Apps` -> `D:\Apps\SyncWatch`, `D:\` -> `D:\SyncWatch`;
//! - a folder already named `SyncWatch` (any case, trailing backslash or not) is used as is:
//!   `D:\Apps\syncwatch\` -> `D:\Apps\syncwatch`;
//! - refused: network (UNC) and device paths, relative paths, invalid names, paths that are too
//!   long, Program Files, the Windows folder, the root of the system drive and SyncWatch's own
//!   data folder. [`crate::disk`] adds the checks that need the real disk (drive type,
//!   permission to write, a file in the way, a portable copy).

/// The folder name the rule adds.
pub const FOLDER_NAME: &str = "SyncWatch";

/// Longest accepted install folder. The longest installed relative path is 35 characters
/// (`licenses\Vulkan-Runtime-LICENSE.txt`), so every file stays under MAX_PATH (260).
pub const MAX_FOLDER_LEN: usize = 200;

/// Why a folder is refused. [`Refusal::message`] is the text the installer shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    NotFullPath,
    InvalidName,
    Network,
    DevicePath,
    TooLong,
    ProgramFiles,
    WindowsFolder,
    SystemDriveRoot,
    DataFolder,
    DriveMissing,
    NotLocalDrive,
    IsAFile,
    PortableCopy,
    NotWritable,
}

impl Refusal {
    /// The message shown in the installer's dialog (and written to the MSI log).
    pub fn message(self) -> &'static str {
        match self {
            Self::Empty => "Enter a folder, such as D:\\Apps.",
            Self::NotFullPath => {
                "Enter a full folder path that starts with a drive letter, such as D:\\Apps."
            }
            Self::InvalidName => {
                "That folder name is not allowed in Windows. Choose another folder, such as D:\\Apps."
            }
            Self::Network => {
                "SyncWatch can't be installed in a network folder. Choose a folder on one of this PC's own drives, such as D:\\Apps."
            }
            Self::DevicePath => "Enter a normal folder path, such as D:\\Apps.",
            Self::TooLong => {
                "That folder path is too long. Choose a shorter one, such as D:\\Apps."
            }
            Self::ProgramFiles => {
                "Program Files needs administrator rights, and SyncWatch installs without them. Choose a folder of your own, such as D:\\Apps or a folder in your user folder."
            }
            Self::WindowsFolder => {
                "The Windows folder needs administrator rights, and SyncWatch installs without them. Choose a folder of your own, such as D:\\Apps."
            }
            Self::SystemDriveRoot => {
                "SyncWatch can't go directly on the Windows drive (that needs administrator rights). Choose a folder inside it, such as C:\\Apps, or another drive."
            }
            Self::DataFolder => {
                "SyncWatch keeps your settings in that folder, so the program can't go there. Choose another folder, such as D:\\Apps."
            }
            Self::DriveMissing => "That drive isn't available. Choose a folder on another drive.",
            Self::NotLocalDrive => {
                "Choose a folder on one of this PC's own drives (not a network or CD/DVD drive)."
            }
            Self::IsAFile => "There is a file with that name. Choose a folder.",
            Self::PortableCopy => {
                "That folder holds a portable copy of SyncWatch. Choose another folder, or delete the portable copy first."
            }
            Self::NotWritable => {
                "You don't have permission to write to that folder, and SyncWatch installs without administrator rights. Choose a folder of your own, such as D:\\Apps or a folder in your user folder."
            }
        }
    }
}

/// Folders that are refused, as Windows reports them for this user.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// Program Files (64-bit and x86).
    pub program_files: Vec<String>,
    /// The Windows folder; its drive is the system drive.
    pub windows: String,
    /// SyncWatch's data folder (`%LOCALAPPDATA%\SyncWatch`).
    pub data_folder: String,
}

/// A local absolute path: drive letter (upper case) and its folder names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Parsed {
    drive: char,
    parts: Vec<String>,
}

impl Parsed {
    fn render(&self) -> String {
        if self.parts.is_empty() {
            format!("{}:\\", self.drive)
        } else {
            format!("{}:\\{}", self.drive, self.parts.join("\\"))
        }
    }
}

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn parse(input: &str) -> Result<Parsed, Refusal> {
    let s = input.trim().trim_matches('"').trim();
    if s.is_empty() {
        return Err(Refusal::Empty);
    }
    let s = s.replace('/', "\\");
    if s.starts_with("\\\\?\\") || s.starts_with("\\\\.\\") || s.starts_with("\\??\\") {
        return Err(Refusal::DevicePath);
    }
    if s.starts_with("\\\\") {
        return Err(Refusal::Network);
    }
    let mut chars = s.chars();
    let (Some(d), Some(':')) = (chars.next(), chars.next()) else {
        return Err(Refusal::NotFullPath);
    };
    if !d.is_ascii_alphabetic() {
        return Err(Refusal::NotFullPath);
    }
    let rest = chars.as_str();
    // "D:" alone means the drive; "D:Apps" is relative to the drive's current folder.
    if !rest.is_empty() && !rest.starts_with('\\') {
        return Err(Refusal::NotFullPath);
    }
    let mut parts: Vec<String> = Vec::new();
    for raw in rest.split('\\') {
        match raw {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => {
                // Windows drops trailing dots and spaces from names.
                let name = raw.trim_end_matches(['.', ' ']);
                if name.is_empty()
                    || name.chars().any(|c| c < ' ' || "<>:\"|?*".contains(c))
                    || RESERVED.contains(
                        &name
                            .split('.')
                            .next()
                            .unwrap_or("")
                            .trim_end()
                            .to_ascii_uppercase()
                            .as_str(),
                    )
                {
                    return Err(Refusal::InvalidName);
                }
                parts.push(name.to_string());
            }
        }
    }
    Ok(Parsed {
        drive: d.to_ascii_uppercase(),
        parts,
    })
}

/// Normalizes a folder the user typed or picked: trims spaces and quotes, `/` to `\`, resolves
/// `.` and `..`, drops repeated and trailing backslashes (`D:\` stays `D:\`).
pub fn normalize(input: &str) -> Result<String, Refusal> {
    parse(input).map(|p| p.render())
}

/// The folder SyncWatch goes into for a picked folder (no trailing backslash, except a root).
pub fn final_folder(picked: &str) -> Result<String, Refusal> {
    let mut p = parse(picked)?;
    let named = p
        .parts
        .last()
        .is_some_and(|n| n.eq_ignore_ascii_case(FOLDER_NAME));
    if !named {
        p.parts.push(FOLDER_NAME.to_string());
    }
    let out = p.render();
    if out.chars().count() > MAX_FOLDER_LEN {
        return Err(Refusal::TooLong);
    }
    Ok(out)
}

fn upper(s: &str) -> String {
    s.chars().flat_map(char::to_uppercase).collect()
}

/// True when `path` is `base` or inside it (case-insensitive, both normalized).
pub fn is_within(path: &str, base: &str) -> bool {
    let (Ok(p), Ok(b)) = (parse(path), parse(base)) else {
        return false;
    };
    p.drive == b.drive
        && p.parts.len() >= b.parts.len()
        && p.parts
            .iter()
            .zip(&b.parts)
            .all(|(x, y)| upper(x) == upper(y))
}

/// The refusal for a final folder in a protected place, if any.
pub fn check_place(final_dir: &str, places: &Places) -> Option<Refusal> {
    let p = match parse(final_dir) {
        Ok(p) => p,
        Err(r) => return Some(r),
    };
    if places
        .program_files
        .iter()
        .any(|pf| !pf.trim().is_empty() && is_within(final_dir, pf))
    {
        return Some(Refusal::ProgramFiles);
    }
    if !places.windows.trim().is_empty() {
        if is_within(final_dir, &places.windows) {
            return Some(Refusal::WindowsFolder);
        }
        if let Ok(w) = parse(&places.windows)
            && w.drive == p.drive
            && p.parts.len() <= 1
        {
            return Some(Refusal::SystemDriveRoot);
        }
    }
    if !places.data_folder.trim().is_empty() && is_within(final_dir, &places.data_folder) {
        return Some(Refusal::DataFolder);
    }
    None
}

/// The whole rule without the disk: the final folder, or why the pick is refused. The final
/// folder is also returned with a refusal when it could be worked out, so the dialog can show
/// where SyncWatch would have gone.
pub fn decide(picked: &str, places: &Places) -> (Option<String>, Option<Refusal>) {
    match final_folder(picked) {
        Ok(f) => {
            let r = check_place(&f, places);
            (Some(f), r)
        }
        Err(r) => (None, Some(r)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Places {
        Places {
            program_files: vec![r"C:\Program Files".into(), r"C:\Program Files (x86)".into()],
            windows: r"C:\WINDOWS".into(),
            data_folder: r"C:\Users\me\AppData\Local\SyncWatch".into(),
        }
    }

    fn ok(picked: &str) -> String {
        final_folder(picked).unwrap()
    }

    #[test]
    fn the_examples_from_the_brief() {
        assert_eq!(ok(r"D:\Apps"), r"D:\Apps\SyncWatch");
        assert_eq!(ok(r"D:\"), r"D:\SyncWatch");
        assert_eq!(ok(r"D:\Apps\SyncWatch"), r"D:\Apps\SyncWatch");
        assert_eq!(ok(r"D:\Apps\syncwatch\"), r"D:\Apps\syncwatch");
    }

    #[test]
    fn the_name_check_ignores_case_and_trailing_backslashes() {
        assert_eq!(ok(r"D:\Apps\SYNCWATCH"), r"D:\Apps\SYNCWATCH");
        assert_eq!(ok(r"D:\Apps\sYnCwAtCh\\\"), r"D:\Apps\sYnCwAtCh");
        assert_eq!(ok(r"D:\Apps\"), r"D:\Apps\SyncWatch");
        assert_eq!(ok(r"D:\Apps\\"), r"D:\Apps\SyncWatch");
        assert_eq!(ok(r"D:\SyncWatch\"), r"D:\SyncWatch");
        // Only the last folder counts, and only the exact name.
        assert_eq!(ok(r"D:\SyncWatch\Apps"), r"D:\SyncWatch\Apps\SyncWatch");
        assert_eq!(ok(r"D:\SyncWatch2"), r"D:\SyncWatch2\SyncWatch");
        assert_eq!(ok(r"D:\My SyncWatch"), r"D:\My SyncWatch\SyncWatch");
    }

    #[test]
    fn the_rule_is_idempotent() {
        for p in [
            r"D:\Apps",
            r"D:\",
            r"D:\Apps\syncwatch\",
            r"e:/x/y/",
            r"C:\Users\me\AppData\Local\Programs\SyncWatch\",
        ] {
            let once = ok(p);
            assert_eq!(ok(&once), once, "{p}");
        }
    }

    #[test]
    fn paths_are_normalized() {
        assert_eq!(ok("  \"d:/Apps/\"  "), r"D:\Apps\SyncWatch");
        assert_eq!(ok(r"D:"), r"D:\SyncWatch");
        assert_eq!(ok(r"D:\Apps\.\Tools\..\"), r"D:\Apps\SyncWatch");
        assert_eq!(ok(r"D:\..\.."), r"D:\SyncWatch");
        assert_eq!(ok(r"D:\Apps.\x "), r"D:\Apps\x\SyncWatch");
        assert_eq!(normalize(r"D:\Apps\\x\").unwrap(), r"D:\Apps\x");
        assert_eq!(normalize(r"d:\").unwrap(), r"D:\");
    }

    #[test]
    fn network_device_and_relative_paths_are_refused() {
        assert_eq!(final_folder(r"\\server\share\Apps"), Err(Refusal::Network));
        assert_eq!(final_folder(r"\\server\share"), Err(Refusal::Network));
        assert_eq!(final_folder("//server/share/Apps"), Err(Refusal::Network));
        assert_eq!(final_folder(r"\\?\C:\Apps"), Err(Refusal::DevicePath));
        assert_eq!(final_folder(r"\\.\C:\Apps"), Err(Refusal::DevicePath));
        assert_eq!(
            final_folder(r"\\?\UNC\server\share"),
            Err(Refusal::DevicePath)
        );
        assert_eq!(final_folder(r"Apps"), Err(Refusal::NotFullPath));
        assert_eq!(final_folder(r"\Apps"), Err(Refusal::NotFullPath));
        assert_eq!(final_folder(r"D:Apps"), Err(Refusal::NotFullPath));
        assert_eq!(final_folder(r"1:\Apps"), Err(Refusal::NotFullPath));
        assert_eq!(final_folder(""), Err(Refusal::Empty));
        assert_eq!(final_folder("   "), Err(Refusal::Empty));
    }

    #[test]
    fn invalid_names_are_refused() {
        for p in [
            r"D:\Ap<ps",
            r"D:\a|b",
            r"D:\what?",
            r"D:\a*",
            r"D:\x\CON",
            r"D:\nul.txt",
            r"D:\com1",
            r"D:\...",
        ] {
            assert_eq!(final_folder(p), Err(Refusal::InvalidName), "{p}");
        }
        assert_eq!(ok(r"D:\CONTENT"), r"D:\CONTENT\SyncWatch");
    }

    #[test]
    fn too_long_paths_are_refused() {
        let long = format!(r"D:\{}", "a".repeat(MAX_FOLDER_LEN));
        assert_eq!(final_folder(&long), Err(Refusal::TooLong));
        let fits = format!(r"D:\{}", "a".repeat(MAX_FOLDER_LEN - 3 - 10));
        assert!(final_folder(&fits).is_ok());
    }

    #[test]
    fn admin_only_places_are_refused() {
        let p = places();
        let refused = |picked: &str| decide(picked, &p).1;
        assert_eq!(refused(r"C:\Program Files"), Some(Refusal::ProgramFiles));
        assert_eq!(refused(r"c:\program files\"), Some(Refusal::ProgramFiles));
        assert_eq!(
            refused(r"C:\Program Files\SyncWatch"),
            Some(Refusal::ProgramFiles)
        );
        assert_eq!(
            refused(r"C:\Program Files (x86)\Tools"),
            Some(Refusal::ProgramFiles)
        );
        assert_eq!(refused(r"C:\Windows"), Some(Refusal::WindowsFolder));
        assert_eq!(
            refused(r"C:\windows\System32"),
            Some(Refusal::WindowsFolder)
        );
        assert_eq!(refused(r"C:\"), Some(Refusal::SystemDriveRoot));
        assert_eq!(refused(r"C:"), Some(Refusal::SystemDriveRoot));
        assert_eq!(refused(r"c:\syncwatch"), Some(Refusal::SystemDriveRoot));
        assert_eq!(
            refused(r"C:\Users\me\AppData\Local"),
            Some(Refusal::DataFolder)
        );
        assert_eq!(
            refused(r"C:\Users\me\AppData\Local\SyncWatch"),
            Some(Refusal::DataFolder)
        );
        assert_eq!(
            refused(r"C:\Users\me\AppData\Local\SyncWatch\logs"),
            Some(Refusal::DataFolder)
        );
        // The final folder is still reported, so the dialog shows where it would have gone.
        assert_eq!(
            decide(r"C:\Program Files", &p).0.as_deref(),
            Some(r"C:\Program Files\SyncWatch")
        );
        assert_eq!(decide(r"\\srv\x", &p), (None, Some(Refusal::Network)));
    }

    #[test]
    fn ordinary_places_are_accepted() {
        let p = places();
        for (picked, want) in [
            (r"D:\Apps", r"D:\Apps\SyncWatch"),
            (r"D:\", r"D:\SyncWatch"),
            (r"C:\Apps", r"C:\Apps\SyncWatch"),
            (
                r"C:\Program Files Tools",
                r"C:\Program Files Tools\SyncWatch",
            ),
            (r"C:\Windows2", r"C:\Windows2\SyncWatch"),
            (
                r"C:\Users\me\AppData\Local\Programs",
                r"C:\Users\me\AppData\Local\Programs\SyncWatch",
            ),
            (
                r"C:\Users\me\AppData\Local\SyncWatchOld",
                r"C:\Users\me\AppData\Local\SyncWatchOld\SyncWatch",
            ),
        ] {
            assert_eq!(
                decide(picked, &p),
                (Some(want.to_string()), None),
                "{picked}"
            );
        }
    }

    #[test]
    fn is_within_compares_whole_names() {
        assert!(is_within(r"C:\Program Files\x", r"c:\program files\"));
        assert!(is_within(r"C:\Program Files", r"C:\Program Files"));
        assert!(!is_within(r"C:\Program Files (x86)", r"C:\Program Files"));
        assert!(!is_within(r"D:\Program Files", r"C:\Program Files"));
        assert!(!is_within(r"\\srv\x", r"C:\"));
    }

    #[test]
    fn every_refusal_has_a_message() {
        for r in [
            Refusal::Empty,
            Refusal::NotFullPath,
            Refusal::InvalidName,
            Refusal::Network,
            Refusal::DevicePath,
            Refusal::TooLong,
            Refusal::ProgramFiles,
            Refusal::WindowsFolder,
            Refusal::SystemDriveRoot,
            Refusal::DataFolder,
            Refusal::DriveMissing,
            Refusal::NotLocalDrive,
            Refusal::IsAFile,
            Refusal::PortableCopy,
            Refusal::NotWritable,
        ] {
            let m = r.message();
            assert!(m.len() > 20 && m.ends_with('.'), "{r:?}");
            // Shown through a formatted Text control: no [ ] or { } that MSI would expand.
            assert!(!m.contains(['[', ']', '{', '}']), "{r:?}");
        }
    }
}
