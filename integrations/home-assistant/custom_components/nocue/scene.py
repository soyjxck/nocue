# SPDX-License-Identifier: GPL-3.0-or-later
"""Activate an existing noCUE scene by its stable ID."""

from typing import Any

from homeassistant.components.scene import Scene
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity_platform import AddEntitiesCallback

from .coordinator import NoCueConfigEntry
from .entity import NoCueControl, discover


async def async_setup_entry(
    hass: HomeAssistant, entry: NoCueConfigEntry, async_add_entities: AddEntitiesCallback
) -> None:
    discover(entry, async_add_entities, lambda: entry.runtime_data.data.scenes, NoCueScene)


class NoCueScene(NoCueControl, Scene):
    def __init__(self, entry: NoCueConfigEntry, scene_id: str, name: str) -> None:
        super().__init__(entry, f"scene:{scene_id}", name)
        self._scene_id = scene_id

    @property
    def name(self) -> str:
        return self.coordinator.data.scenes.get(self._scene_id, self._attr_name)

    @property
    def available(self) -> bool:
        return super().available and self._scene_id in self.coordinator.data.scenes

    @property
    def extra_state_attributes(self) -> dict:
        return {"active": self._scene_id in self.coordinator.data.active}

    async def async_activate(self, **kwargs: Any) -> None:
        await self.coordinator.async_change("scene", self._scene_id)
