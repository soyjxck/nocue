# SPDX-License-Identifier: GPL-3.0-or-later
"""Saved lighting brightness in whole percentages."""

from homeassistant.components.number import NumberEntity
from homeassistant.const import PERCENTAGE
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity_platform import AddEntitiesCallback

from .coordinator import NoCueConfigEntry
from .entity import NoCueControl


async def async_setup_entry(
    hass: HomeAssistant, entry: NoCueConfigEntry, async_add_entities: AddEntitiesCallback
) -> None:
    async_add_entities([Brightness(entry, "brightness", "Lighting brightness")])


class Brightness(NoCueControl, NumberEntity):
    _attr_native_min_value = 0
    _attr_native_max_value = 100
    _attr_native_step = 1
    _attr_native_unit_of_measurement = PERCENTAGE

    @property
    def native_value(self) -> int | None:
        value = self.coordinator.data.settings.get(self.key)
        return value if isinstance(value, int) else None

    async def async_set_native_value(self, value: float) -> None:
        await self.coordinator.async_change(self.key, value)
