# SPDX-License-Identifier: GPL-3.0-or-later
"""Home Assistant support for the noCUE Windows dashboard."""

from homeassistant.const import Platform
from homeassistant.core import HomeAssistant

from .coordinator import NoCueConfigEntry, NoCueCoordinator

MONITOR = (Platform.SENSOR, Platform.BINARY_SENSOR, Platform.BUTTON)
CONTROL = (Platform.SCENE, Platform.SELECT, Platform.SWITCH, Platform.NUMBER)


def _platforms(coordinator: NoCueCoordinator) -> tuple[Platform, ...]:
    return MONITOR + CONTROL if coordinator.allow_control else MONITOR


async def async_setup_entry(hass: HomeAssistant, entry: NoCueConfigEntry) -> bool:
    coordinator = NoCueCoordinator(hass, entry)
    await coordinator.async_config_entry_first_refresh()
    entry.runtime_data = coordinator
    await hass.config_entries.async_forward_entry_setups(entry, _platforms(coordinator))
    return True


async def async_unload_entry(hass: HomeAssistant, entry: NoCueConfigEntry) -> bool:
    return await hass.config_entries.async_unload_platforms(entry, _platforms(entry.runtime_data))
