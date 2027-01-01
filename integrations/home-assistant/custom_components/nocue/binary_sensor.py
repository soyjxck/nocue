# SPDX-License-Identifier: GPL-3.0-or-later
"""Read-only switches, device connectivity and problems."""

from homeassistant.components.binary_sensor import BinarySensorDeviceClass, BinarySensorEntity
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity_platform import AddEntitiesCallback

from .coordinator import NoCueConfigEntry
from .entity import NoCueReading, discover
from .model import Reading


async def async_setup_entry(
    hass: HomeAssistant, entry: NoCueConfigEntry, async_add_entities: AddEntitiesCallback
) -> None:
    discover(entry, async_add_entities, lambda: entry.runtime_data.data.binary, NoCueBinarySensor)


class NoCueBinarySensor(NoCueReading, BinarySensorEntity):
    _binary = True

    def __init__(self, entry: NoCueConfigEntry, key: str, reading: Reading) -> None:
        super().__init__(entry, key, reading)
        if reading.kind == "problem":
            self._attr_device_class = BinarySensorDeviceClass.PROBLEM
        elif reading.kind == "connectivity":
            self._attr_device_class = BinarySensorDeviceClass.CONNECTIVITY

    @property
    def is_on(self) -> bool | None:
        value = reading.value if (reading := self.reading) else None
        return value if isinstance(value, bool) else None
