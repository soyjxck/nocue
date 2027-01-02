# SPDX-License-Identifier: GPL-3.0-or-later
"""Share one poll and serialize calls to the dashboard."""

import asyncio
from datetime import timedelta
import logging
from typing import Any

from homeassistant.config_entries import ConfigEntry
from homeassistant.const import CONF_PORT
from homeassistant.core import HomeAssistant
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers.aiohttp_client import async_get_clientsession
from homeassistant.helpers.update_coordinator import DataUpdateCoordinator, UpdateFailed

from .api import NoCueClient, NoCueError
from .const import CONF_ALLOW_CONTROL, CONF_POLL_SECONDS, DEFAULT_INTERVAL, DOMAIN
from .model import Reading, Snapshot


class NoCueCoordinator(DataUpdateCoordinator[Snapshot]):
    def __init__(self, hass: HomeAssistant, entry: ConfigEntry) -> None:
        seconds = entry.options.get(CONF_POLL_SECONDS, DEFAULT_INTERVAL)
        super().__init__(
            hass, logging.getLogger(__name__), config_entry=entry, name=DOMAIN,
            update_interval=timedelta(seconds=seconds), always_update=False,
        )
        self.client = NoCueClient(async_get_clientsession(hass), entry.data[CONF_PORT])
        self.allow_control = entry.options.get(CONF_ALLOW_CONTROL) is True
        self._lock = asyncio.Lock()

    async def _async_update_data(self) -> Snapshot:
        try:
            async with self._lock:
                data = await self.client.async_state()
            if not self.allow_control and data.settings:
                data.binary["lights"] = Reading(
                    "Lights", "switch", data.settings["lights"],
                    {key: data.settings[key] for key in ("brightness", "effect")},
                )
            return data
        except NoCueError as err:
            raise UpdateFailed(str(err)) from err

    async def async_change(self, key: str, value: Any) -> None:
        async with self._lock:
            if not self.allow_control or not self.last_update_success:
                raise HomeAssistantError("noCUE is read-only or unavailable.")
            try:
                await self.client.async_change(self.data, key, value)
            except NoCueError as err:
                raise HomeAssistantError(str(err)) from err
        # Active scenes and the effective profile arrive on successive service
        # reports. Wait outside the lock, then refresh even during HA's cooldown.
        if key in ("scene", "profile"):
            await asyncio.sleep(2.5)
            await self.async_refresh()
        else:
            await self.async_request_refresh()


NoCueConfigEntry = ConfigEntry[NoCueCoordinator]
