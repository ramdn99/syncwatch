# ADR 0015: Per-user MSI installer

Status: accepted (Milestone 9, 2026-11-19).

## Context

The maintainer decided:
- the installer is an `.msi` that installs everything SyncWatch needs, with nothing else
  required from the user;
- releases go to GitHub with a version tag;
- there is no code signing certificate.

Tauri 2 builds MSIs with WiX Toolset 3.14.

## Decision

### Per-user MSI, no administrator rights

Tauri's own MSI template is `InstallScope="perMachine"`: it installs under Program Files and
needs an administrator (a UAC prompt). SyncWatch ships a copy of that template
(`apps/desktop/src-tauri/wix/main.wxs`, from tauri-bundler 2.10.4, MIT OR Apache-2.0). Every
change is marked `SyncWatch:` in the file:
- **Per-user install:**
  - `InstallScope="perUser"` and `InstallPrivileges="limited"`: the package asks for no
    elevation (summary word count 10);
  - `ALLUSERS=2` with `MSIINSTALLPERUSER=1`, Microsoft's "single package authoring": Windows
    Installer maps the Program Files folder to `%LOCALAPPDATA%\Programs`, so the app installs to
    `%LOCALAPPDATA%\Programs\SyncWatch` without a UAC prompt.
- **Desktop shortcut:** optional, through the property `INSTALLDESKTOPSHORTCUT` (default `1`;
  `0` skips it in a silent install). The Start menu shortcut is always created.
- **Removing your data on uninstall:** `msiexec /x <msi> REMOVEUSERDATA=1` runs
  `syncwatch.exe --cleanup-user-data` before the files are removed. This never happens on an
  upgrade.

`scripts/verify-package.ps1` checks `ALLUSERS`, `MSIINSTALLPERUSER` and the privilege bit.
Whether a standard (non-admin) user really gets no prompt has to be checked on a standard
account; Windows Sandbox runs as an administrator (`docs/clean-machine-test.md`).

### Install folder (2026-12-14)

