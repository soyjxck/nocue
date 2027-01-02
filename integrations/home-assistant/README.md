# noCUE for Home Assistant

Monitor a Windows PC and optionally activate its saved scenes or adjust cooling and lighting. This is a manual [Home Assistant custom integration](https://developers.home-assistant.io/docs/creating_integration_manifest/) for the [noCUE dashboard API](https://github.com/soyjxck/nocue/blob/main/docs/INTEGRATIONS.md). It uses Home Assistant's existing HTTP client and config entries. No extra Python packages, broker or cloud account are needed.

## Connect the PC

1. In the noCUE Windows app, enable **Settings → Local connections → Dashboard and API**. Leave the app in the tray. Re-enable the dashboard after restarting the app. The demo has no listener.
2. On Windows, check that the [dashboard](http://127.0.0.1:6744/) shows live data. The app needs a service report less than five seconds old.
3. Choose the connection below. The integration always calls **127.0.0.1 inside Home Assistant**. Enter only the port number during setup.

**Same network namespace.** Use port `6744` if Home Assistant can already reach the Windows loopback address. A VM or container on the same physical PC can have a separate loopback address.

**Another host.** If the PC already accepts trusted SSH connections, use an authenticated [OpenSSH local forward](https://man.openbsd.org/ssh.1#L) in the same network namespace as Home Assistant Core. Replace `user@windows-pc` with the existing account and host. Verify the PC's host key independently and add it to your known hosts first. [Strict host checking](https://man.openbsd.org/ssh_config.5#StrictHostKeyChecking) refuses unknown or changed keys.

```sh
ssh -N -T -a -o StrictHostKeyChecking=yes -o ExitOnForwardFailure=yes -L 127.0.0.1:16744:127.0.0.1:6744 user@windows-pc
```

Keep the session running and set **Local port** to `16744`. For example, a Linux host with Home Assistant Container using host networking can run the SSH client on that host. A separate Home Assistant OS add-on or a bridge-networked container can have its own loopback. If the tunnel cannot share Core's loopback, this setup will not work there. The integration does not start or maintain SSH. For several PCs, use a different local port and entry for each.

**The dashboard has no password.** Everyone with access to either loopback endpoint can send changes, even with Home Assistant in read-only mode. Trust both hosts and local users. Never publish the port, bind the tunnel to a LAN interface or set up router forwarding. HTTP Host and Origin stay fixed at the Windows dashboard address, including when the tunnel uses a different port. The client rejects redirects.

## Open the remote dashboard in a browser

On a trusted viewing computer with the same SSH prerequisites, keep local port `6744` free. A browser needs exactly that port to pass the dashboard's Host and Origin checks. Use this command instead of the Home Assistant example above.

```sh
ssh -N -T -a -o StrictHostKeyChecking=yes -o ExitOnForwardFailure=yes -L 127.0.0.1:6744:127.0.0.1:6744 user@windows-pc
```

After SSH connects, open [the dashboard](http://127.0.0.1:6744/) on the viewing computer. If the forward fails, stop and check for a local port conflict. Keep both ends on loopback. Avoid public reverse proxies, shared computers and browser extensions you don't trust. Anyone who can access the tunnel locally can also change settings. SSH provides transport encryption and authentication between computers. noCUE does not manage the SSH session or open a LAN listener. Close the tab and press Ctrl+C in the SSH session when finished. Disable **Dashboard and API** on Windows when no longer needed.

## Install

1. Copy `custom_components/nocue` from this folder into the Home Assistant configuration directory, alongside `configuration.yaml` under `custom_components/`. Alternatively, extract the standalone ZIP into that configuration directory. Check that `custom_components/nocue/manifest.json` exists there.
2. Restart Home Assistant. Under **Settings → Devices & services → Add integration**, search for **noCUE**.
3. Enter the local port. Start with **Allow changes** off. Setup validates a live state report. Choose a polling interval from 5 to 300 seconds (default 10). Use **Configure** later to change the interval or permissions.
4. Open the noCUE device. **Refresh** requests a new shared snapshot, including after a connection failure. Home Assistant can combine rapid refreshes. After a failed poll the other entities become unavailable and the coordinator retries. A missing individual measurement is unknown. Zero RPM remains a valid reading.

## What appears

| Entity | How to use it |
| --- | --- |
| Cooling status and Cooling problem | The status is `normal`, `disconnected`, `blocked`, `failsafe` or `critical`. The last three turn on the problem sensor. |
| Alerts and Warning or critical alert | The count includes informational alerts. The count's `alerts` attribute contains level and message pairs. The binary sensor ignores information-only reports. Both expose the highest `severity`. |
| Readings | Temperature, load, RPM, watts, MHz, volts, amps, battery and binary readings such as charging. Each fan or pump also exposes measured speed, duty and target. |
| Connected devices | A total and one connectivity sensor per device, with kind, firmware and lighting zone count. |
| Effective cooling profile and Active scenes | The effective profile ID can differ from its `base_profile` attribute. The scene count has `ids` and `names` for all active scenes. The API does not identify which are automatic. |
| XENEON EDGE preset | Reports the layout chosen in noCUE or `none` when absent. The attributes include dashboard columns, brightness, contrast and charts when supplied. Change these in the Windows app. |
| Lights | In read-only mode a binary sensor shows the saved switch with `effect` and `brightness` attributes. |
| Default LCD face | When supported, reports the saved face with enabled state, brightness, rotation and 24-hour clock preference. |
| Zone base effect | Reports each connected lighting zone's default effect. The `inherited` attribute indicates when the device or global setting applies. |

New readings and scenes appear after polling. After you activate or clear a scene or change the base cooling profile, the integration waits 2.5 seconds for noCUE to report the effective settings before refreshing. Removed entries become unavailable. Sensor IDs use the dashboard's public keys. Channels and devices have no public IDs, so the integration uses kind, name and occurrence. Renaming one may create a new entity. Identically named channels may trade places on reconnect.

**Allow changes** adds a Home Assistant scene for each saved scene, **Clear scene**, **Base cooling profile**, **Lighting effect**, **Lights** and **Lighting brightness**. A scene's `active` attribute comes from noCUE. Home Assistant's scene state is an activation time. Clearing sends `{"id":null}`, and future automatic triggers can still apply. The selectors follow the current built-in and custom choices. Duplicate labels include the ID.

When the dashboard supports them, **Allow changes** also offers LCD power, brightness, clock format, rotation and face (gauge, dual reading or clock). Screens with individual settings keep them. A face using pictures or a custom design is shown by the sensor. Select it again in the Windows app. Each zone has an effect selector with **Inherit** to clear the zone override. Effect speed and reverse direction appear only for compatible effects. Unplugged zones and unsupported settings become unavailable.

Each action sends one change. Brightness and speed take whole percentages from 0 to 100. Changing effect loads its usual colours and speed. These settings persist on the PC. Scenes can override them. The integration cannot directly set fan or pump duty, assign keys, flash firmware or change EDGE settings. Home Assistant polls periodically and can miss short events. Keep the PC's cooling protections and local warnings enabled.

## Example automation

Replace the sample entity IDs with the ones on your noCUE device. This example runs with **Allow changes** off. Paste it into a new automation's YAML editor.

```yaml
alias: noCUE warning
triggers:
  - trigger: state
    entity_id:
      - binary_sensor.nocue_warning_or_critical_alert
      - binary_sensor.nocue_cooling_problem
    to: "on"
actions:
  - action: persistent_notification.create
    data:
      title: Check noCUE
      message: >-
        Cooling is {{ states('sensor.nocue_cooling_status') }}.
        {{ (state_attr('sensor.nocue_alerts', 'alerts') or [])
           | map(attribute='message') | join(' ') }}
```

With changes enabled, use `scene.turn_on` on a saved scene, `button.press` on **Clear scene**, or `select.select_option` with an option shown on the profile or effect selector.

## Test and package

From the repository root with Python 3.11 or newer, run these commands.

```powershell
python -B -m unittest discover -s integrations/home-assistant/tests -v
python -B integrations/home-assistant/package_nocue.py artifacts/package
```

The suite uses an in-memory HTTP session, Home Assistant substitutes and a synthetic snapshot matching `crates/engine/src/public.rs` and the HTTP routes in `crates/app/src/integrations/web.rs`. It tests the data contract, request framing, actions, discovery, failures and ZIP layout. It does not exercise a real Home Assistant runtime, SSH, the Windows service or hardware. Before release, verify discovery, the options reload and entity availability in a disposable Home Assistant instance against a simulated dashboard.

The second command creates `noCUE-home-assistant-<version>.zip` using the version in `manifest.json`. It contains only the explicit `FILES` list in `package_nocue.py`, this guide and the repository licence under `custom_components/nocue/`. Keep this separate from the Windows installer. Include the ZIP name in the release checksums if publishing it.

For the source archive, add `integrations` to the directory scan in `tools/source.ps1`. Include the following paths relative to `integrations/home-assistant/` in its allowlist.

- `README.md`, `package_nocue.py`, `tests/fakes.py`, `tests/test_nocue.py` and `tests/state.json`
- `custom_components/nocue/` plus every relative file in the builder's `FILES` list, including `translations/en.json`

Keep caches, local settings and generated archives out of the source package. The repository licence is GPL-3.0-or-later.
