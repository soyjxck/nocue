# Architecture

For the current [desktop features](DEVELOPMENT.md), [hardware list](COMPATIBILITY.md) and [known limitations](BLOCKERS.md), see the companion guides. The desktop app forwards service events directly to the per-user session for key assignments, recordings and scene triggers.

noCUE replaces iCUE: for every Corsair device that somebody has found out how to talk to. Goals, in order: never let the PC overheat, never damage hardware, then be small, quick and
pleasant.

The app and service use Rust. The optional [dashboard](INTEGRATIONS.md) runs in a separate browser. It uses HTML, CSS and JavaScript embedded in the desktop app. PawnIO is optional. The service uses existing Windows driver bindings for USB devices.

| Crate (`crates/`) | Job | Unsafe code |
|---|---|---|
| `core` | Shared data, traits and offline model lookups. No I/O. Only the lead changes it | forbidden |
| `engine` | Logic with no I/O: curves, cooling safety, lighting effects, settings rules. Also the iCUE importer | forbidden |
| `hid` | Windows HID, WinUSB and serial access, and the mutex that programs for Corsair devices share | Windows calls only |
| `custody` | Who looks after each cooler: tells them apart, listens whether another program controls one, takes one over, and hands it back. The same for every family | forbidden |
| `bragi` | The protocol of nearly half of all Corsair products | forbidden |
| `cooler`, `link`, `nodes`, `hydro` | Coolers and fan controllers: Commander Core, XT and DUO; iCUE LINK; Lighting Nodes and COMMANDER PRO; Hydro Platinum and its relatives | forbidden |
| `lcd`, `psu`, `peripheral`, `headset`, `legacy` | Screens, power supplies, mice, keyboards, mats, headsets, older devices | forbidden |
| `board` | PawnIO, memory lighting, and the sensors of the PC | Windows calls only |
| `audio` | Windows playback routing, stereo processing and single-output EQ | Windows calls only in `native.rs` and its `native/driver_eq` module |
| `screen` | Draws the pump screen picture and decodes the user's pictures, with pure Rust decoders | forbidden |
| `ipc` | Named pipe on Windows and local socket on Linux | Windows calls and Linux peer credentials through libc getsockopt only |
| `store` | Data folder, settings, media library, log, and in the registry which coolers noCUE may control | Windows calls only |
| `host` | The service's insides: loops, safety, power events, installing the service | Windows calls only |
| `service` | The service program: connects the parts above. Written by the lead | forbidden |
| `known` | The names of all Corsair devices, also of those that noCUE cannot control yet | forbidden |
| `hands` | Presses what extra keys, buttons and dials are told to, in the session of the user | Windows calls only |
| `user` | Windows scene triggers, key assignments through `hands`, backups and recordings | Windows calls only |
| `app` | GPUI window and native Windows tray icon. Device commands go through `ServiceClient` | Windows calls only |
| `ctl` | The `nocuectl` CLI and stdio MCP server. Reads and changes go through the local service. | Windows confirmation dialog only, in `permission.rs` |
| `fakes` | Simulated devices for tests | forbidden |

`core` defines the shared service protocol, device traits and settings. `service` connects the hardware families to `host`. The desktop and CLI use `ipc` to talk to the service and share public data views in `engine`. Tests can substitute fake devices and service clients.
JSON is camelCase, with enum names in camelCase and colours as `#RRGGBB`. How to write a driver is in [DRIVERS.md](DRIVERS.md).

### Desktop window

