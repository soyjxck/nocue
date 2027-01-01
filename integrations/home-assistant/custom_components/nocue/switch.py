# SPDX-License-Identifier: GPL-3.0-or-later
"""Saved global lights switch."""

from typing import Any

from homeassistant.components.switch import SwitchEntity
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity_platform import AddEntitiesCallback

from .coordinator import NoCueConfigEntry
from .entity import NoCueControl


async def async_setup_entry(
    hass: HomeAssistant, entry: NoCueConfigEntry, async_add_entities: AddEntitiesCallback
) -> None:
    async_add_entities([Lights(entry, "lights", "Lights")])


class Lights(NoCueControl, SwitchEntity):
    @property
    def is_on(self) -> bool | None:
        value = self.coordinator.data.settings.get(self.key)
        return value if isinstance(value, bool) else None

    async def async_turn_on(self, **kwargs: Any) -> None:
        await self.coordinator.async_change(self.key, True)

    async def async_turn_off(self, **kwargs: Any) -> None:
        await self.coordinator.async_change(self.key, False)
