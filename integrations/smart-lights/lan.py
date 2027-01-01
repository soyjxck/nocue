# SPDX-License-Identifier: GPL-3.0-or-later
"""Local protocols. Use direct connections to fixed ports, without proxies or redirects."""

import colorsys
from contextlib import closing, contextmanager
import hashlib
import http.client
import json
import socket
import ssl
import time

from settings import Error, access, decode, hue_id, label, require, snapshot

TIMEOUT = 2
MAX_REPLY = 4 * 1024 * 1024


def request(conn, method, path, body=None, token=None):
    headers = {"Connection": "close"}
    payload = None
    if token is not None:
        headers["hue-application-key"] = token
    if body is not None:
        payload = json.dumps(body, separators=(",", ":")).encode()
        headers["Content-Type"] = "application/json"
    conn.request(method, path, payload, headers)
    with conn.getresponse() as response:
        if not 200 <= response.status < 300:
            raise Error(f"HTTP {response.status}. Check the connection and pairing.")
        raw = response.read(MAX_REPLY + 1)
        require(len(raw) <= MAX_REPLY, "Response is too large.")
        require(not response.length, "Incomplete response.")
        return decode(raw) if raw else None


def read_nocue():
    with closing(http.client.HTTPConnection("127.0.0.1", 6744, timeout=TIMEOUT)) as conn:
        return snapshot(request(conn, "GET", "/api/state"))


@contextmanager
def hue_peer(ip, pin=None):
    # The local certificate doesn't name the IP. Authenticate the exact certificate
    # pinned during pairing before sending any HTTP headers, including the app key.
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.check_hostname = False
    context.verify_mode = ssl.CERT_NONE
    with closing(http.client.HTTPSConnection(ip, 443, timeout=TIMEOUT, context=context)) as conn:
        conn.auto_open = False  # Don't silently reconnect after checking the peer.
        conn.connect()
        fingerprint = hashlib.sha256(conn.sock.getpeercert(binary_form=True)).hexdigest()
        require(pin is None or fingerprint == pin,
                "Hue certificate changed. Verify the bridge before pairing again.")
        yield conn, fingerprint


def pair(kind, ip):
    if kind == "hue":
        with hue_peer(ip) as (_, pin):
            print(f"Hue at {ip} presented certificate SHA-256 {pin}")
        answer = input("Verify the bridge, press its link button and type pair to trust this certificate: ")
        require(answer.strip() == "pair", "Pairing cancelled.")
        with hue_peer(ip, pin) as (conn, _):
            data = request(conn, "POST", "/api", {"devicetype": "noCUE#smart-lights"})
        require(isinstance(data, list) and len(data) == 1 and isinstance(data[0], dict)
                and isinstance(data[0].get("success"), dict), "Press the Hue link button and try again.")
        return access(kind, data[0]["success"].get("username"), pin)
    with closing(http.client.HTTPConnection(ip, 16021, timeout=TIMEOUT)) as conn:
        data = request(conn, "POST", "/api/v1/new")
    require(isinstance(data, dict), "Put the Nanoleaf controller in pairing mode and try again.")
    return access(kind, data.get("auth_token"))


def hue(ip, key, path, body=None):
    require(key.pin, "Pair the Hue bridge first.")
    with hue_peer(ip, key.pin) as (conn, _):
        reply = request(conn, "GET" if body is None else "PUT",
                        "/clip/v2/resource/" + path, body, key.token)
    require(isinstance(reply, dict) and reply.get("errors") == []
            and isinstance(reply.get("data"), list) and all(isinstance(x, dict) for x in reply["data"]),
            "Hue rejected the request. Check the room, scene and bridge.")
    require(body is None or reply["data"], "Hue did not confirm the change.")
    return reply["data"]


def nanoleaf(ip, key, path, body=None):
    with closing(http.client.HTTPConnection(ip, 16021, timeout=TIMEOUT)) as conn:
        return request(conn, "GET" if body is None else "PUT", f"/api/v1/{key.token}/{path}", body)


