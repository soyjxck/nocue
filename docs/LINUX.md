# Linux desktop preview

This is a development build for a logged-in Linux desktop user. It uses the same GPUI views, Rust cooling engine, simulator and LCD renderer as Windows. Physical control is disabled on Linux. Keep your existing cooling configuration in place.

## Launch

From the checkout in SteamOS Desktop Mode, run one of these commands. The first two demos and the empty service mode skip hardware discovery.

```sh
./artifacts/linux/nocue --demo
./artifacts/linux/nocue --demo --full
./artifacts/linux/nocue --no-hardware
./artifacts/linux/nocue
```

The standard demo has a pump, three radiator fans and three case fans. Try Cooling, Lighting, Screen and Sensors. The full demo includes two displays. The last command enables read-only Corsair discovery and kernel telemetry. Closing the window ends the session. No system installation or sudo is required.

While the service is running, use a second terminal.

```sh
./artifacts/linux/nocuectl --json status
./artifacts/linux/nocuectl --json devices
./artifacts/linux/nocuectl --json sensors
```

For a separate foreground monitor, run `./artifacts/linux/nocue-service --no-hardware` and launch the client with `./artifacts/linux/noCUE`. Omit the flag to allow read-only discovery. Stop the service with Ctrl+C or SIGTERM. It also stops when its terminal closes, unless you start it with `nohup`. The in-app demo is self-contained and does not start a CLI server.

## Build and test

Use a recent stable Rust toolchain (tested with Rust 1.100.1), Git, a C/C++ toolchain, pkg-config, and development libraries for X11/XCB, Wayland, xkbcommon and xkbcommon-x11. The pinned soyjxck/gpui fork uses Vulkan. Run with a working desktop Vulkan driver, fontconfig and installed sans-serif and monospace fonts. The app uses KDE's kdialog to choose pictures and backups, and xdg-open to open files. A rootless Ubuntu 24.04 build environment works on SteamOS. Run the resulting binaries on the host.

```sh
cargo build --locked --workspace --profile deck -j2
./installer/linux/package.sh
python3 installer/linux/smoke.py
python3 installer/linux/test_launcher.py
cargo test --locked --workspace --profile deck -j2 --no-fail-fast -- --test-threads=2
```

The offline checks of the command line and the companion tools need Python 3.11 and Node.js 22 or newer.

```sh
cargo build --locked -p nocuectl -p fake-pc -j2
python3 -B tools/check_offline.py
```

The package is the entire `artifacts/linux` directory. The deck profile keeps debug assertions and the demo, without debug symbols or incremental builds. The smoke test needs Python 3 and a stopped noCUE service. It checks empty inventory, competing startup, Ctrl+C, a closed terminal, a restart after a crash, seven simulated channels, pump failure and recovery, disconnect and reconnect, sensor values, JPEG output and simulated shutdown handback. For a visual check at 1280×800, start each mode on a private desktop of that size and verify the sidebar, fan groups, LCD digits and empty inventory. The demo should open at 1000×700.

## Device scope and permissions

* The service filters Linux HID entries to USB vendor 1b1c. It reads only matching kernel hwmon attributes for Commander PRO (0c10, corsaircpro) and recognized Corsair power supplies (corsairpsu). Kernel sensor reads can cause the kernel driver to query the device. Other products appear as unmanaged. No generic hwmon scan, EC access, USB claims or driver unbinding.
* Optional diagnostics on a hardware test machine only. `hardware-check list` checks interface zero, vendor usage and report lengths for Commander CORE (0c32/0c1c), XT (0c2a) and LINK (0c3f). `hardware-check listen 5` listens passively for supported Commander CORE reports. Unknown descriptors are skipped. The raw transport rejects output and feature commands. Use existing read access or ask the administrator for a read-only ACL on the specific verified interface. Never grant blanket hidraw access. The desktop app needs no raw permissions.
* State lives in `$XDG_STATE_HOME/nocue` (default `~/.local/state/nocue`, private mode 0700). Preferences use `$XDG_CONFIG_HOME/noCUE` (default `~/.config/noCUE`). Only you can read the key assignments and backups that noCUE writes. Both ends of the abstract Unix socket check the peer UID. Other processes running as the same user share that trust. A lock and socket exclude competing noCUE services for the same session. They cannot exclude unrelated software.
* The physical service registers no writable cooler, lighting or screen families. Stored consent cannot enable them. Before enabling any, verify device identity, individual opt-in, exclusive ownership, emergency cooling, watchdog, disconnect and confirmed handback on a hardware bench. The Deck tests use fixtures and simulated handback only.
* Windows tray behavior, global shortcuts and input injection, firmware updates, automatic app updates, Windows notifications, scenes that follow programs, a locked screen or monitors that are off, motherboard and audio integrations and OS thermal actions are unavailable. Linux uses a foreground window. No system service or udev rule is installed.

## References

Protocol and device behavior were checked against [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub/tree/4bf0a064de6a4540d3480e85c2b7d1e39951d601) (udev rules and cc, ccxt, lsh and cpro drivers) and [liquidctl](https://github.com/liquidctl/liquidctl/tree/292dc561361cfbc0cdee155c26662131fe160989) (Commander PRO). Both are GPL-3.0-or-later. See THIRD-PARTY.md for credits. The Linux adapters are independently written in Rust using the [hidraw ABI](https://docs.kernel.org/hid/hidraw.html) and kernel [Commander PRO](https://docs.kernel.org/hwmon/corsair-cpro.html) and [PSU](https://docs.kernel.org/hwmon/corsair-psu.html) sensor interfaces.
