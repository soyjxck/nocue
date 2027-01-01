# Building a Windows preview

Use the x64 MSVC toolchain from the [build guide](../README.md#build-from-source). Inno Setup 6 is expected under `%LOCALAPPDATA%\Programs\Inno Setup 6`. To use a different install, pass `-Compiler` with the full path to `ISCC.exe`.

## Prepare the source

1. Update `workspace.package.version` in [Cargo.toml](../Cargo.toml), the standalone fallback in [noCUE.iss](../installer/noCUE.iss), the README links and the release notes. Refresh Cargo.lock with `cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc` and review the changes.
2. Review device coverage against the [service registration](../crates/service/src/main.rs). Keep real-device observations separate from simulation results.
3. Run the following checks on Windows. The fake PC tests use their own named pipes. The default test run skips the interactive checks and long soak tests.

```powershell
cargo fmt --all -- --check
.\tools\source.ps1 -CheckOnly
cargo build --locked -p nocuectl -p fake-pc
python -B tools/test_control.py
python -B tools/test_companions.py
python -B tools/test_slipstream.py
cargo test --locked -p nocue-user python_migration_restores_an_inactive_scene_and_its_assignments -- --ignored
python -B tools/test_firmware_report.py
python -B -m unittest discover -s integrations/keyboard
python -B -m unittest discover -s integrations/home-assistant/tests
python -B -m unittest discover -s integrations/migration
python -B -m unittest discover -s integrations/smart-lights
python -B -m unittest discover -s integrations/stream-deck/test
node --test crates/app/src/integrations/dashboard.test.cjs crates/app/src/integrations/studio/test.cjs integrations/audio/test.cjs integrations/audio/listening.test.cjs integrations/fan-control/curves.test.cjs integrations/displays/edge.test.cjs integrations/displays/editor.test.cjs integrations/displays/elite.test.cjs integrations/keyboard/editor.test.js integrations/keyboard/profile.test.js integrations/keyboard/onboard.test.js integrations/stream-deck/test/inspector.test.mjs integrations/stream-deck/test/stream-deck.test.mjs
cargo test --locked -p nocue-audio -p nocue-core -p nocuectl -- --test-threads=1
dotnet run --project integrations/fan-control/tests/Simulation.csproj
cargo test --locked -p nocue-board -p nocue-bragi -p nocue-headset -p nocue-hydro -p nocue-lcd -p nocue-legacy -p nocue-link -p nocue-peripheral -p nocue-psu -- --test-threads=2
cargo test --locked -p nocue-app -p nocue-engine -p nocue-custody -p nocue-host -p nocue-service -p fake-pc -p nocue-liar -- --test-threads=2
```

The Fan Control simulation needs the .NET 10 SDK. Run the [AIMB-788 simulation](../integrations/board-pwm/README.md#test-without-susi) with MSVC and no vendor SDK. For `nocue-audio.exe`, use `--help` and synthetic tests during automated checks. Live listening and EQ changes require a separate manual test. The source check verifies the archive in memory without overwriting a previous package. For more simulated device coverage, run the extended fault tests in a debug build. Record the seed with any failure.

```powershell
$env:NOCUE_LIAR_ROUNDS = '12'
$env:NOCUE_LIAR_SEED = '20270101'
cargo test --locked -p nocue-liar long -- --ignored --nocapture --test-threads=1
```

To refresh an image without exposing a live desktop, render the demo off screen. Use the filters `home-dark`, `cooling-own-dark`, `lighting-dark` and `screen-dark`. Check the output before replacing the corresponding images in `docs/images`.

```powershell
cargo run --locked -p nocue-app -- --render-demo artifacts\shots home-dark
```

## Package

```powershell
.\tools\package.ps1
```

The script builds the service, app and command line separately with Cargo's locked dependencies, collects licence texts, compiles the installer and calls [source.ps1](../tools/source.ps1). The source archive is read from disk, including newly created files. Keep the working files unchanged during packaging. If new build inputs are added, extend the allowlist and verify that the archive builds in a clean directory.

Use `.\tools\package.ps1 -Development` to write unsigned builds under `artifacts\package\development` and preserve existing release checksums. Test **Settings → Open guide**, relative links, the demo CLI and MCP initialization from the staged files. Review [the companion file list](../installer/integrations.iss). Exclude local bridge credentials and personal profiles. Build companion ZIPs and the Fan Control plugin separately using their guides. Validate Stream Deck with Elgato's tools before offering a one-click package.

For the official release use `.\tools\package.ps1 -SignUpdate`. The files to attach from `artifacts\package` are the matching `noCUE-<version>-x64.exe`, `noCUE-<version>-x64.exe.sig`, `noCUE-<version>-source.zip` and `SHA256SUMS.txt`. The checksums cover all three files. Other builds, logs and local test data can share that directory. Select only the four exact filenames.

## Update signatures

The official Windows preview uses a detached ECDSA P-256 signature over the SHA-256 of the final installer. The 64-byte signature is the two fixed-width integers in Windows CNG format. The [public key](../crates/app/assets/update-key.bin) is a 72-byte ECCPUBLICBLOB with SHA-256 `4164c1d1661b9e046858eb666794bb404b96bba53e18204f5dd96191eb3ef856`. Windows can still show an unknown publisher because this project signature is separate from Authenticode.

Keep the installer and its matching `.exe.sig` in the same folder. To check them without launching the installer, run the [verification script](../tools/verify-update.ps1) from a trusted source checkout. It uses the pinned public key.

```powershell
.\tools\verify-update.ps1 -Installer "$HOME\Downloads\noCUE-0.4.0-x64.exe"
```

Ordinary local builds do not require a key and cannot be offered as official updates. The [signing script](../tools/sign-update.ps1) opens the non-exportable Windows user key `noCUE.Release.P256.v1` and compares its public half to the pin before signing. Future releases need access to this Windows profile and key. For key rotation, ship a release carrying the new public key signed by the old key first. Loss of the old key requires a new manual install from a trusted source.

## Check the release

The in-app updater reads the 50 most recent entries in the public GitHub releases feed. Use a tag of the form `v0.4.0` with a matching workspace version and one uploaded installer named `noCUE-0.4.0-x64.exe` plus its matching `.exe.sig`. Verify each asset’s `browser_download_url`, byte count and `sha256:` digest against the build before announcing the release. Missing digests, conflicting versions and files over 100 MiB block updates. Keep drafts unpublished until all assets are ready. Publish a new version for corrections. The updater never downgrades or replaces an equal version.

Check **Manual**, **Notify** and **Automatic** with a test account and a simulated service. Confirm that a failed download or cancelled Windows prompt leaves the current installation usable. **Automatic** should open Setup only after an explicit Quit with a verified installer ready. The normal closing, sign-out and shutdown paths must never launch it.

- Match the app and service product versions to the tag. Verify the icon in the installer, executable, window and tray, including both warning variants.
- Compare the archive with the public source at the intended tag. Check the README, licence notices, fonts, module files, fixture data and screenshots. Exclude private settings, local history, credentials and personal paths.
- Verify an upgrade on a known setup before claiming hardware coverage. Record the controller, readings and settings checked. Do not override a failed handover to finish an update.
- Publish as a prerelease while compatibility is limited. Check that unauthenticated downloads of the tagged installer and source match the published checksums.
