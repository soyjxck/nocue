# Linux desktop preview

This is a development build for a logged-in Linux desktop user. It uses the same GPUI views, Rust cooling engine, simulator and LCD renderer as Windows. Physical control is disabled on Linux. Keep your existing cooling configuration in place.

## Download for Linux x86-64

[Download noCUE 0.7.0 for Linux](https://github.com/soyjxck/nocue/releases/download/v0.7.0/noCUE-0.7.0-linux-x86_64.tar.gz) and [SHA256SUMS.txt](https://github.com/soyjxck/nocue/releases/download/v0.7.0/SHA256SUMS.txt) into the same directory. From that directory, verify and extract the archive.

```sh
grep '  noCUE-0.7.0-linux-x86_64.tar.gz$' SHA256SUMS.txt | sha256sum --check - &&
tar -xzf noCUE-0.7.0-linux-x86_64.tar.gz &&
cd noCUE-0.7.0-linux-x86_64 &&
./nocue --demo
```

For an extracted download, run the commands below from inside the extracted folder and replace `./artifacts/linux/` with `./`.

## Launch

Use a Wayland or X11 desktop, such as SteamOS Desktop Mode, with a working Vulkan driver, fontconfig and installed sans-serif and monospace fonts. From the checkout after packaging, run one of these commands. The first two demos and the empty service mode skip hardware discovery.

```sh
./artifacts/linux/nocue --demo
./artifacts/linux/nocue --demo --full
./artifacts/linux/nocue --no-hardware
./artifacts/linux/nocue
```

The standard demo has a pump, three radiator fans and three case fans. Try Cooling, Lighting, Screen and Sensors. The full demo includes two displays. The last command enables read-only Corsair discovery and kernel telemetry. Saving a setting cannot change a physical device on Linux. Closing the window ends the session started by the launcher. No system installation or sudo is required.

The launcher follows symbolic links and uses `readlink`, `awk` and Linux `/proc` to check that its own monitor is listening. If a monitor is already running, use `nocue-app` to connect to it. Each user can open one live window and one demo in the same network namespace. If you have no graphical session, run the monitor and `nocuectl` in terminals.

While the service is running, use a second terminal.

```sh
./artifacts/linux/nocuectl --json status
./artifacts/linux/nocuectl --json devices
./artifacts/linux/nocuectl --json sensors
```

For a separate foreground monitor, run `./artifacts/linux/nocue-service --no-hardware` and launch the client with `./artifacts/linux/nocue-app`. Omit the flag to allow read-only discovery. Stop the service with Ctrl+C or SIGTERM. It also stops when its terminal closes, unless you start it with `nohup`. The in-app demo is self-contained and does not start a CLI server.

## Desktop integration

Choosing pictures and backups requires KDE's `kdialog` or, if it is absent, `zenity`. Opening documents uses `xdg-open`.

In **Settings → Appearance**, choose **Liquid Glass** (the default) or **Classic**, then **System**, **Light** or **Dark**. The desktop app saves both choices in `$XDG_CONFIG_HOME/noCUE/appearance.json`, normally `~/.config/noCUE/appearance.json`. Demo choices last until you quit.

In **System** mode, noCUE reads the desktop portal's colour preference with `gdbus` at startup and follows desktop changes where supported. It defaults to dark if no preference is available. To override the portal in this mode, launch with `NOCUE_LOOK=light ./artifacts/linux/nocue` or `NOCUE_LOOK=dark ./artifacts/linux/nocue`.

The package includes a menu entry with demo and empty-service actions. To add it for your account, keep the package together in its final location and run the following from inside that directory. Your desktop session must include `~/.local/bin` in `PATH`. You may need to sign out and back in after changing it.

```sh
data=${XDG_DATA_HOME:-"$HOME/.local/share"}
mkdir -p "$HOME/.local/bin" "$data/applications" "$data/icons/hicolor/scalable/apps"
ln -s "$PWD/nocue" "$HOME/.local/bin/nocue"
ln -s "$PWD/nocue.desktop" "$data/applications/nocue.desktop"
ln -s "$PWD/nocue.svg" "$data/icons/hicolor/scalable/apps/nocue.svg"
```

## Build and test

If your source ZIP extractor did not preserve executable permissions, run `chmod +x installer/linux/nocue installer/linux/package.sh` in the source root first.

Use a recent stable Rust toolchain (tested with Rust 1.100.1), Git, Python 3.11 or newer, a C/C++ toolchain, pkg-config, and development libraries for X11/XCB, Wayland, xkbcommon, xkbcommon-x11 and **fontconfig** (`libfontconfig-dev` on Ubuntu). A rootless Ubuntu 24.04 build environment works on SteamOS. Run the resulting binaries on the host.

The `deck` profile keeps debug assertions and the demo. It optimises dependencies at level 2 and omits debug symbols and incremental builds to save disk space. The first build of GPUI and wgpu can take substantial memory and disk space. The package script defaults to two build jobs. On a memory-constrained Deck use `CARGO_BUILD_JOBS=1 ./installer/linux/package.sh` and `-j1` for the other Cargo commands. For limited internal storage, set `CARGO_TARGET_DIR` to a writable folder on a drive with more free space before building.

```sh
cargo build --locked --workspace --profile deck -j2
./installer/linux/package.sh
python3 installer/linux/test_package.py
python3 installer/linux/smoke.py
python3 installer/linux/test_launcher.py
cargo test --locked --workspace --profile deck -j2 --no-fail-fast -- --test-threads=2
```

The offline checks of the command line and the companion tools need Python 3.11 and Node.js 22 or newer.

```sh
cargo build --locked -p nocuectl -p fake-pc -j2
python3 -B tools/check_offline.py
```

Distribute the whole `artifacts/linux` directory, including `LICENSE.txt`, `THIRD-PARTY.md` and `licenses.txt`. Packaging collects licence texts for the locked Linux dependencies and the embedded Host Grotesk font. The packaged window is named `nocue-app` so its name stays distinct from `nocue` on case-insensitive storage.

Run the tests as an ordinary desktop user with the noCUE service stopped. The launcher tests use stand-ins. The smoke test checks empty inventory, competing startup, Ctrl+C, a closed terminal, a restart after a crash, seven simulated channels, pump failure and recovery, disconnect and reconnect, at least six numeric sensor readings, JPEG output and simulated shutdown handback. For a visual check at 1280×800, use a private desktop to try both demos and `--no-hardware`. Verify the sidebar, fan groups, LCD digits and empty inventory. Check moving, resizing and closing the window on both X11 and Wayland, including a compositor that requires client-side decorations. The demo should open at 1000×700.

## Device scope and permissions

* The service filters Linux HID entries to USB vendor 1b1c. It reads only matching kernel hwmon attributes for Commander PRO (0c10, corsaircpro) and recognized Corsair power supplies (corsairpsu). Kernel sensor reads can cause the kernel driver to query the device. Other products appear as unmanaged. No generic hwmon scan, EC access, USB claims or driver unbinding.
* Optional diagnostics on a hardware test machine only. `hardware-check list` checks interface zero, vendor usage and report lengths for Commander CORE (0c32/0c1c), XT (0c2a) and LINK (0c3f). `hardware-check listen 5` listens passively for supported Commander CORE reports. Unknown descriptors are skipped. The raw transport rejects output and feature commands. Use existing read access or ask the administrator for a read-only ACL on the specific verified interface. Never grant blanket hidraw access. The desktop app needs no raw permissions.
* State lives in `$XDG_STATE_HOME/nocue` (default `~/.local/state/nocue`, private mode 0700). Preferences use `$XDG_CONFIG_HOME/noCUE` (default `~/.config/noCUE`). New key assignments, backups and CSV recordings use owner-only permissions on filesystems that support them. Recordings go in the `noCUE` subfolder of your Documents folder. Check existing files separately.
* Both ends of the abstract Unix socket check the peer UID. Other processes running as the same user share that trust. A lock and socket exclude competing noCUE services for the same session. They cannot exclude unrelated software.
* The physical service registers no writable cooler, lighting or screen families. Stored consent cannot enable them. Before enabling any, verify device identity, individual opt-in, exclusive ownership, emergency cooling, watchdog, disconnect and confirmed handback on a hardware bench. The Deck tests use fixtures and simulated handback only.
* The Linux app has no Local connections page, dashboard, HTTP API, OpenRGB bridge, companion tools or import from iCUE. The command line still works with the Linux monitor.
* Windows tray behavior, global shortcuts and input injection, firmware updates, automatic app updates, Windows notifications, scenes that follow programs, a locked screen or monitors that are off, motherboard and audio integrations and OS thermal actions are unavailable. Linux uses a foreground window. No system service or udev rule is installed.

## References

Protocol and device behavior were checked against [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub/tree/4bf0a064de6a4540d3480e85c2b7d1e39951d601) (udev rules and cc, ccxt, lsh and cpro drivers) and [liquidctl](https://github.com/liquidctl/liquidctl/tree/292dc561361cfbc0cdee155c26662131fe160989) (Commander PRO). Both are GPL-3.0-or-later. See THIRD-PARTY.md for credits. The Linux adapters are independently written in Rust using the [hidraw ABI](https://docs.kernel.org/hid/hidraw.html) and kernel [Commander PRO](https://docs.kernel.org/hwmon/corsair-cpro.html) and [PSU](https://docs.kernel.org/hwmon/corsair-psu.html) sensor interfaces.
