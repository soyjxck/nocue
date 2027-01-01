# noCUE for Stream Deck

Display readings and control noCUE 0.2.2 or later on the same Windows PC. This is a standalone plugin for the Stream Deck desktop app 7.1 or newer. It uses ordinary keys. Dials, Multi Actions and Key Logic are outside this release.

## Set up

1. For the plugin folder shipped with noCUE or a manual ZIP, follow [Manual setup](#manual-setup). If you have a trusted `.streamDeckPlugin` built with Elgato's packer, open it and confirm installation in Stream Deck.
2. In the noCUE Windows app, turn on **Settings → Local connections → Dashboard and API**. Keep the app in the tray. Repeat this step after quitting and reopening noCUE. The demo has no API.
3. In Stream Deck, expand **noCUE** and drag an action onto a key. Select the key to choose its settings. You can give it a short label of up to ten characters. Leave the key image at its default so the live display can update.
4. For a read-only check, add **Sensor** and pick a reading that also appears on the [local dashboard](http://127.0.0.1:6744/). Press the key to refresh.

The [local API](../../docs/INTEGRATIONS.md) has no password. Other programs and signed-in users on this PC can change settings while it is enabled. Use it only on a trusted PC. Keep the port local. The plugin always connects to `127.0.0.1:6744` and has no remote server option. It uses no drivers or device interfaces.

## Manual setup

**Preview.** The manual ZIP contains the plugin folder and `INSTALL.txt`. It has passed offline tests. Elgato CLI validation and live checks in Stream Deck are still pending. Do not rename the ZIP to `.streamDeckPlugin`.

1. Find `io.github.soyjxck.nocue.sdPlugin` beside this guide, or extract the manual ZIP to a separate folder. Use only files you trust.
2. Back up your Stream Deck profiles and quit Stream Deck from the system tray.
3. Open [Elgato's Windows plugin folder](https://help.elgato.com/hc/en-us/articles/11434818801293-Elgato-Stream-Deck-How-to-Uninstall-Stream-Deck-Plugins) by pasting `%APPDATA%\Elgato\StreamDeck\Plugins` into File Explorer. Move any existing copy of `io.github.soyjxck.nocue.sdPlugin` outside Plugins for rollback.
4. Copy the complete `io.github.soyjxck.nocue.sdPlugin` folder into Plugins. Check that `manifest.json` sits directly inside that folder. Start Stream Deck and continue at [Set up](#set-up), step 2.

If noCUE does not appear in Stream Deck, quit Stream Deck, remove the new folder and put the previous copy back. After a successful installation, use **Preferences → Plugins** in Stream Deck to uninstall. Turn off **Dashboard and API** when you no longer need it.

## Keys

| Action | What the key does |
| --- | --- |
| Sensor | Choose a reading, including fan or pump RPM, and °C or °F for temperatures. The sensor key stays selected across reconnects. Duplicate names show the ID in the list. A dash means no reading. Zero is a valid reading. |
| Scene | Choose a saved scene or use **Clear manual scene**. Clearing keeps automatic triggers enabled. **Active** includes automatically triggered scenes. |
| Cooling Profile | Choose a built-in or custom base profile. **Active** means the base is running. **Base** means a different profile is running. **Running** means this profile is in effect but another is saved as the base. |
| Lighting | Toggle lights, turn them on or off, set an integer brightness from 0 to 100%, or select a default effect. A different effect loads its usual colours and speed. |

Editing a key only saves its Stream Deck settings. Pressing a control key changes noCUE. Profile and lighting changes are saved as defaults. An active scene can override them and a lighting zone can keep its own effect. The lighting key shows the saved settings.

Visible keys share one state request roughly every second. **Set up** means the key still needs a choice. **Missing** means its saved ID is absent. Reconnect the device or choose a new item. **Wait** means noCUE has readings but configuration has not arrived.

**Offline** replaces the last reading if the API stops responding, rejects the request or has no fresh service report. Check that the dashboard opens, noCUE is connected to the service and the listener is enabled. The plugin retries reads automatically. It discards offline presses and ignores a second control press while a change is in progress. A tick means noCUE acknowledged a change. A warning can mean a busy key, an unavailable choice or an unconfirmed change. Check the current setting before pressing again, especially after a timeout. Writes are never retried automatically.

## Package from source

### Manual ZIP

Use Python 3.10 or later in a writable copy of the source tree. The packager uses only the standard library. From `integrations/stream-deck` in PowerShell, run the following commands in order and stop if any fails.

```powershell
python -B test/test_pack_manual.py
python -B pack_manual.py --output ../../artifacts/stream-deck
python -B pack_manual.py --verify ../../artifacts/stream-deck/noCUE-stream-deck-0.2.2.0-manual.zip
```

Use the filename printed by the build if the plugin version changes. The four-part version comes from the plugin manifest. The packager includes only the listed runtime files and setup guide. Identical source bytes produce identical ZIPs. It prints SHA-256, refuses to replace a different file and checks the archive against the current source without extracting it. This comparison assumes you trust the source tree.

### Elgato package

Use Node.js 24 and the [Elgato Stream Deck CLI](https://docs.elgato.com/streamdeck/sdk/introduction/getting-started/) (`@elgato/cli`) on the packaging machine. The CLI must be on the path for validation and packing. Stream Deck provides Node.js at runtime. The source inside the `.sdPlugin` directory runs directly with no dependency install or bundler.

From this directory in PowerShell, run the tests, then [validate](https://docs.elgato.com/streamdeck/cli/commands/validate/) and [pack](https://docs.elgato.com/streamdeck/cli/commands/pack/) the plugin. Continue only if each step succeeds.

```powershell
node --test --test-isolation=none "test/*.test.mjs"
streamdeck validate io.github.soyjxck.nocue.sdPlugin
New-Item -ItemType Directory -Force -Path ../../artifacts/stream-deck
streamdeck pack io.github.soyjxck.nocue.sdPlugin --output ../../artifacts/stream-deck
```

Distribute the resulting `.streamDeckPlugin` from the output folder. The plugin contains its JavaScript source, property inspector, original icons and GPL-3.0-or-later licence. Keep the directory name in sync with the manifest UUID. Increment the four-part manifest version for updates.

This build targets direct installation using Elgato’s [manifest](https://docs.elgato.com/streamdeck/sdk/references/manifest/) with `SDKVersion` 2, Node 24 and the documented [plugin](https://docs.elgato.com/streamdeck/sdk/references/websocket/plugin/) and [property inspector](https://docs.elgato.com/streamdeck/sdk/references/websocket/ui/) WebSocket APIs. Marketplace DRM is not enabled. Review Elgato’s [distribution requirements](https://docs.elgato.com/streamdeck/sdk/introduction/distribution/) before considering a Marketplace submission.

## Verification

The Node tests use in-memory HTTP responses, Stream Deck sockets, timers and inspector elements. They exercise catalogue choices, settings, display updates, commands, request deadlines, offline recovery and key removal during a request. They do not open sockets or use hardware.

Release checks still require the Elgato CLI, installation in the desktop app and a live test by the hardware lead. Check key legibility, selection persistence after a profile switch, offline recovery and the effect of each control against noCUE.
