<div align="center">

# Noteon

**A local-first workspace for notes, pages, and databases.**

Capture ideas, organize projects, and shape your workspace on Windows and Android. Work offline and sync selected pages across your local network without an account.

[![Windows](https://img.shields.io/badge/Windows-10%2B-0078D4?logo=windows&logoColor=white)](https://github.com/kargalar/noteon/releases/latest) [![Release](https://img.shields.io/github/v/release/kargalar/noteon?color=6B8E4E)](https://github.com/kargalar/noteon/releases/latest) [![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE) [![Written in Rust](https://img.shields.io/badge/Rust-2024-000000?logo=rust&logoColor=white)](https://www.rust-lang.org/)

[Download for Windows ↓](https://github.com/kargalar/noteon/releases/latest) · [Build from source](#build-from-source) · [Report an issue](https://github.com/kargalar/noteon/issues)

</div>

## A quieter place to think

Noteon brings flexible pages, block-based writing, and database views into one desktop workspace. Open pages side by side, arrange panels to fit your workflow, and keep working offline. The workspace is stored in a local SQLite database.

## Features

- Create nested pages with searchable icons, covers, favorites, and custom properties.
- Write with text, headings, lists, to-dos, quotes, callouts, code, dividers, images, and videos.
- Arrange blocks in resizable columns and move them by dragging.
- Open pages in tabs and split the workspace into resizable panels.
- Turn a page into a database with table, gallery, and board views, custom properties, and sorting.
- Search page titles and content with SQLite full-text search.
- Import and export Markdown, and create consistent SQLite backups.
- Customize the light and dark themes, accent color, and font size.
- Save changes automatically and keep media files inside Noteon’s local data folder.

## Install

Download the latest **Noteon for Windows** archive from [GitHub Releases](https://github.com/kargalar/noteon/releases/latest), extract it, and run `Noteon.exe`. The packaged app does not require Rust to be installed.

Video playback requires FFmpeg tools (`ffmpeg` and `ffplay`) on `PATH`. Other features work without them.

## Build from source

Install the Rust MSVC toolchain and the **Desktop development with C++** workload from Visual Studio Build Tools. Then run:

```powershell
cargo run --release
```

To validate and package a Windows release build:

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
.\scripts\package.ps1
```

`Cargo.lock` pins dependency versions. Dependencies are downloaded during the first build; Noteon itself runs locally and does not require an internet connection.

### Android

Use JDK 17, Android SDK Platform 35, and NDK 28.2.13676358. Set `JAVA_HOME` to the JDK and `ANDROID_HOME` to the SDK, then build the APK from the repository root.

```powershell
rustup target add aarch64-linux-android x86_64-linux-android
.\mobile\gradlew.bat -p mobile assembleDebug
```

The APK is created at `mobile/app/build/outputs/apk/debug/app-debug.apk` and supports Android 7.0 and later on ARM64 and x86-64.

## Sync across Windows and Android

1. Connect the computer and phone to the same local network. Keep Noteon open on both.
2. In Windows Noteon, open **Sync** and tick the pages to share. A selected page includes its subpages and database records.
3. Click **Pair a device**. On Android, open **Sync → Scan QR code** and point the camera at the code. The scanner can also open an image of the QR code.
4. The first sync copies the selected pages. Afterward, Noteon checks about every 15 seconds while the phone app is active and schedules a background check every 30 minutes. Android can defer background checks. Noteon sends changed pages and any attachments the other device still needs.

After pairing, closing the Windows window leaves sync running in the notification area. From the Noteon icon, choose **Open Noteon** or **Stop sync and exit**. The computer needs to be awake and on the same local network as the phone.

In **Workspace settings → Data**, turn on **Start in the background when I sign in to Windows** to start Noteon in the notification area at sign-in. The setting is off by default.

Edits work in both directions. From Android, mark a new phone page in **Share phone pages** to add it to the Windows sync scope. Manage the ongoing scope in Windows. Clearing a selection keeps the existing copies and stops future changes from syncing unless an ancestor is still selected.

If both devices edit the same page before syncing, open **Sync** on the phone and choose which version to keep. Pairing codes expire after two minutes. Use **Unpair** to revoke a device from Windows.

To use the Assistant on Android, enable **Allow this phone to use Codex** next to the paired device in Windows **Sync**, then open **More → Assistant** on Android. Keep the Windows app open with Codex set up. Requests use the computer’s Codex account and availability, and note tools read and edit the phone’s workspace. You can stop a run or undo its note edits from the Android panel.

If the devices cannot see each other, check that the Wi-Fi does not isolate clients and that Noteon can receive connections on your private Windows network. Sync uses TCP and UDP port 42739.

## Shortcuts

| Shortcut | Action |
| --- | --- |
| Ctrl+N | Create a page |
| Ctrl+K | Search the workspace |
| Ctrl+S | Save now or retry after an error |
| Alt+Left / Alt+Right | Navigate page history |
| Enter | Split at the cursor and create a block |
| Shift+Enter | Insert a line break in the current block |
| Enter in a table cell | Create a record and focus its Name |
| Tab / Shift+Tab in a table | Move to the next / previous editable property |
| Ctrl+Z / Ctrl+Y | Undo / redo in the active text field |

Type `/` in an empty block to search available block types. Right-click a block or page for its context menu. Middle-click a page to open it in a new tab; drag tabs to split panels. Drag a cover image to adjust its crop, and drag media edges to resize media blocks.

Choose **Sort → Custom** in a database table, then drag a record's icon to change its position. Custom order is saved and restored when you switch back from another sort.

## Data and backups

By default, Noteon stores the workspace in the `data` folder next to `Noteon.exe`. Keep this folder with the executable when moving the app. On first launch, an existing workspace in `%LOCALAPPDATA%\Kargalar\Noteon\data` is moved automatically when it is on the same drive, or copied when it is on a different drive. The exact location is shown in Settings. To choose a different data folder, set `NOTEON_DATA_DIR` before launching Noteon:

```powershell
$env:NOTEON_DATA_DIR = 'D:\Notes\Noteon'
.\dist\Noteon\Noteon.exe
```

Use **Settings → Back up workspace** to create a consistent database backup. On either device, use **Settings → Restore a workspace backup** to select a backup file. Noteon saves a recovery copy of the current database before restoring. Keep imported attachments with the workspace data. The local database is not encrypted.

## Performance

The sidebar and editor virtualize long lists. Noteon loads page contents on demand, fetches block text in indexed batches, and renders only visible rows. SQLite operations, search, file transfers, and file dialogs run on a worker thread. The benchmark creates 10,000 pages and nearly 120,000 blocks; results and limits are documented in [docs/PERFORMANCE.md](docs/PERFORMANCE.md).

## License

Noteon is licensed under the MIT License. See [LICENSE](LICENSE).

See the [icon picker credits](assets/picker-icons.LICENSE.md) and the [Other icon font license](assets/other-icons.LICENSE.md) for bundled icon assets.