def reference(item, key):
    ref = item.get(key)
    require(isinstance(ref, dict))
    return hue_id(ref.get("rid"))


def name(item):
    info = item.get("metadata")
    require(isinstance(info, dict) and label(info.get("name")))
    return info["name"]


def catalogue(kind, ip, key):
    if kind == "nanoleaf":
        effects = nanoleaf(ip, key, "effects/effectsList")
        require(isinstance(effects, list) and all(map(label, effects)))
        return effects
    groups = {}
    for resource in ("room", "zone"):
        for item in hue(ip, key, resource):
            services = item.get("services")
            require(isinstance(services, list))
            for service in services:
                if isinstance(service, dict) and service.get("rtype") == "grouped_light":
                    groups[hue_id(item.get("id"))] = {
                        "name": name(item), "group": hue_id(service.get("rid")), "scenes": {}
                    }
    for item in hue(ip, key, "scene"):
        group = groups.get(reference(item, "group"))
        if group:
            group["scenes"][hue_id(item.get("id"))] = name(item)
    return list(groups.values())


def xy(rgb):
    # Convert sRGB to linear light, then CIE XYZ (D65) and chromaticity.
    def linear(v):
        v /= 255
        return v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4

    r, g, b = map(linear, rgb)
    x = 0.4124564 * r + 0.3575761 * g + 0.1804375 * b
    y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b
    z = 0.0193339 * r + 0.1191920 * g + 0.9503041 * b
    total = x + y + z  # Black has already become power off.
    return {"x": round(x / total, 5), "y": round(y / total, 5)}


def set_hue(device, key, target):
    group = "grouped_light/" + device.group
    if not target.look:
        hue(device.ip, key, group, {"on": {"on": False}})
        return

    dimming = {"brightness": target.brightness}
    if target.look.scene:
        # A Hue scene controls its own room. Never recall one from another room.
        scene = "scene/" + target.look.scene
        groups, scenes = hue(device.ip, key, group), hue(device.ip, key, scene)
        require(len(groups) == len(scenes) == 1
                and reference(groups[0], "owner") == reference(scenes[0], "group"),
                "Use a Hue scene that belongs to the selected group.")
        hue(device.ip, key, scene, {"recall": {"action": "active", "dimming": dimming}})
    else:
        hue(device.ip, key, group, {"on": {"on": True}, "dimming": dimming,
                                    "color": {"xy": xy(target.look.rgb)}})


def set_nanoleaf(device, key, target):
    state = {"on": {"value": bool(target.look)}}
    if target.look:
        state["brightness"] = {"value": target.brightness}
        if target.look.rgb:
            h, s, _ = colorsys.rgb_to_hsv(*(v / 255 for v in target.look.rgb))
            state["hue"] = {"value": round(h * 360) % 360}
            state["sat"] = {"value": round(s * 100)}
    nanoleaf(device.ip, key, "state", state)
    if target.look and target.look.scene:
        nanoleaf(device.ip, key, "effects", {"select": target.look.scene})


def set_govee(ip, target):
    commands = [("turn", {"value": int(bool(target.look))})]
    if target.look:
        color = dict(zip("rgb", target.look.rgb))
        commands.extend([("colorwc", {"color": color, "colorTemInKelvin": 0}),
                         ("brightness", {"value": target.brightness})])
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(TIMEOUT)
        for index, (cmd, data) in enumerate(commands):
            if index:
                time.sleep(0.1)
            payload = json.dumps({"msg": {"cmd": cmd, "data": data}}, separators=(",", ":")).encode()
            require(sock.sendto(payload, (ip, 4003)) == len(payload), "Could not send the Govee command.")


def apply(device, key, target):
    if device.kind == "hue":
        set_hue(device, key, target)
    elif device.kind == "nanoleaf":
        set_nanoleaf(device, key, target)
    elif device.kind == "govee":
        set_govee(device.ip, target)
    else:
        raise Error("Unsupported LAN light type.")
