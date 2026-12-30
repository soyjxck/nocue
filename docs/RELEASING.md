# Building a Windows preview

Use the x64 MSVC toolchain from the [build guide](../README.md#build-from-source). Inno Setup 6 is expected under `%LOCALAPPDATA%\Programs\Inno Setup 6`. To use a different install, pass `-Compiler` with the full path to `ISCC.exe`.

## Prepare the source

1. Update `workspace.package.version` in [Cargo.toml](../Cargo.toml), the standalone fallback in [noCUE.iss](../installer/noCUE.iss), the README links and the release notes. Refresh Cargo.lock with `cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc` and review the changes.
2. Review device coverage against the [service registration](../crates/service/src/main.rs). Keep real-device observations separate from simulation results.
3. Run the following checks on Windows. The fake PC tests use their own named pipes. The default test run skips the interactive checks and long soak tests.

```powershell
cargo fmt --all -- --check
cargo test --locked -p nocue-app -p nocue-engine -p nocue-custody -p nocue-host -p nocue-service -p fake-pc -p nocue-liar -- --test-threads=2
```

To refresh an image without exposing a live desktop, render the demo off screen. Use the filters `home-dark`, `cooling-own-dark`, `lighting-dark` and `screen-dark`. Check the output before replacing the corresponding images in `docs/images`.

```powershell
cargo run --locked -p nocue-app -- --render-demo artifacts\shots home-dark
```

## Package

```powershell
.\tools\package.ps1
```

The script builds the service and app separately with Cargo's locked dependencies, collects licence texts, compiles the installer and calls [source.ps1](../tools/source.ps1). The source archive is read from disk, including newly created files. Keep the working files unchanged during packaging. If new build inputs are added, extend the allowlist and verify that the archive builds in a clean directory.

The files to attach from `artifacts\package` are the matching `noCUE-<version>-x64.exe`, `noCUE-<version>-source.zip` and `SHA256SUMS.txt`. The checksums cover both files. Other builds, logs and local test data can share that directory. Select only the three exact filenames.

## Check the release

- Match the app and service product versions to the tag. Verify the icon in the installer, executable, window and tray, including both warning variants.
- Compare the archive with the public source at the intended tag. Check the README, licence notices, fonts, module files, fixture data and screenshots. Exclude private settings, local history, credentials and personal paths.
- Verify an upgrade on a known setup before claiming hardware coverage. Record the controller, readings and settings checked. Do not override a failed handover to finish an update.
- Publish as a prerelease while compatibility is limited. Check that unauthenticated downloads of the tagged installer and source match the published checksums.