**Before:** the wizard already had WixUI's "Destination Folder" page (default
`%LOCALAPPDATA%\Programs\SyncWatch\`), but it used the picked folder as is: picking `D:\Apps`
put the files loose in `D:\Apps`, and nothing stopped Program Files (the per-user install would
then fail half-way with an access error).

**The rule** (`crates/msi-actions/src/rule.rs`, unit-tested):
- a picked folder gets a `SyncWatch` folder inside it: `D:\Apps` -> `D:\Apps\SyncWatch`,
  `D:\` -> `D:\SyncWatch`;
- a folder already named `SyncWatch` (any case, trailing backslash or not) is used as is:
  `D:\Apps\syncwatch\` -> `D:\Apps\syncwatch`. The rule is idempotent, so applying it again
  (the Next button, the execute sequence, an update) never adds a second folder;
- refused, with a message, and the user picks again: Program Files and Program Files (x86) (from
  the shell's known folders: in a per-user install the MSI's own `ProgramFiles64Folder` points
  to `%LOCALAPPDATA%\Programs`), the Windows folder, the root of the system drive
  (`C:\SyncWatch`), network (UNC) and device (`\\?\`) paths, mapped network and CD/DVD drives,
  missing drives, relative paths, invalid names, paths over 200 characters, SyncWatch's own data
  folder (`%LOCALAPPDATA%\SyncWatch`, which `REMOVEUSERDATA=1` deletes), a folder holding a
  portable copy (`portable.flag`), and any folder this user cannot write to (a test folder is
  created and removed in the nearest existing folder). Nothing here can trigger UAC: the package
  still asks for no elevation, and a refused folder never reaches the install.

**Where it runs:** a custom action DLL (`crates/msi-actions`, Rust, static CRT, imports only
system DLLs). It sits in the MSI's Binary table and is never installed:
- `SwCheckFolder` runs in the dialogs. On the folder page, **Change...** then OK, and **Next**,
  put the final path into the field (a Property control event, so the field refreshes).
  **Next** on a refused folder shows the message (`SwFolderRefusedDlg`) and stays on the page.
  The Ready page says "SyncWatch will be installed in <folder>" before **Install**.
- `SwApplyFolder` runs in the execute sequence, after AppSearch and before CostFinalize. It
  applies the rule to `INSTALLDIR` from the command line (`msiexec /i ... INSTALLDIR=D:\Apps
  /qn`) or from the remembered value. On a refused folder it fails the install (exit 1603) with
  the message in the log.
- The dialog flow is our own `SwUI_InstallDir` (in `main.wxs`) instead of WixUI_InstallDir,
  because WixUI's Next button rows cannot be reordered around a check. It uses the same WixUI
  dialogs, and only the folder page's texts and the Ready text change (`wix/en-US.wxl`).

**Remembered folder:** `HKCU\Software\SyncWatch\SyncWatch\InstallDir`, a per-user value that
the template already wrote and read back with AppSearch. Effects:
- The in-app update (`msiexec /i <msi> /passive AUTOLAUNCHAPP=True`, no folder given) and a
  manual upgrade install into the remembered folder. In the wizard, an upgrade skips the folder
  page (`WIX_UPGRADE_DETECTED`), so it cannot move or duplicate SyncWatch. The major upgrade
  then leaves exactly one product and one Apps entry.
- Repair and uninstall use the installed product's own folder.

**Uninstall:** Windows Installer removes only the files it installed, and the install folder
only when it is empty (`RemoveFolder`). In a chosen folder that already held the user's files,
those files and the folder stay. A folder the installer created is removed.

**Build:** tauri-bundler starts candle with a cleared environment, and it installs every DLL
it finds next to `syncwatch.exe` in `target\release`. So `build-release.ps1` builds the
DLL into `target\msi-actions`, deletes any copy from `target\release`, and writes a copy of
`main.wxs` with the DLL's absolute path in place of `$(env.SYNCWATCH_MSI_ACTIONS)`.
`verify-package.ps1` checks:
- the embedded DLL is the one just built;
- both custom actions are present and in the right sequence positions;
- the dialog events are there;
- the Ready text shows `[INSTALLDIR]`;
- the installed files are only the expected ones.

### WebView2: bootstrapper embedded (revised 2026-12-14)

- The MSI embeds Microsoft's Evergreen bootstrapper (`MicrosoftEdgeWebview2Setup.exe`,
  1.9 MB). The MSI runs it only when no WebView2 runtime is
  registered (`NOT(REMOVE OR INSTALLED_WEBVIEW2_VERSION)`, deferred, as the installing user);
  it then downloads and installs the runtime, so that case needs internet.
- **Why:** Windows 11 always has WebView2, and Windows 10 gets it through Windows Update, so
  the offline installer almost never ran but made up 83% of the package: 295 MB of a 338.9 MiB
  MSI by 2026-12-14 (205 MB of 262 MB at first; Microsoft's installer keeps growing).
- **Not faster to install in the Sandbox:** the about 2-minute wait there is Windows
  Installer's software restriction policy check of the UNSIGNED package, and it does not
  depend on size: 121 s with this 58.9 MB test MSI, 123 s with the 338 MB one (Sandbox run
  2026-12-14, `install-0.0.1.log`). Code signing is the likely fix (unproven).
- **Size:** the MSI is now 58.8 MiB (61,657,088 bytes, 0.1.0 at 81ba122 plus this change); the
  rest is libmpv (116 MB uncompressed) and syncwatch.exe (24 MB).
- **Cost:** a Windows 10 PC without WebView2 and without internet cannot finish the install.
  SyncWatch needs internet for rooms anyway.
- **Pinned, no download at build time (2026-12-14, later the same day):** at first
  `webviewInstallMode: embedBootstrapper` let tauri-bundler fetch the bootstrapper. Release dry
  run 1 then failed: `failed to bundle project: timeout: global`. tauri-bundler 2.10.3 (CLI
  2.12.3):
  - deletes `target\release\wix\x64` at the start of every MSI build;
  - then downloads `https://go.microsoft.com/fwlink/p/?LinkId=2124703` into it, with no hash
    or signature check;
  - has no option for a local file.

  So no cache survives a build. Now:
  - `webviewInstallMode` is `skip`, so the bundler does nothing for WebView2;
  - our template embeds the bootstrapper itself (the same Binary and `InvokeBootstrapper`
    action, `/silent /install`) from `$(env.SYNCWATCH_WEBVIEW2_BOOTSTRAPPER)`;
  - `build-release.ps1` fills in that path after checking the file's SHA-256 against the pin
    and its Microsoft signature, and fails if the bundler's log shows a download from Microsoft.

  The pin in `third_party/pins.json` is the versioned file the link redirected to on
  2026-12-14:
  - `.../filestreamingservice/files/6bc1cc9e-830a-4e02-b84e-12837808139d/MicrosoftEdgeWebview2Setup.exe`;
  - version 1.3.327.25, SHA-256 `AA0D34BC...2577`;
  - the same bytes as in the MSIs built earlier that day.

  `fetch-third-party.ps1` downloads it into `third_party\cache\webview2` (git-ignored) and
  checks the hash and the signature.

  `verify-package.ps1` reads the embedded bytes out of the MSI's Binary table and checks the
  pinned SHA-256 and Microsoft's Authenticode signature on exactly those bytes. It also checks
  that no offline installer is embedded.

  The bootstrapper downloads the newest runtime when it runs, so an older bootstrapper is fine.
  To move to a newer one, pin it deliberately (URL and SHA-256).
