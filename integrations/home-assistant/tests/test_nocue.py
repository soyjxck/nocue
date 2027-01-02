# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline contract tests. All snapshots and write confirmations are supplied here."""

from io import BytesIO
import json
import unittest
from unittest.mock import patch
from zipfile import ZipFile

from fakes import (
    ROOT, Entry, HomeAssistantError, Response, Session, UpdateFailed, fake_runtime, fixture, hass,
)

with fake_runtime():
    from package_nocue import build_archive, COMPONENT
    from custom_components.nocue import (
        api, async_setup_entry, async_unload_entry, binary_sensor, button, config_flow, model,
        number, scene, select, sensor, switch,
    )


ZONE = "z0123456789abcdef"


def expanded():
    data = fixture()
    data["settings"] = {"speed": 35, "hasSpeed": True, "hasDirection": True, "reverse": False}
    data["lcd"] = {"enabled": True, "face": "clock", "clock24": True, "brightness": 80, "rotation": 90}
    data["zones"] = [{"id": ZONE, "name": "Case / Fan", "effect": None, "inherited": "static"}]
    return data


class SnapshotTests(unittest.TestCase):
    def test_optional_controls_reject_wrong_types_and_untrusted_zone_keys(self):
        for key, value in [("brightness", True), ("rotation", 360), ("clock24", "true")]:
            data = expanded()
            data["lcd"][key] = value
            with self.assertRaises(ValueError):
                model.parse_state(data)
        for key, value in [("id", "usb/secret"), ("effect", "unsupported")]:
            data = expanded()
            data["zones"][0][key] = value
            with self.assertRaises(ValueError):
                model.parse_state(data)
        data = expanded()
        data["zones"] *= 2
        with self.assertRaises(ValueError):
            model.parse_state(data)

    def test_units_zero_null_and_switch(self):
        state = model.parse_state(fixture())
        units = [
            sensor.MEASUREMENTS[r.kind][1] for r in state.sensors.values()
            if r.kind in sensor.MEASUREMENTS
        ]
        self.assertEqual(set(units), {"°C", "MHz", "rpm", "%", "V", "A", "W"})
        self.assertEqual(state.sensors["channel:rpm:fan:1:Fan 1"].value, 0)
        self.assertIsNone(state.sensors["channel:rpm:fan:2:Fan 1"].value)
        self.assertIsNone(state.sensors["channel:duty:fan:1:Fan 1"].value)
        self.assertEqual(state.sensors["channel:target:pump:1:Pump"].value, 84)
        self.assertIs(state.binary["sensor:sensor-00ab134455667792"].value, False)
        self.assertIsNone(state.sensors["sensor:battery:sensor-00ab134455667791"].value)
        self.assertEqual(state.sensors["connected"].value, 1)
        self.assertEqual(state.binary["device:cooler:1:Commander Core"].attributes["zones"], 6)

    def test_reordering_and_missing_values(self):
        data = fixture()
        state = model.parse_state(data)
        data["channels"].append(data["channels"].pop(0))
        data["devices"].reverse()
        data["sensors"].reverse()
        self.assertEqual(state, model.parse_state(data))
        for invalid in [None, float("nan"), float("inf"), True, "broken"]:
            data["sensors"][0]["value"] = invalid
            self.assertIsNone(model.parse_state(data).binary["sensor:sensor-00ab134455667792"].value)

    def test_alert_levels_and_cooling_are_independent(self):
        data = fixture()
        for level, problem in [("info", False), ("warning", True), ("critical", True)]:
            data["alerts"] = [{"level": level, "message": "Test"}]
            state = model.parse_state(data)
            self.assertIs(state.binary["alert"].value, problem)
            self.assertEqual(state.sensors["alerts"].attributes["alerts"], data["alerts"])
            self.assertEqual(state.sensors["alerts"].attributes["severity"], level)
        data["alerts"] = []
        for cooling in ("normal", "disconnected", "failsafe", "critical", "blocked"):
            data["cooling"] = cooling
            state = model.parse_state(data)
            self.assertEqual(state.sensors["alerts"].value, 0)
            self.assertFalse(state.binary["alert"].value)
            self.assertEqual(state.binary["cooling_problem"].value, cooling not in ("normal", "disconnected"))

    def test_effective_settings_and_stacked_scenes(self):
        state = model.parse_state(fixture())
        self.assertEqual(state.sensors["profile"].value, "performance")
        self.assertEqual(state.sensors["profile"].attributes["base_profile"], "balanced")
        self.assertEqual(state.sensors["preset"].value, "cooling")
        self.assertEqual(state.sensors["active_scenes"].attributes["names"], ["Night", "Gaming"])
        self.assertEqual(state.active, ["night", "game"])

    def test_optional_edge_preferences(self):
        data = fixture()
        reading = model.parse_state(data).sensors["preset"]
        self.assertEqual(reading.attributes, data["edge"])
        data["edge"]["unrelated"] = "Hidden"
        self.assertNotIn("unrelated", model.parse_state(data).sensors["preset"].attributes)
        del data["edge"]
        self.assertIsNone(model.parse_state(data).sensors["preset"].attributes)

    def test_bad_snapshot_is_not_an_empty_healthy_system(self):
        for value in (
            [], {}, None, {"cooling": "normal"}, fixture() | {"alerts": {}},
            fixture() | {"cooling": "unexpected"},
            fixture() | {"alerts": [{"level": "unknown", "message": "Test"}]},
        ):
            with self.assertRaises(ValueError):
                model.parse_state(value)