The desktop app uses [the noCUE GPUI fork](https://github.com/soyjxck/gpui/tree/v0.3.0-hibiki.1).
It links the Windows backend directly so the executable carries one manifest with noCUE's DPI, UTF-8 and long-path settings.
The native tray owns its menu and notifications independently of the window. Closing the window releases the graphics session.

Each window owns its page data and callbacks in [state.rs](../crates/app/src/state.rs) and [model.rs](../crates/app/src/model.rs).
[The root view](../crates/app/src/view/mod.rs) handles page navigation, focus, file drops and modal dialogs.
The controllers under `src/pages` still validate edits and prepare data for the views. The GPUI widgets call those controllers through
[runtime.rs](../crates/app/src/runtime.rs). Offscreen tests use the same views with a simulated service and clock.

The [desktop session](../crates/app/src/logic/session.rs) sends one settings change at a time. A scene must be saved before it can be selected.
Quit from the window or tray gives pending changes up to 1.2 seconds to finish. A disconnect cancels held sliders and pending drafts.
Readings age from their arrival at the service pipe, including time spent waiting for the window thread.

### Integrations

**Local integrations.** The app can open two independent loopback listeners for the current session. Dashboard controls use narrowly scoped pipe requests. Studio and OpenRGB frames expire in the service after three seconds and never replace the saved lighting configuration. Neither listener is active by default. The [CLI and MCP server](CONTROL.md) use the local pipe without an HTTP listener. The CLI and dashboard share the public view in `engine/src/public.rs`.

**Settings and backups.** Protocol version 4 adds RPM targets, temporary fan calibration and additional typed adjustments. Version 3 introduced scene conditions, text options and checked restore requests. Older clients must update before editing these settings. The app keeps a reviewed backup open, checks for edits and optionally replaces the user's assignments. The service compares the expected configuration under the settings lock before saving. A failed import attempts to undo its own changes. It cannot discard media referenced by newer settings.

The [migration converter](../integrations/migration/README.md) adds inactive scenes to a copy of the backup. For explicit XML matches, the optional `matchedCooling` header lists the new scene IDs. A checked migration restore compares each linked profile's saved pump, fan, group and channel rules with the current rules before adding pictures or changing keys. An ID alone cannot establish that the rules still match. The restore keeps the current cooling profiles and selected scene.

**Wireless pairing.** The [offline model guide](../crates/core/src/pairing.rs) is shared by the desktop, CLI and MCP. A wired product ID identifies which steps to show. Receiver and radio IDs belong to the separate [slot diagnostics](../crates/ctl/src/pairing.rs). No pairing command travels over the service pipe. The desktop withdraws instructions during a known firmware pause or an uncertain handoff. [Bluetooth discovery and pairing](../crates/app/src/desktop/bluetooth.rs) use Windows APIs on a desktop worker. The preflight checks the live service and the selected endpoint again. The service exposes new receiver associations as switches without sharing the peer’s private ID. The app and CLI feed [the same watch](../crates/core/src/pairing/watch.rs) successive receiver events. Elapsed time can expire a watch. Only fresh service events can confirm an association.

**Updates.** The desktop app checks the official GitHub release feed through WinHTTP on a worker thread when asked or when daily checks are enabled. The app requires one installer and one 64-byte detached signature on the same release, checks both SHA-256 digests and uses Windows CNG to verify the installer with the embedded noCUE P-256 public key. It rechecks the file while holding it open against writes and deletion, then compares the version resource to the release tag before launching Setup. Only the existing installer can replace the app and service. Setup keeps responsibility for the cooling handover. A user selecting Quit can start a prepared update in Automatic mode. Closing to the tray, Windows shutdown and signing out leave Setup alone.

**[Device firmware](FIRMWARE.md).** The peripheral driver can reserve a supported wired device for the owner's browser. All roles share the same driver and reservation. A protected record survives service restarts independently of settings. The service verifies the active console session, identity, runtime mode and firmware. Only the desktop can open Corsair’s fixed URL after a successful pause. The browser handles permission and any firmware writes. The in-app installer defers while a device is paused or the service cannot confirm its status. The separate [firmware companion](../integrations/firmware/update.py) checks saved reports or the installed CLI. Windows preparation and return checks also require a unique live [USB identity](../integrations/firmware/windows_usb.py). On Linux it delegates one specific wired upgrade to system fwupd.

**Every device has threads of its own.** A family of drivers finds what is plugged in, and the host starts a loop for each cooler (once a second, highest priority), for each device with lights (up to 30
frames a second), for each screen, and for each device with keys that report. A failure in one never stops another. Whatever only tells something, such as a power supply, is read once a second
by one thread for all of them.

**A device can have several jobs**: a cooler has lights, a mouse has lights, a battery and buttons. Each job is a trait, all of them have the same id, and `Hub::capture` puts them together, so
that the app sees one device.

**Scenes** are what iCUE calls profiles: other lights, screens, options and another cooling profile for a while. The user chooses one, or a cue brings it up: a program, the lock screen, monitors that
are off, a time of day. Several lie on top of each other in the order of the list, and the user has the last word. `Hub::refresh` puts the settings together that apply now, so no loop knows about
scenes, and what the app shows and saves is what the user has set. Only the app knows about programs, and it tells the service nothing but the ids of the scenes. A scene never changes what a
device keeps in its own memory, because that wears out, and nobody can change a safety rule with one.

## Cooling safety rules

Most coolers have two modes. In **onboard mode** the controller chooses its own speeds. In **software mode** a program sets them, and some controllers keep the last duty indefinitely if that program exits. `custody::Safety` describes how each driver handles this.

| | Example | What "handing it back" means |
|---|---|---|
| `Asked` | Commander Core, XT, DUO, iCUE LINK | It can be asked who decides, and told to decide itself |
| `Told` | COMMANDER PRO | It goes on with the last speed for ever and cannot say whose that is. The way out sends what its owner has chosen (60 to 100%), a rescue sends 100%, and after that nobody tells it anything else until somebody may have changed it |
| `Lasting` | Hydro Platinum | It follows a curve on its own coolant, and noCUE gives it nothing but curves that are safe for ever. Nobody opens a second connection to it, because that can lock it up |

**A cooler of a model that nobody has seen working with noCUE gets nothing at all**, not even a question, until its owner has agreed in the app. Until then the app shows it and asks.
What its owner has said is in the settings, and once more in the registry (`HKLM\SOFTWARE\noCUE`), written before noCUE takes the cooler. Whoever frees the coolers after a crash goes by that: the next
start, also if the settings are damaged, and `nocue-service rescue`, `release`, `stop` and `uninstall`. If nobody can say whether noCUE may have had a cooler, it is left alone, but counts as not
looked after. A backup never says yes for its owner.

The same registry value tracks coolers that may still need to be handed back, including a Commander Core 0C32 that the service can take by default.
Before a new takeover, [the service](../crates/host/src/consent.rs) checks that a separate recovery process could identify the cooler.
If Windows fails to save a new permission needed for recovery, noCUE waits and retries. A running cooling loop never waits for a registry write.
Turning off control takes effect immediately. If the service dies before finishing the handback, the next process may still release that cooler.
It cannot use the outstanding handback to take control. A missing controller keeps recovery open even if every other controller answers.
For older records without that list, a new process checks again after 1.3 seconds in case a USB reset hid another cooler.

1. The pump never goes below 50%.
2. No coolant reading for 3 passes, an unusable config or an internal error: everything to 100%. Until then, write the last good duties again.
   If the cooler gives no reply at all for 15 passes, hand it back and open it again.
3. Coolant at the critical temperature (52 °C, or what the user chose from 45 to 55): everything to 100% until it has fallen 5 degrees. Everything means every cooler: the fans of one controller may
   be all that cools the liquid of another, and nobody knows what is mounted where. A controller without coolant of its own follows the hottest there is.
   The service tracks each hot cooler separately. If its readings disappear, other controllers retain full cooling for up to 60 seconds.
   Only a fresh reading from that cooler can clear its hold early.
4. **Nobody relies on memory for whether a cooler is looked after. noCUE asks it.** On every way out (stop, shutdown, sleep, crash handler, taking a new version) every cooler
   has to confirm onboard mode, through a handle that is opened for that. One that is missing or does not confirm is asked again every second, also while the PC is about
   to sleep. A new process assumes that the last one left a cooler frozen, and looks before anything touches a disk. Only an answer to a question that was asked after
   the doubt counts, and only for the cooler that gave it. The doubt comes before the loops are told to end, so that their last word to a cooler counts. If the thread that usually asks is stuck, another one steps in before the time is over. It is asked first and
   told after that, but if the last attempt has failed it is told first: if every call into Windows is slow, there may be no time for a question.
   The families work in parallel. Within each family, known coolers can answer while Windows searches for the others. Each pass has a common deadline.
5. A watchdog looks twice a second at everybody who must not get stuck: the cooling loop, whoever decides who controls the cooler, whoever asks the coolers, and the start of
   the program. If one of them is silent for 15 seconds (a minute if every cooler is known to be safe), it sets onboard mode through a thread and a handle of its own
   and ends the process; Windows restarts the service. If nobody has seen in the last three seconds that iCUE is not there, it may have the cooler by now, so the watchdog
   listens first, for 1.2 seconds. If nobody can say in time whose it is, the cooler comes first. As long as a cooler has not confirmed anything it goes on for up to 12
   seconds, and each time the one of its two threads that is not stuck has its turn. A loop that is well sets onboard mode through its own handle as well. The watchdog
   counts its own looks and no clock, so a PC that was asleep makes nobody late.
   After the third failure in a day Windows runs `nocue-service rescue` instead, which tries for ten minutes to free a cooler that nobody controls.
6. Compare the duties read back with the ones requested. If another program keeps changing them, report it. If full speed is needed for safety and does not arrive for 5
   passes, the cooler's own mode is better: hand it back and leave it alone for a minute, counted from the moment it confirms that.
   When a port cannot report its duty, repeat an urgent command on every pass and refresh a steady target every ten seconds.
   During emergency recovery the COMMANDER PRO gets a full-speed command on all six outputs before readback on the connected ports that support it.
7. While iCUE runs, stay out of its way (status Blocked): control nothing, and send nothing to a cooler that somebody talks to. The loop lets go without another word as soon as
   iCUE is there. But **listen**: Windows gives a copy of every reply to everybody who has the device open, and iCUE asks something every second. In five minutes on a PC under
   full load it was never silent for more than 1.0 seconds. A cooler that nobody has talked to for 15 seconds (3 if there is a doubt, 1.2 when there is no time for
   more) is asked for its mode, and freed if it is in software mode. Listening begins every ten seconds, so a cooler under an iCUE that hangs keeps iCUE's last speeds for 15
   to 27 seconds. If it cannot be freed, 1.5 seconds of listening are enough for the next attempt. That covers an iCUE that hangs, another program with its name, and a handoff
   that failed. Three replies make somebody the owner, not one, and only replies that cannot have been for noCUE itself.
8. A pump that reads 0 RPM, no RPM or under 500 RPM for 5 passes in a row, not counting passes without any reply or the first 10 seconds after connecting: everything to 100% and a
   critical alert, "pump-stopped", or "pump-silent" if nobody can say how fast it runs. The PC may be about to overheat and only the user can fix it. Only a pump that was seen turning gets those 10 seconds again after a
   reconnect. An unidentified XT or DUO port keeps the 50% minimum. Until the user identifies the port, any positive RPM counts as movement because a slow case fan may be connected.
   A zero or missing speed still triggers the alarm.
9. A warning is raised before anything is written, because the write may fail, and it stays until a later pass shows that it is over. A reply that comes too late, or that broke
   off halfway, may raise an alarm but never clear one.
10. Neither the data folder nor the settings may keep noCUE from looking after the cooler. Without them everything runs at 100%.
11. After full speed for safety, duties come down by one point a second from the last moment at full speed, whatever happens in between.
12. noCUE controls every cooler that it may control, each with a loop, alerts, options and a place under the watchdog of its own, sixteen at most. Those that it does not control,
    for whatever reason, are asked every ten seconds and on every way out. None of them answers for another: they are told apart by their serial number, or by their port if they
    have none, never by the order in which Windows finds them. One that gets somebody stuck does not keep the others waiting: every round begins with another one, and every loop hands its own cooler back.
13. A cooler that noCUE cannot use, for example because a part of it is unknown, gets five attempts, a minute of rest, five more, two minutes, and so on up to half an hour. Each attempt puts
    it in software mode for a moment.
14. Two noCUEs never control the cooler at once. Windows runs the service only once, and console mode refuses to run where the service is installed.
15. What the service needs stays in memory. On a PC that runs out of it Windows would take it from somebody who sleeps nearly all the time, and getting it back from a busy disk can
    take seconds.

What noCUE cannot notice: a coolant sensor that is stuck at a believable temperature. There is only one, and a chip that is hot says little about the coolant. And a program that
only reads the cooler's sensors while iCUE hangs: it sounds just like one that controls it.

## Who may do what

- Whoever is signed in at the PC may use the pipe, so any program of theirs can change the settings. Therefore no setting can switch off the rules above.
- Only SYSTEM and administrators get at the data folder, not even for looking: whoever can open a file can keep others from opening it, or have Windows make them wait for ever.
  If somebody was given rights to it, which Explorer offers, it takes them back at the next start. Nobody waits longer than a few seconds for the folder or its lock.
- **Any** program called `iCUE.exe` counts as iCUE, wherever it is, so any such program can suspend normal control. An iCUE that
  noCUE does not recognise because of its folder would fight with it over the cooler. noCUE never forces iCUE to exit. Use Quit in the iCUE tray menu so that iCUE can release its devices.
- What a key does instead of the usual is kept by the app, for each user of the PC, and only the app presses anything. The service knows no more than which extra keys are to report, and tells
  only the app in the session that the PC shows. Otherwise one user could have keys pressed in the session of another. Keys that type by themselves never report to anybody.
- Setup runs nothing out of its folder for temporary files, which lies in one that belongs to the user. It moves a program to Program Files first and checks it there.

### Who does what in `host`

| Part | Job |
|---|---|
| `supervisor.rs` | The keeper, once a second: is iCUE there, does somebody look after every cooler? Starts and ends the runs of the loops. Its lock is held for moments only |
| `cooling.rs` | The loop that controls one cooler, once a second, and whoever makes one for each cooler that turns up. Nobody else writes a duty |
| `care.rs` | The thread that asks coolers for their mode. Everybody who has to be sure asks it and waits, with a deadline of their own. Nothing goes on that nobody waits for |
| `emergency.rs` | The watchdog and its two rescuers, and `Debt`: whether a cooler may be in software mode with nobody known to control it |
| `everyone.rs`, `consent.rs` | The coolers of all families, for whoever has to see to every one of them, and which ones noCUE may control |
| `lighting.rs`, `peripheral.rs`, `keys.rs` | Everything that nobody's cooling depends on: lights, screens, sensors, meters, keys |
| `telemetry.rs`, `scenes.rs` | What everybody knows: readings, alerts, the settings that apply now, and the state for the app |

`crates/host/src/tests/stories.rs` plays random stories about all of this with the real supervisor, watchdog, loop, driver and controller, one or two coolers, one of them perhaps without consent, and an iCUE that may hang,
and checks what the coolers are left with. Run it after every change to them: `cargo test -p nocue-host stories -- --ignored`.
