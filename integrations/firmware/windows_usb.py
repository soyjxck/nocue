# SPDX-License-Identifier: GPL-3.0-or-later
"""Read the Windows PnP identity of one reviewed wired Corsair mouse. No HID handles."""

import ctypes as ct
import re
import sys

from integrations.firmware import payload


# Microsoft cfgmgr32.h and cfg.h. Use fixed Windows widths in the fake tests too.
DWORD = ct.c_uint32
PTR = ct.POINTER(DWORD)
PRESENT_USB = 0x100 | 0x1  # CM_GETIDLIST_FILTER_PRESENT | CM_GETIDLIST_FILTER_ENUMERATOR
CAPABILITIES = 0x10  # CM_DRP_CAPABILITIES
UNIQUE_ID = 0x10  # CM_DEVCAP_UNIQUEID
STARTED = 0x8
HAS_PROBLEM = 0x400
REG_DWORD = 4


def serial(pid="1B7A"):
    if sys.platform != "win32":
        raise ValueError("Windows Configuration Manager is required")
    cm = ct.WinDLL("cfgmgr32.dll", winmode=0x800)  # LOAD_LIBRARY_SEARCH_SYSTEM32
    for name, args in (
        ("CM_Get_Device_ID_List_SizeW", [PTR, ct.c_wchar_p, DWORD]),
        ("CM_Get_Device_ID_ListW", [ct.c_wchar_p, ct.c_wchar_p, DWORD, DWORD]),
        ("CM_Locate_DevNodeW", [PTR, ct.c_wchar_p, DWORD]),
        ("CM_Get_DevNode_Status", [PTR, PTR, DWORD, DWORD]),
        ("CM_Get_DevNode_Registry_PropertyW", [DWORD, DWORD, PTR, ct.c_void_p, PTR, DWORD]),
    ):
        fn = getattr(cm, name)
        fn.argtypes, fn.restype = args, DWORD
    return read(cm, pid)


def serial_value(ident):
    """Apply the same Windows serial rules to a PnP identity or a saved inventory."""
    if (not isinstance(ident, str) or not re.fullmatch(r"[a-zA-Z0-9_-]{6,64}", ident)
            or len(set(ident.lower())) < 2
            or ident.lower() in ("unknown", "default", "123456", "12345678", "1234567890")):
        raise ValueError("no usable serial")
    return ident.upper()


def read(cm, pid="1B7A"):
    if pid not in payload.RECORDS:
        raise ValueError("unsupported USB product")
    prefix = f"USB\\VID_1B1C&PID_{pid}\\"
    length = DWORD()
    if (cm.CM_Get_Device_ID_List_SizeW(ct.byref(length), "USB", PRESENT_USB)
            or not 2 <= length.value <= 1 << 20):
        raise ValueError("unavailable USB list")
    buffer = ct.create_unicode_buffer(length.value)
    if cm.CM_Get_Device_ID_ListW("USB", buffer, length.value, PRESENT_USB):
        raise ValueError("USB list changed")
    # Exclude interface IDs such as USB\VID_1B1C&PID_1B7A&MI_01 and all
    # receivers. A generated port path must never stand in for a serial.
    entries = buffer[:]
    if not entries.endswith("\0\0") or "\0\0" in entries.rstrip("\0"):
        raise ValueError("invalid USB list")
    matches = [v for v in entries.split("\0") if v.upper().startswith(prefix)]
    if len(matches) != 1:
        raise ValueError("expected one matching USB device")
    instance, = matches
    ident = serial_value(instance[len(prefix):])
    node, status, problem = DWORD(), DWORD(), DWORD()
    if (cm.CM_Locate_DevNodeW(ct.byref(node), instance, 0)
            or cm.CM_Get_DevNode_Status(ct.byref(status), ct.byref(problem), node.value, 0)
            or not status.value & STARTED or status.value & HAS_PROBLEM or problem.value):
        raise ValueError("USB device is not ready")
    kind, value, size = DWORD(), DWORD(), DWORD(ct.sizeof(DWORD))
    if (cm.CM_Get_DevNode_Registry_PropertyW(node.value, CAPABILITIES, ct.byref(kind),
                                              ct.byref(value), ct.byref(size), 0)
            or size.value != ct.sizeof(DWORD) or kind.value != REG_DWORD or not value.value & UNIQUE_ID):
        raise ValueError("the USB device has no unique hardware ID")
    return ident