class ClientTests(unittest.IsolatedAsyncioTestCase):
    async def test_port_only_and_fixed_dashboard_host(self):
        for bad in (0, 65536, True, "6744", "host.local", "https://example.org"):
            with self.assertRaises(ValueError):
                api.NoCueClient(Session(), bad)
        session = Session(Response(fixture()))
        await api.NoCueClient(session, 16744).async_state()
        method, url, kwargs = session.calls[0]
        self.assertEqual((method, url), ("GET", "http://127.0.0.1:16744/api/state"))
        self.assertEqual(kwargs["headers"]["Host"], "127.0.0.1:6744")
        self.assertFalse(kwargs["allow_redirects"])
        self.assertIsNone(kwargs["data"])

    async def test_write_contract_including_utf8_byte_length(self):
        state = model.parse_state(fixture())
        state.scenes["soirée"] = "Soirée"
        for key, value in [
            ("scene", "soirée"), ("scene", None), ("profile", "max"), ("effect", "rainbowWave"),
            ("lights", False), ("brightness", 65.0), ("brightness", 0), ("brightness", 100),
        ]:
            session = Session(Response({"ok": True}))
            await api.NoCueClient(session, 16744).async_change(state, key, value)
            method, url, kwargs = session.calls[0]
            endpoint, field = ("scene", "id") if key == "scene" else ("control", key)
            self.assertEqual((method, url), ("POST", "http://127.0.0.1:16744/api/" + endpoint))
            self.assertFalse(kwargs["allow_redirects"])
            body = kwargs["data"]
            self.assertEqual(json.loads(body), {field: value})
            if key == "brightness":
                self.assertIs(type(json.loads(body)[field]), int)
            self.assertEqual(kwargs["headers"], {
                "Host": "127.0.0.1:6744", "Accept": "application/json",
                "Content-Type": "application/json", "Origin": "http://127.0.0.1:6744",
                "X-noCUE": endpoint, "Content-Length": str(len(body)),
            })

    async def test_invalid_writes_never_reach_http(self):
        state = model.parse_state(fixture())
        session = Session()
        client = api.NoCueClient(session, 6744)
        large = "é" * 256
        state.scenes[large] = "Too long"
        for key, value in [
            ("scene", large), ("scene", "missing"), ("scene", {"id": "night"}),
            ("profile", "Balanced"), ("effect", "other"), ("lights", 1), ("brightness", True),
            ("brightness", -1), ("brightness", 100.1), ("brightness", 35.5), ("brightness", "5"),
            ("brightness", float("nan")), ("brightness", float("inf")), ("preset", "system"),
            ("duty", 100), ("target", 10), ("control", {"lights": True, "brightness": 2}),
            ("lcd", True), ("lcdBrightness", 25), ("lcdRotation", "90"), ("lcdFace", "gauge"),
            ("speed", 50), ("reverse", True), ("zone:" + ZONE, "static"),
        ]:
            with self.assertRaises(api.NoCueError, msg=(key, value)):
                await client.async_change(state, key, value)
        with self.assertRaises(api.NoCueError):
            await client.async_change(model.Snapshot(), "scene", None)
        self.assertFalse(session.calls)

    async def test_bad_reports_and_failed_writes(self):
        huge = Response(fixture())
        huge.content_length = api.MAX_RESPONSE + 1
        for response in [
            huge, Response({}, 503), Response({}, 302), Response(b"invalid"),
            Response(fixture(), content_type="text/html"), Response({}), TimeoutError(), OSError(),
        ]:
            with self.assertRaises(api.NoCueError):
                await api.NoCueClient(Session(response), 6744).async_state()
        state = model.parse_state(fixture())
        for response in [Response({}, 400), Response({}, 409), Response({}, 503), Response({"ok": 1})]:
            with self.assertRaises(api.NoCueError):
                await api.NoCueClient(Session(response), 6744).async_change(state, "lights", True)


