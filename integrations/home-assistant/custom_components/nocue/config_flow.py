# SPDX-License-Identifier: GPL-3.0-or-later
"""Set up a local noCUE dashboard or a private loopback tunnel."""

from collections.abc import Mapping
from typing import Any

import voluptuous as vol

from homeassistant.config_entries import (
    ConfigEntry,
    ConfigFlow,
    ConfigFlowResult,
    OptionsFlowWithReload,
)
from homeassistant.const import CONF_PORT
from homeassistant.core import callback
from homeassistant.helpers.aiohttp_client import async_get_clientsession

from .api import NoCueClient, NoCueError
from .const import CONF_ALLOW_CONTROL, CONF_POLL_SECONDS, DEFAULT_INTERVAL, DEFAULT_PORT, DOMAIN


def _options(values: Mapping[str, Any]) -> dict:
    return {
        vol.Required(CONF_ALLOW_CONTROL, default=values.get(CONF_ALLOW_CONTROL, False)): bool,
        vol.Required(
            CONF_POLL_SECONDS, default=values.get(CONF_POLL_SECONDS, DEFAULT_INTERVAL)
        ): vol.All(vol.Coerce(int), vol.Range(min=5, max=300)),
    }


class NoCueConfigFlow(ConfigFlow, domain=DOMAIN):
    VERSION = 1

    async def async_step_user(self, user_input: dict | None = None) -> ConfigFlowResult:
        errors = {}
        values = user_input or {}
        port = values.get(CONF_PORT, DEFAULT_PORT)
        if user_input is not None:
            data = {CONF_PORT: port}
            # The dashboard deliberately supplies no system serial or device ID.
            self._async_abort_entries_match(data)
            client = NoCueClient(async_get_clientsession(self.hass), port)
            try:
                await client.async_state()
            except NoCueError:
                errors["base"] = "cannot_connect"
            else:
                return self.async_create_entry(
                    title="noCUE" if port == DEFAULT_PORT else f"noCUE ({port})",
                    data=data,
                    options={k: values[k] for k in (CONF_ALLOW_CONTROL, CONF_POLL_SECONDS)},
                )
        return self.async_show_form(
            step_id="user",
            data_schema=vol.Schema({
                vol.Required(CONF_PORT, default=port): vol.All(
                    vol.Coerce(int), vol.Range(min=1, max=65535)
                ),
                **_options(values),
            }),
            errors=errors,
        )

    @staticmethod
    @callback
    def async_get_options_flow(config_entry: ConfigEntry) -> OptionsFlowWithReload:
        return NoCueOptionsFlow()


class NoCueOptionsFlow(OptionsFlowWithReload):
    async def async_step_init(self, user_input: dict | None = None) -> ConfigFlowResult:
        if user_input is not None:
            return self.async_create_entry(title="", data=user_input)
        return self.async_show_form(
            step_id="init", data_schema=vol.Schema(_options(self.config_entry.options))
        )
