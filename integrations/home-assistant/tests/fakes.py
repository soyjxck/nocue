# SPDX-License-Identifier: GPL-3.0-or-later
"""Small in-memory substitutes for HA registration, coordinator callbacks and HTTP."""

from contextlib import contextmanager
import json
from pathlib import Path
import sys
from types import SimpleNamespace as NS
from unittest.mock import AsyncMock, MagicMock, patch

ROOT = Path(__file__).resolve().parents[1]


def fixture():
    return json.loads((ROOT / "tests" / "state.json").read_text(encoding="utf-8"))


class Response:
    def __init__(self, data, status=200, content_type="application/json"):
        self.body = data if isinstance(data, bytes) else json.dumps(data).encode()
        self.content_length = len(self.body)
        self.content_type = content_type
        self.status = status

    async def __aenter__(self):
        return self

    async def __aexit__(self, *args):
        pass

    async def read(self):
        return self.body


class Session:
    def __init__(self, *responses):
        self.responses = list(responses)
        self.calls = []

    def request(self, method, url, **kwargs):
        self.calls.append((method, url, kwargs))
        response = self.responses.pop(0)
        if isinstance(response, Exception):
            raise response
        return response


class Entry:
    entry_id = "entry"
    title = "noCUE"
    data = {"port": 16744}

    def __init__(self, **options):
        self.options = options
        self.unloads = []
        self.async_on_unload = self.unloads.append

    @classmethod
    def __class_getitem__(cls, key):
        return cls


class Coordinator:
    __class_getitem__ = classmethod(lambda cls, key: cls)

    def __init__(self, hass, logger, **kwargs):
        self.update_interval = kwargs["update_interval"]
        self.listeners = []
        self.last_update_success = True

    def async_add_listener(self, listener):
        self.listeners.append(listener)
        return lambda: self.listeners.remove(listener)

    async def async_config_entry_first_refresh(self):
        self.data = await self._async_update_data()

    async def async_request_refresh(self):
        await self.async_refresh()

    async def async_refresh(self):
        try:
            self.data = await self._async_update_data()
            self.last_update_success = True
        except UpdateFailed:
            self.last_update_success = False
        for listener in self.listeners:
            listener()


class CoordinatorEntity:
    __class_getitem__ = classmethod(lambda cls, key: cls)

    def __init__(self, coordinator):
        self.coordinator = coordinator

    @property
    def available(self):
        return self.coordinator.last_update_success


class Flow:
    def __init_subclass__(cls, domain=None):
        pass

    def __init__(self):
        self._async_abort_entries_match = MagicMock()

    def async_create_entry(self, **kwargs):
        return kwargs

    def async_show_form(self, **kwargs):
        return kwargs


class HomeAssistantError(Exception):
    pass


class UpdateFailed(Exception):
    pass


def hass(session):
    manager = NS(async_forward_entry_setups=AsyncMock(), async_unload_platforms=AsyncMock(return_value=True))
    return NS(session=session, config_entries=manager)


@contextmanager
def fake_runtime():
    """Scope substitutes to import time. A test cannot make an actual HTTP call."""
    platforms = {
        "sensor": "SensorEntity", "binary_sensor": "BinarySensorEntity", "scene": "Scene",
        "button": "ButtonEntity", "number": "NumberEntity", "select": "SelectEntity",
        "switch": "SwitchEntity",
    }
    units = NS(CELSIUS="°C", MEGAHERTZ="MHz", AMPERE="A", VOLT="V", WATT="W")
    modules = {
        "aiohttp": NS(ClientSession=Session, ClientError=ConnectionError),
        "voluptuous": MagicMock(),
        "homeassistant.core": NS(HomeAssistant=object, callback=lambda func: func),
        "homeassistant.const": NS(
            Platform=NS(**{k.upper(): k for k in platforms}),
            CONF_PORT="port", PERCENTAGE="%", REVOLUTIONS_PER_MINUTE="rpm",
            UnitOfTemperature=units, UnitOfPower=units, UnitOfFrequency=units,
            UnitOfElectricPotential=units, UnitOfElectricCurrent=units,
        ),
        "homeassistant.config_entries": NS(
            ConfigEntry=Entry, ConfigFlow=Flow, ConfigFlowResult=dict, OptionsFlowWithReload=Flow
        ),
        "homeassistant.exceptions": NS(HomeAssistantError=HomeAssistantError),
        "homeassistant.helpers.aiohttp_client": NS(async_get_clientsession=lambda host: host.session),
        "homeassistant.helpers.update_coordinator": NS(
            DataUpdateCoordinator=Coordinator, CoordinatorEntity=CoordinatorEntity, UpdateFailed=UpdateFailed
        ),
        "homeassistant.helpers.device_registry": NS(DeviceInfo=dict),
        "homeassistant.helpers.entity_platform": NS(AddEntitiesCallback=object),
    }
    for platform, entity in platforms.items():
        modules[f"homeassistant.components.{platform}"] = NS(**{entity: type(entity, (), {})})
    modules["homeassistant.components.sensor"].SensorDeviceClass = MagicMock()
    modules["homeassistant.components.sensor"].SensorStateClass = MagicMock()
    modules["homeassistant.components.binary_sensor"].BinarySensorDeviceClass = MagicMock()
    with patch.dict(sys.modules, modules), patch.object(sys, "path", [str(ROOT), *sys.path]):
        yield
