# SPDX-License-Identifier: GPL-3.0-or-later
"""The noCUE dashboard's loopback-only HTTP/1.1 contract."""

import asyncio
import json
from typing import Any

from aiohttp import ClientError, ClientSession

from .const import DEFAULT_PORT
from .model import Snapshot, parse_state

HOST = f"127.0.0.1:{DEFAULT_PORT}"
MAX_RESPONSE = 2 * 1024 * 1024


class NoCueError(Exception):
    """The dashboard did not supply a usable response."""


def _command(state: Snapshot, key: str, value: Any) -> tuple[str, bytes]:
    """Accept only one option advertised in the last successful snapshot."""
    if not state.settings:
        raise NoCueError("Wait for noCUE to load its settings.")
    if key == "scene":
        valid = value is None or (isinstance(value, str) and value in state.scenes)
    elif key in state.zone_names:
        if not isinstance(value, str) or value not in state.choices.get(key, {}):
            raise NoCueError("Invalid zone effect.")
        request = {"id": key.removeprefix("zone:"), "action": "inherit"}
        if value != "inherit":
            request.update(action="set", effect=value)
        return "zone", _encode(request)
    elif key in ("profile", "effect", "lcdFace", "lcdRotation"):
        valid = isinstance(value, str) and value in state.choices.get(key, {})
        if valid and key == "lcdRotation":
            value = int(value)
    elif key in ("lights", "lcd", "lcdClock24", "reverse"):
        valid = key in state.settings and isinstance(value, bool)
    elif key in ("brightness", "lcdBrightness", "speed"):
        valid = key in state.settings and type(value) in (int, float) and 0 <= value <= 100 and int(value) == value
        if valid:
            value = int(value)
    else:
        valid = False
    if not valid:
        raise NoCueError("Invalid noCUE setting. Refresh the available choices.")
    field = "id" if key == "scene" else key
    return ("scene" if key == "scene" else "control"), _encode({field: value})


def _encode(request: dict) -> bytes:
    body = json.dumps(request, ensure_ascii=False, separators=(",", ":")).encode()
    if len(body) > 512:
        raise NoCueError("The setting exceeds the dashboard's 512-byte limit.")
    return body


class NoCueClient:
    """Connect only to loopback, even when using a different local tunnel port."""

    def __init__(self, session: ClientSession, port: int) -> None:
        if type(port) is not int or not 1 <= port <= 65535:
            raise ValueError("Invalid local port")
        self._base = f"http://127.0.0.1:{port}/api/"
        self._session = session

    async def _request(self, endpoint: str, body: bytes | None = None) -> Any:
        headers = {"Host": HOST, "Accept": "application/json"}
        if body is not None:
            headers.update({
                "Origin": f"http://{HOST}",
                "X-noCUE": endpoint,
                "Content-Type": "application/json",
                "Content-Length": str(len(body)),
            })
        try:
            async with asyncio.timeout(4), self._session.request(
                "GET" if body is None else "POST", self._base + endpoint,
                headers=headers, data=body, allow_redirects=False, auto_decompress=False,
            ) as response:
                if response.status == 503:
                    raise NoCueError("noCUE has no fresh service report.")
                if response.status != 200:
                    raise NoCueError(f"noCUE rejected the request (HTTP {response.status}).")
                if (
                    response.content_type != "application/json"
                    or response.content_length is None
                    or not 0 < response.content_length <= MAX_RESPONSE
                ):
                    raise NoCueError("Unexpected noCUE response type or size.")
                return json.loads(await response.read())
        except (ClientError, TimeoutError, OSError) as err:
            raise NoCueError("Cannot reach the noCUE dashboard.") from err
        except (ValueError, RecursionError) as err:
            raise NoCueError("Invalid JSON from noCUE.") from err

    async def async_state(self) -> Snapshot:
        data = await self._request("state")
        try:
            return parse_state(data)
        except ValueError as err:
            raise NoCueError("Unexpected noCUE state. Check the dashboard version.") from err

    async def async_change(self, state: Snapshot, key: str, value: Any) -> None:
        response = await self._request(*_command(state, key, value))
        if not isinstance(response, dict) or response.get("ok") is not True:
            raise NoCueError("noCUE did not confirm the change.")
