# RustRinth 1.1.0

RustRinth is a native desktop launcher for **Minecraft: Java Edition**. Keep separate game instances, browse Modrinth, install required mod dependencies, and manage Java runtimes from one window.

[Releases](https://github.com/CyNexa/RustRinth/releases) · [Changes since 1.0.0](CHANGELOG.md) · [Report an issue](https://github.com/CyNexa/RustRinth/issues)

**Account support:** RustRinth uses local offline profiles for singleplayer and compatible LAN games. Microsoft sign-in, Realms, and servers that require online authentication are unavailable. Use a licensed copy of Minecraft.

## Install or upgrade

Choose the archive for your platform. Java and game files are downloaded separately. You need an OpenGL-capable graphics driver and internet access for the first setup.

| Platform | Archive | Start |
| --- | --- | --- |
| Windows x86-64 | `RustRinth-1.1.0-windows-x86_64.zip` | Extract the ZIP and open `rustrinth.exe`. |
| Linux x86-64 (experimental) | `RustRinth-1.1.0-linux-x86_64.tar.gz` | Extract the archive and run `./rustrinth` from its folder. |

**Upgrading from 1.0.0:** Stop all games and close the old launcher first. Back up the entire [data folder](#data-and-backups), including worlds and the database. Extract 1.1.0 into a new folder. It reuses your existing data and runs any pending database migrations at startup. Keep the backup if you intend to downgrade.

### Windows

Compare the following output with the archive's `.sha256` file before extracting:

```powershell
Get-FileHash .\RustRinth-1.1.0-windows-x86_64.zip -Algorithm SHA256
```

The portable Windows build is unsigned. Only use files from a source you trust.

### Linux

Use an x86-64 desktop with glibc 2.31 or newer, X11 or Wayland, OpenGL/EGL, system CA certificates and `libxkbcommon`. File pickers need a working desktop portal. `xdg-open` handles links and folders. Download the archive and its `.sha256` file into the same directory, then run:

```sh
sha256sum -c RustRinth-1.1.0-linux-x86_64.tar.gz.sha256
tar -xzf RustRinth-1.1.0-linux-x86_64.tar.gz
cd RustRinth-1.1.0-linux-x86_64
./rustrinth
```

Run as your regular desktop user. The Linux build is experimental; desktop integration and game launches still need native testing.

## First launch

1. Open **Accounts & Java**, create a local profile (3–16 letters, digits or underscores), and make it active.
2. Detect an installed Java runtime, select a custom executable or folder, or download Azul Zulu 17, 21 or 25. Choose the Java major version required by your Minecraft version and loader.
3. In **Library**, select **New Instance**. Choose a Minecraft version and Vanilla, Fabric, Quilt, Forge or NeoForge. Loader availability varies by game version.
4. Open the instance and choose **Add content**. In **Discover**, check the selected target before installing mods, resource packs or shaders. Installing a modpack creates a separate instance.
5. Press **Play**. The download icon in the title bar shows preparation progress. Open it for details or use **Notifications** to review recent results.

Use the instance's **Content** tab to enable, disable, remove or check for updates. **Settings** lets you change artwork, memory, Java, loader settings, JVM arguments and launch hooks. Mods and hooks can run code with your user permissions; install only trusted content.

### While a game is running

Account and Java changes, instance deletion, repairs and cache clearing are locked while a game starts or runs. The active instance is read-only. Browsing, viewing logs and stopping the game remain available. Let a download or write finish before starting another operation.

Exit from Minecraft to save your world normally. **Stop** can forcibly end the game. With **Close on launch** enabled, the launcher cannot collect live logs or run post-exit hooks after it closes. Reopening RustRinth checks tracked processes before unlocking instance changes.

### Keyboard shortcuts

| Shortcut | Action | Shortcut | Action |
| --- | --- | --- | --- |
| `Ctrl+K` | Quick open | `Ctrl+J` | Notifications |
| `Ctrl+1` | Library | `Ctrl+N` | New instance |
| `Ctrl+F` | Discover | `Ctrl+B` | Toggle sidebar |
| `Ctrl+,` | Settings | `Alt+←` / `Alt+→` | Back / forward |

## Data and backups

Find the actual path in **Settings**. The defaults are:

- Windows: `%APPDATA%\rustrinth\RustRinth\data`
- Linux: `$XDG_DATA_HOME/rustrinth` or `~/.local/share/rustrinth`

`instances/` holds worlds, mods and game configurations. `rustrinth.db` holds profiles, settings and instance records. `meta/` holds shared game files and managed Java runtimes. **Deleting an instance also deletes its worlds.** Copy the entire data directory with the launcher and games closed before making major changes. A modpack export is not available in 1.1.0.

## Troubleshooting

- **Launch fails:** Review the instance's **Logs** and check the Java version and loader. Use **Repair Instance** to force verification on the next launch. Repair does not restore deleted worlds.
- **Action disabled:** Check the download icon and game activity. Stop the game or wait for the operation to finish. Only one launcher may manage a data folder.
- **Need help:** Include the launcher version, OS, Java version, loader, steps to reproduce and relevant lines from `launcher_logs/rustrinth.log`. Remove access tokens, usernames and private paths before sharing.

## Build from source

Use current stable Rust with Cargo (edition 2024). Windows needs the MSVC C++ toolchain and a Windows SDK with `rc.exe` on `PATH` for the executable icon and version metadata. On Debian or Ubuntu, install `build-essential`, `pkg-config`, `libx11-dev`, `libxkbcommon-dev`, `libwayland-dev`, `libgl1-mesa-dev` and `libegl1-mesa-dev`.

```sh
cargo test --release --locked
cargo clippy --release --locked --all-targets -- -D warnings
cargo build --release --locked
```

To package a fresh native x86-64 build, run the matching command from the repository root. The packager writes an archive and a SHA-256 checksum to `dist/`.

```sh
# Linux
cargo run --release --locked --example package -- target/release/rustrinth
# Windows
cargo run --release --locked --example package -- target/release/rustrinth.exe
```

## Credits

RustRinth uses Rust, eframe/egui, Tokio and SQLite. Content comes from [Modrinth](https://modrinth.com/) and managed Java runtimes from [Azul](https://www.azul.com/). See the bundled licenses for [Inter](assets/Inter-LICENSE.txt) and [Phosphor Icons](assets/Phosphor-LICENSE.txt).

RustRinth is an independent project. It is not affiliated with or endorsed by Mojang, Microsoft or Modrinth.