class IntegrationTests(unittest.IsolatedAsyncioTestCase):
    async def test_setup_checks_connection_and_matches_port(self):
        flow = config_flow.NoCueConfigFlow()
        flow.hass = hass(Session(Response({}, 503), Response(fixture())))
        self.assertEqual((await flow.async_step_user())["step_id"], "user")
        values = {"port": 16744, "allow_control": False, "poll_seconds": 10}
        self.assertEqual((await flow.async_step_user(values))["errors"], {"base": "cannot_connect"})
        result = await flow.async_step_user(values)
        flow._async_abort_entries_match.assert_called_with({"port": 16744})
        self.assertEqual(result["data"], {"port": 16744})
        self.assertEqual(result["options"], {"allow_control": False, "poll_seconds": 10})
        options = flow.async_get_options_flow(Entry())
        updated = {"allow_control": True, "poll_seconds": 5}
        self.assertEqual((await options.async_step_init(updated))["data"], updated)

    async def test_first_refresh_is_required(self):
        host = hass(Session(Response({}, 503)))
        with self.assertRaises(UpdateFailed):
            await async_setup_entry(host, Entry())
        host.config_entries.async_forward_entry_setups.assert_not_awaited()

    async def _setup(self, session, **options):
        host, entry = hass(session), Entry(**options)
        self.assertTrue(await async_setup_entry(host, entry))
        platforms = host.config_entries.async_forward_entry_setups.await_args.args[1]
        entities = {}
        for module in (sensor, binary_sensor, button, scene, select, switch, number):
            name = module.__name__.rsplit(".", 1)[-1]
            if name in platforms:
                entities[name] = []
                await module.async_setup_entry(host, entry, entities[name].extend)
        self.addAsyncCleanup(self._unload, host, entry, platforms)
        return entry, entities

    async def _unload(self, host, entry, platforms):
        self.assertTrue(await async_unload_entry(host, entry))
        host.config_entries.async_unload_platforms.assert_awaited_once_with(entry, platforms)
        for cleanup in entry.unloads:
            cleanup()
        self.assertFalse(entry.runtime_data.listeners)

    async def test_read_only_refresh_failure_recovery_and_hotplug(self):
        first = fixture()
        later = fixture()
        later["sensors"][0] = {"key": "memory.load", "name": "Memory", "kind": "load", "value": 52}
        session = Session(Response(first), Response({}, 503), Response(later), Response(first))
        entry, entities = await self._setup(session)
        self.assertEqual(set(entities), {"sensor", "binary_sensor", "button"})
        self.assertEqual(entry.runtime_data.update_interval.total_seconds(), 10)
        self.assertEqual(len(session.calls), 1)
        refresh, = entities["button"]
        cpu = next(s for s in entities["sensor"] if s.name == "CPU temperature")
        lights = next(s for s in entities["binary_sensor"] if s.name == "Lights")
        self.assertTrue(lights.is_on)
        self.assertEqual(lights.extra_state_attributes, {"brightness": 64, "effect": "static"})
        with self.assertRaises(HomeAssistantError):
            await entry.runtime_data.async_change("brightness", 10)
        await refresh.async_press()
        self.assertFalse(cpu.available)
        self.assertTrue(refresh.available)
        await refresh.async_press()
        self.assertFalse(cpu.available)
        memory = next(s for s in entities["sensor"] if s.name == "Memory")
        self.assertEqual(memory.native_value, 52)
        await refresh.async_press()
        self.assertEqual(cpu.native_value, 44.5)
        self.assertTrue(cpu.available)
        self.assertFalse(memory.available)
        ids = [s._attr_unique_id for s in entities["sensor"]]
        self.assertEqual(len(ids), len(set(ids)))

    async def test_scene_waits_for_effective_profile_outside_lock_and_skips_refresh_cooldown(self):
        data = fixture()
        session = Session(Response(data), Response({"ok": True}))
        entry, entities = await self._setup(session, allow_control=True, poll_seconds=300)
        coordinator = entry.runtime_data
        study = next(s for s in entities["scene"] if s.name == "Study")

        async def publish(seconds):
            self.assertEqual(seconds, 2.5)
            self.assertFalse(coordinator._lock.locked())
            self.assertEqual([c[0] for c in session.calls], ["GET", "POST"])
            self.assertFalse(study.extra_state_attributes["active"])
            data["scenes"][-1]["active"] = True
            data["profile"] = "quiet"
            session.responses.append(Response(data))

        with patch("asyncio.sleep", side_effect=publish), patch.object(coordinator, "async_request_refresh") as throttled:
            await study.async_activate()
            throttled.assert_not_called()
        self.assertTrue(study.extra_state_attributes["active"])
        self.assertEqual(coordinator.data.sensors["active_scenes"].value, 3)
        self.assertEqual(coordinator.data.sensors["profile"].value, "quiet")

    async def test_controls_follow_live_state_and_send_one_command_each(self):
        data = fixture()
        initial = data | {"controls": None, "scenes": [], "preset": None}
        session = Session(Response(initial), Response(data))
        entry, entities = await self._setup(session, allow_control=True, poll_seconds=15)
        self.assertEqual(entry.runtime_data.update_interval.total_seconds(), 15)
        refresh, clear = entities["button"]
        profile, effect = entities["select"]
        lights, = entities["switch"]
        brightness, = entities["number"]
        self.assertFalse(entities["scene"])
        self.assertFalse(profile.available)
        self.assertEqual(entry.runtime_data.data.sensors["preset"].value, "none")
        await refresh.async_press()
        game = next(s for s in entities["scene"] if s.name == "Gaming")
        self.assertTrue(game.extra_state_attributes["active"])
        self.assertEqual(profile.current_option, "Balanced")
        self.assertEqual(len(profile.options), len(set(profile.options)))
        for action, args, expected in [
            (profile.async_select_option, ("Own (custom-b)",), {"profile": "custom-b"}),
            (effect.async_select_option, ("Rainbow wave",), {"effect": "rainbowWave"}),
            (lights.async_turn_off, (), {"lights": False}),
            (lights.async_turn_on, (), {"lights": True}),
            (brightness.async_set_native_value, (27.0,), {"brightness": 27}),
            (game.async_activate, (), {"id": "game"}),
            (clear.async_press, (), {"id": None}),
        ]:
            session.responses.extend([Response({"ok": True}), Response(data)])
            with patch("asyncio.sleep") as delay:
                await action(*args)
                if "id" in expected or "profile" in expected:
                    delay.assert_awaited_once_with(2.5)
                else:
                    delay.assert_not_called()
            self.assertEqual(json.loads(session.calls[-2][2]["data"]), expected)
            self.assertEqual(session.calls[-1][0], "GET")
        self.assertEqual(brightness.native_value, 64)  # No optimistic updates
        session.responses.append(Response(data | {"scenes": []}))
        await refresh.async_press()
        self.assertFalse(game.available)
        with self.assertRaises(HomeAssistantError):
            await game.async_activate()
        session.responses.append(Response({}, 503))
        await refresh.async_press()
        with self.assertRaises(HomeAssistantError):
            await lights.async_turn_on()

    async def test_optional_controls_are_discovered_then_retired(self):
        data = expanded()
        session = Session(Response(fixture()), Response(data))
        entry, entities = await self._setup(session, allow_control=True)
        await entry.runtime_data.async_request_refresh()
        by_key = {e.key: e for platform in ("number", "switch", "select") for e in entities[platform]}
        zone = by_key["zone:" + ZONE]
        self.assertEqual(zone.current_option, "Inherit")
        self.assertEqual(by_key["lcdRotation"].current_option, "90°")
        for action, args, body in [
            (by_key["lcd"].async_turn_off, (), {"lcd": False}),
            (by_key["lcdClock24"].async_turn_off, (), {"lcdClock24": False}),
            (by_key["lcdBrightness"].async_set_native_value, (30.0,), {"lcdBrightness": 30}),
            (by_key["lcdFace"].async_select_option, ("Gauge",), {"lcdFace": "gauge"}),
            (by_key["lcdRotation"].async_select_option, ("180°",), {"lcdRotation": 180}),
            (by_key["speed"].async_set_native_value, (31.0,), {"speed": 31}),
            (by_key["reverse"].async_turn_on, (), {"reverse": True}),
            (zone.async_select_option, ("Rainbow wave",), {"action": "set", "id": ZONE, "effect": "rainbowWave"}),
            (zone.async_select_option, ("Inherit",), {"action": "inherit", "id": ZONE}),
        ]:
            session.responses.extend([Response({"ok": True}), Response(data)])
            await action(*args)
            _, url, kwargs = session.calls[-2]
            path = "zone" if "action" in body else "control"
            self.assertTrue(url.endswith("/api/" + path))
            self.assertEqual(kwargs["headers"]["X-noCUE"], path)
            self.assertEqual(json.loads(kwargs["data"]), body)
        session.responses.append(Response(fixture()))
        await entry.runtime_data.async_request_refresh()
        for control in (zone, by_key["speed"], by_key["reverse"], by_key["lcd"]):
            self.assertFalse(control.available)
        with self.assertRaises(HomeAssistantError):
            await zone.async_select_option("Static")

    async def test_display_and_zone_reports_are_available_without_changes(self):
        session = Session(Response(expanded()))
        entry, entities = await self._setup(session)
        self.assertEqual(set(entities), {"sensor", "binary_sensor", "button"})
        self.assertEqual(entry.runtime_data.data.sensors["display"].value, "clock")
        self.assertEqual(entry.runtime_data.data.sensors["zone:" + ZONE].value, "static")
        with self.assertRaises(HomeAssistantError):
            await entry.runtime_data.async_change("lcd", False)
        self.assertEqual(len(session.calls), 1)


class PackageTests(unittest.TestCase):
    def test_standalone_zip(self):
        blob = build_archive()
        self.assertEqual(blob, build_archive())
        expected = {
            file.relative_to(ROOT).as_posix(): file.read_bytes()
            for file in COMPONENT.rglob("*") if file.suffix in {".py", ".json"}
        }
        expected["custom_components/nocue/LICENSE"] = (ROOT.parents[1] / "LICENSE").read_bytes()
        expected["custom_components/nocue/README.md"] = (ROOT / "README.md").read_bytes()
        with ZipFile(BytesIO(blob)) as archive:
            self.assertIsNone(archive.testzip())
            self.assertEqual(archive.namelist(), sorted(expected))
            for name, content in expected.items():
                self.assertEqual(archive.read(name), content)

    def test_manifest_and_english_strings(self):
        component = COMPONENT
        manifest = json.loads((component / "manifest.json").read_text(encoding="utf-8"))
        self.assertTrue(manifest["config_flow"])
        self.assertEqual(manifest["domain"], "nocue")
        self.assertEqual(manifest["requirements"], [])
        self.assertEqual((component / "strings.json").read_bytes(),
                         (component / "translations" / "en.json").read_bytes())
