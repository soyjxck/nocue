# SPDX-License-Identifier: GPL-3.0-or-later
"""Poll on demand or clear the manual scene choice."""

from homeassistant.components.button import ButtonEntity
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity_platform import AddEntitiesCallback

from .coordinator import NoCueConfigEntry
from .entity import NoCueControl, NoCueEntity


async def async_setup_entry(
    hass: HomeAssistant, entry: NoCueConfigEntry, async_add_entities: AddEntitiesCallback
) -> None:
    buttons = [RefreshButton(entry, "refresh", "Refresh")]
    if entry.runtime_data.allow_control:
        buttons.append(ClearSceneButton(entry, "clear_scene", "Clear scene"))
    async_add_entities(buttons)


class RefreshButton(NoCueEntity, ButtonEntity):
    _attr_icon = "mdi:refresh"

    @property
    def available(self) -> bool:
        # Allow an immediate retry after the dashboard comes back.
        return True

    async def async_press(self) -> None:
        await self.coordinator.async_request_refresh()


class ClearSceneButton(NoCueControl, ButtonEntity):
    async def async_press(self) -> None:
        await self.coordinator.async_change("scene", None)