- **Before:** `offlineInstaller` (no internet needed, 205-295 MB).

### Upgrades

- **UpgradeCode:** fixed at `b04c9e7e-3415-4c46-8dcf-6b4e8ddd2472` in `tauri.conf.json`. It
  must never change.
- **Major upgrade:** Tauri's `MajorUpgrade` (`Schedule="afterInstallInitialize"`) removes the
  old version and installs the new one in one transaction.
- **Downgrades** are refused with a message, and same-version reinstalls are allowed.
- The MSI version is the app version (`major.minor.patch`, each part within the MSI limits:
  255.255.65535).

### Removing user data

An MSI cannot easily ask a question during uninstall. So:
- **Settings, About, "Remove all my SyncWatch data...":** after a confirmation, SyncWatch starts
  `syncwatch.exe --cleanup-user-data --wait` and quits. The helper waits until the WebView2
  profile is free (up to 60 s), then removes:
  - the data folder (`%LOCALAPPDATA%\SyncWatch`, or `<exe>\data` in portable mode);
  - the two Credential Manager entries (relay setup and identity).

  It never touches the install folder (test `removes_the_data_folder_and_only_it`).
- **Uninstall with `REMOVEUSERDATA=1`** does the same, from the command line.
- A normal uninstall keeps the data. The user guide says so.

### What the package contains (`verify-package.ps1` checks every item)

- **The app:**
  - `syncwatch.exe` (static CRT, rustls only);
  - `libmpv-2.dll` (the pinned shinchiro build);
  - `vulkan\vulkan-1.dll`;
  - `fonts\NotoSans-*.ttf`;
  - `default-config.toml`.
- **`licenses\`:**
  - SyncWatch GPL-3.0;
  - third-party notices;
  - GPL and codec notes;
  - the Rust crate report (cargo-about);
  - mpv Copyright and LICENSE.GPL;
  - FFmpeg LICENSE.md and COPYING.GPLv3;
  - libass COPYING;
  - the Vulkan runtime license;
  - the Noto Sans, Inter and Space Grotesk OFL;
  - Lucide.

  The license files are pinned by SHA-256 in `third_party/pins.json`.
- **Not separate files:** the UI fonts (Space Grotesk, Inter) and Lucide are part of the app's
  embedded web assets.
- **`default-config.toml`:** read only on the first start, as default settings. It never holds
  credentials or server addresses (a test and the package check).
- **The WebView2 bootstrapper:** inside the MSI, as a binary that runs only when needed.

### Build path and prerequisites

- `scripts/build-release.ps1` is the only release build. It stages the files, generates a
  Tauri config overlay with the resources, runs `tauri build --bundles msi`, and makes:
  - `SyncWatch-<version>-x64.msi`;
  - `SyncWatch-Portable-<version>-x64.zip` (an extra artifact, not attached to releases);
  - `SHA256SUMS`.
  It keeps every step's full output in `dist\release\<version>\logs`.
- **Nothing to install or enable on the build machine:**
  - Tauri downloads WiX 3.14 by itself and verifies it by SHA-256;
  - the MSI built on Windows 11 with the default optional features;
  - cargo-about 0.9.3 was already present for the license report.

## Sandbox findings (2026-11-20)

- A per-user install's Add/Remove Programs entry is under **HKLM** `...\Uninstall\{ProductCode}`.
  The product data is under the user's SID in `Installer\UserData`, and it is published in
  HKCU `Installer\Products`. Check "installed" through the Windows Installer API, not one
  registry key.
- The major upgrade leaves exactly one product. `CleanupUserData` runs deferred and
  impersonated, as the signed-in user, before `RemoveFiles`. It removes the data folder and
  the Credential Manager entries, and writes `%TEMP%\SyncWatch-cleanup.log`. Without
  `REMOVEUSERDATA`, everything is kept.
- Each install spends about 2 minutes in Windows Installer's software restriction policy check
  of the unsigned 337 MB package (in the sandbox). Details: `docs/clean-machine-test.md`.

## Consequences

- No UAC prompt on install, upgrade (including the in-app updater) or uninstall.
- One install per Windows user. A second user installs it again.
- The MSI is large because of the offline WebView2 installer: 262 MB with the 205 MB
  installer of 2026-11-19, 337 MB with the 280 MB one Tauri downloaded on 2026-11-20. Tauri
  fetches Microsoft's current installer at each build, so it is not pinned by hash.
  `verify-package.ps1` checks instead that the embedded file carries a valid Microsoft
  signature.
- Unsigned: Windows SmartScreen warns on first download ("More info", then "Run anyway").
  The README and the user guide explain it.
- The template is a copy. When Tauri's template changes, diff it against
  `tauri-bundler/src/bundle/windows/msi/main.wxs` and carry the `SyncWatch:` changes over.
