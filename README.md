# SyncWatch

Watch videos together, in sync, with friends on other computers. Peer to peer, for Windows 11
(x64).

- Everyone plays their **own copy** of the video (a local file, or a torrent each person
  downloads). The video itself is never sent to anyone.
- Play, pause, seek, speed, audio and subtitle tracks stay in sync for everyone in the room.
- Chat with clickable video timestamps.
- Rooms of up to 16 people. The host can make co-hosts. If the host leaves or crashes, the
  next host in line takes over and everyone keeps watching (no server involved).
- No SyncWatch server: you connect with your own free Metered.ca TURN/STUN account and invite
  people with a copy-and-paste invite.
- Dark interface, bundled player (libmpv): no codecs or other software to install.

## Download

**[Download the latest release](https://github.com/ramdn99/syncwatch/releases/latest)**: the
file is `SyncWatch-<version>-x64.msi`.

You need Windows 11 x64 (Windows 10 is untested), WebView2 (built into Windows 11), and your own
free [Metered](https://www.metered.ca/) account for the relay servers: each person in a room
needs one.

## Install

1. Download `SyncWatch-<version>-x64.msi` from the
   [latest release](https://github.com/ramdn99/syncwatch/releases/latest).
2. Run it. **Windows SmartScreen** may say "Windows protected your PC", because the installer
   is not code-signed. Click **More info**, check that the app is SyncWatch, then click **Run
   anyway**.
3. The first page can take about 2 minutes to appear while Windows checks the unsigned
   installer. Wait; don't start it twice.
4. Keep the default folder (`%LOCALAPPDATA%\Programs\SyncWatch`) or click **Change...**.
   SyncWatch goes into a **SyncWatch** folder inside the folder you pick (`D:\Apps` becomes
   `D:\Apps\SyncWatch`); a folder already named SyncWatch is used as it is. Folders that need
   administrator rights, such as Program Files, are refused. It installs for your Windows user
   only and never asks for administrator rights.
5. Start SyncWatch and set up your Metered account when it asks.

To check the download, compare `Get-FileHash` of the MSI with the SHA-256 in the release
notes or in `SHA256SUMS`.

SyncWatch checks this repository's releases when it starts and offers signed updates, which
install into the same folder. You can turn that off in Settings, About.

The user guide is in [docs/user-guide.md](docs/user-guide.md).

## Build from source

You need Windows x64, Rust (stable, MSVC), Visual Studio Build Tools, Node.js with pnpm, and
PowerShell 7. The full list, the libmpv files and every step are in
[docs/build-guide.md](docs/build-guide.md). In short:

```
pwsh -NoProfile -File scripts/check-dev-env.ps1 -Milestone 1
pwsh -NoProfile -File scripts/fetch-third-party.ps1
pnpm install
cargo test --workspace
pnpm --dir apps/desktop tauri dev
```

Release builds come only from `scripts/build-release.ps1`.

## License

SyncWatch is licensed under the GNU General Public License v3.0 (see [LICENSE](LICENSE)). It
bundles libmpv, a GPL build of mpv that includes FFmpeg and libass, and other components under
their own licenses; see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

Some video and audio formats may be covered by patents in some countries. See
[docs/legal-notes.md](docs/legal-notes.md) (not legal advice).
