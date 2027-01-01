# SPDX-License-Identifier: GPL-3.0-or-later
"""One HA device per PC and dynamic discovery as the dashboard changes."""

from collections.abc import Callable, Mapping
from typing import TypeVar

from homeassistant.core import callback
from homeassistant.helpers.device_registry import DeviceInfo
from homeassistant.helpers.entity_platform import AddEntitiesCallback
from homeassistant.helpers.update_coordinator import CoordinatorEntity

from .const import DOMAIN
from .coordinator import NoCueConfigEntry, NoCueCoordinator
from .model import Reading


class NoCueEntity(CoordinatorEntity[NoCueCoordinator]):
    _attr_has_entity_name = True

    def __init__(self, entry: NoCueConfigEntry, key: str, name: str) -> None:
        super().__init__(entry.runtime_data)
        self.key = key
        self._attr_unique_id = f"{entry.entry_id}:{key}"
        self._attr_name = name
        self._attr_device_info = DeviceInfo(
            identifiers={(DOMAIN, entry.entry_id)}, name=entry.title, model="Windows dashboard"
        )


class NoCueReading(NoCueEntity):
    _binary = False

    def __init__(self, entry: NoCueConfigEntry, key: str, reading: Reading) -> None:
        super().__init__(entry, key, reading.name)

    @property
    def reading(self) -> Reading | None:
        data = self.coordinator.data
        return (data.binary if self._binary else data.sensors).get(self.key)

    @property
    def available(self) -> bool:
        return super().available and self.reading is not None

    @property
    def name(self) -> str:
        return reading.name if (reading := self.reading) else self._attr_name

    @property
    def extra_state_attributes(self) -> dict | None:
        return reading.attributes if (reading := self.reading) else None


class NoCueControl(NoCueEntity):
    @property
    def available(self) -> bool:
        return super().available and bool(self.coordinator.data.settings)


_Item = TypeVar("_Item", Reading, str)


def discover(
    entry: NoCueConfigEntry,
    async_add_entities: AddEntitiesCallback,
    rows: Callable[[], Mapping[str, _Item]],
    create: Callable[[NoCueConfigEntry, str, _Item], NoCueEntity],
) -> None:
    """Keep registered entities through disconnects and add new keys just once."""
    known: set[str] = set()

    @callback
    def add_new() -> None:
        new = []
        for key, item in rows().items():
            if key not in known:
                new.append(create(entry, key, item))
                known.add(key)
        if new:
            async_add_entities(new)

    add_new()
    entry.async_on_unload(entry.runtime_data.async_add_listener(add_new))
