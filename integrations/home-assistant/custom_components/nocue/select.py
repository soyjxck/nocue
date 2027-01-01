# SPDX-License-Identifier: GPL-3.0-or-later
"""Cooling presets and lighting effects come from the live catalogues."""

from homeassistant.components.select import SelectEntity
from homeassistant.core import HomeAssistant
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers.entity_platform import AddEntitiesCallback

from .coordinator import NoCueConfigEntry
from .entity import NoCueControl, discover


async def async_setup_entry(
    hass: HomeAssistant, entry: NoCueConfigEntry, async_add_entities: AddEntitiesCallback
) -> None:
    async_add_entities([
        NoCueSelect(entry, "profile", "Base cooling profile"),
        NoCueSelect(entry, "effect", "Lighting effect"),
    ])

    def optional() -> dict[str, str]:
        data = entry.runtime_data.data
        labels = {key: name + " effect" for key, name in data.zone_names.items()}
        if "lcdFace" in data.choices:
            labels.update(lcdFace="Default LCD face", lcdRotation="Default LCD rotation")
        return labels

    discover(entry, async_add_entities, optional, NoCueSelect)


class NoCueSelect(NoCueControl, SelectEntity):
    @property
    def _choices(self) -> dict[str, str]:
        return self.coordinator.data.choices.get(self.key, {})

    @property
    def available(self) -> bool:
        return super().available and bool(self._choices)

    @property
    def options(self) -> list[str]:
        return list(self._choices.values())

    @property
    def current_option(self) -> str | None:
        current = self.coordinator.data.settings.get(self.key)
        return self._choices.get(current) if isinstance(current, str) else None

    async def async_select_option(self, option: str) -> None:
        for key, label in self._choices.items():
            if label == option:
                await self.coordinator.async_change(self.key, key)
                return
        raise HomeAssistantError("This noCUE option is no longer available.")
