# SPDX-License-Identifier: GPL-3.0-or-later
"""Saved lighting and display percentages."""

from homeassistant.components.number import NumberEntity
from homeassistant.const import PERCENTAGE
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity_platform import AddEntitiesCallback

from .coordinator import NoCueConfigEntry
from .entity import NoCueControl, discover


async def async_setup_entry(
    hass: HomeAssistant, entry: NoCueConfigEntry, async_add_entities: AddEntitiesCallback
) -> None:
    async_add_entities([Brightness(entry, "brightness", "Lighting brightness")])
    optional = {"lcdBrightness": "Default LCD brightness", "speed": "Lighting effect speed"}
    discover(entry, async_add_entities, lambda: {
        key: label for key, label in optional.items() if key in entry.runtime_data.data.settings
    }, Brightness)


class Brightness(NoCueControl, NumberEntity):
    _attr_native_min_value = 0
    _attr_native_max_value = 100
    _attr_native_step = 1
    _attr_native_unit_of_measurement = PERCENTAGE

    @property
    def available(self) -> bool:
        return super().available and self.key in self.coordinator.data.settings

    @property
    def native_value(self) -> int | None:
        value = self.coordinator.data.settings.get(self.key)
        return value if isinstance(value, int) else None

    async def async_set_native_value(self, value: float) -> None:
        await self.coordinator.async_change(self.key, value)
