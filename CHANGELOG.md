# Changelog

Each release has a section `## <version> - <date>`. `scripts/release.ps1` puts the text of
that section into the update offer (`latest.json`). The GitHub release page uses the longer
`docs/release-notes/<version>.md`.

## 0.1.0 - 2026-12-14

First public release, for Windows 11 x64.

- Watch together in sync: everyone plays their own copy of a local file or a torrent. Play,
  pause, seek, speed, audio and subtitle tracks stay in sync for the whole room.
- No SyncWatch server: you join rooms with copy-and-paste invites and four words to compare,
  over your own free Metered relay account.
- Rooms of up to 16 people, with co-hosts. If the host leaves or crashes, the next host takes
  over and the room keeps going.
- Chat with clickable video timestamps.
- Torrents stream while they download and stop all traffic at 100%.
- Installs for your Windows user only, without administrator rights, into the folder you
  choose. Updates are signed, checked and installed from inside the app.
