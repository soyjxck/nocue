# SPDX-License-Identifier: GPL-3.0-or-later
"""One exclusive Windows HID vendor collection with overlapped I/O.

The onboard editor and the standalone IRONCLAW tool share the Windows adapter.
The I/O wait has a deadline. A stalled driver may delay cancellation and cleanup.
"""
from contextlib import contextmanager
import ctypes as c
import re
import time


class Attributes(c.Structure):
    _fields_ = [("size", c.c_uint32), ("vid", c.c_uint16), ("pid", c.c_uint16), ("revision", c.c_uint16)]


def bind(library, name, result, *args):
    fn = getattr(library, name)
    fn.restype, fn.argtypes = result, args
    return fn


def check(ok):
    if not ok:
        raise OSError("Windows could not verify the device collection.")


class Windows:
    def __init__(self):
        import _winapi
        self.win = _winapi
        # Restrict DLL lookup to System32.
        hid = c.WinDLL("hid.dll", winmode=0x800)
        cfg = c.WinDLL("cfgmgr32.dll", winmode=0x800)
        ptr, dword, flag = c.c_void_p, c.c_uint32, c.c_ubyte
        self.guid = bind(hid, "HidD_GetHidGuid", None, ptr)
        self.size = bind(cfg, "CM_Get_Device_Interface_List_SizeW", dword, ptr, ptr, ptr, dword)
        self.list = bind(cfg, "CM_Get_Device_Interface_ListW", dword, ptr, ptr, ptr, dword, dword)
        self.attrs = bind(hid, "HidD_GetAttributes", flag, ptr, ptr)
        self.prepare = bind(hid, "HidD_GetPreparsedData", flag, ptr, ptr)
        self.free = bind(hid, "HidD_FreePreparsedData", flag, ptr)
        self.caps = bind(hid, "HidP_GetCaps", dword, ptr, ptr)
        self.serial = bind(hid, "HidD_GetSerialNumberString", flag, ptr, ptr, dword)
        self.flush = bind(hid, "HidD_FlushQueue", flag, ptr)

    def paths(self):
        guid = (c.c_uint32 * 4)()
        self.guid(guid)
        count = c.c_uint32()
        check(self.size(c.byref(count), guid, None, 0) == 0 and 1 <= count.value <= 1048576)
        buffer = c.create_unicode_buffer(count.value)
        check(self.list(guid, None, buffer, count, 0) == 0)
        return buffer[:].split("\0")

    @contextmanager
    def handle(self, path, exclusive):
        win = self.win
        access = (win.GENERIC_READ | win.GENERIC_WRITE) if exclusive else 0
        # Shared metadata-only inspection, then no sharing on the vendor collection.
        try:
            handle = win.CreateFile(path, access, 0 if exclusive else 3, 0, win.OPEN_EXISTING,
                                    win.FILE_FLAG_OVERLAPPED, 0)
        except OSError as exc:
            raise OSError("Cannot open the device. It may be in use by another controller.") from exc
        try:
            yield handle
        finally:
            win.CloseHandle(handle)

    def inspect(self, handle, pid, *, usage_page=0xFFC2, usage=None):
        attr = Attributes(size=c.sizeof(Attributes))
        check(self.attrs(handle, c.byref(attr)) and attr.vid == 0x1B1C and attr.pid == int(pid, 16))
        data = c.c_void_p()
        check(self.prepare(handle, c.byref(data)) and data.value)
        # HIDP_CAPS contains 32 USHORTs, starting with usage, page and report lengths.
        caps = (c.c_uint16 * 32)()
        try:
            check(self.caps(data, caps) == 0x00110000)
        finally:
            self.free(data)
        if caps[1] != usage_page or (usage is not None and caps[0] != usage):
            return None
        check(caps[2] == caps[3] == 65)
        text = c.create_unicode_buffer(128)
        check(self.serial(handle, text, c.sizeof(text)))
        serial = text.value.strip()
        if len(serial) < 4 or len(set(serial)) < 2 or not serial.isprintable():
            raise ValueError("A stable device serial number is required.")
        return serial

    def transfer(self, handle, data=None):
        win = self.win
        if data is None:
            op, status = win.ReadFile(handle, 65, overlapped=True)
        else:
            op, status = win.WriteFile(handle, data, overlapped=True)
        # CPython retains the event and buffer through cancellation and completion.
        try:
            if status == win.ERROR_IO_PENDING:
                if win.WaitForSingleObject(op.event, 1000) != win.WAIT_OBJECT_0:
                    raise TimeoutError("Device request timed out.")
            elif status:
                raise OSError("Device transfer failed.")
        except BaseException:
            try:
                op.cancel()
            finally:
                op.GetOverlappedResult(True)
            raise
        count, error = op.GetOverlappedResult(True)
        if error or count != 65:
            raise OSError("Incomplete device report.")
        if data is None:
            return bytes(op.getbuffer())


class Link:
    def __init__(self, windows, handle, serial):
        self.windows, self.handle, self.serial = windows, handle, serial

    def send(self, packet, *, discard_input=False):
        if len(packet) != 64:
            raise ValueError("Invalid report length.")
        time.sleep(0.012)
        if discard_input:
            check(self.windows.flush(self.handle))
        self.windows.transfer(self.handle, b"\0" + packet)

    def query(self, packet):
        self.send(packet, discard_input=True)
        reply = self.windows.transfer(self.handle)
        if len(reply) != 65 or reply[0] != 0:
            raise OSError("Unexpected device report ID or length.")
        return reply[1:]


@contextmanager
def open_keyboard(pid, windows=None):
    windows = windows or Windows()
    allowed = re.compile(r"\\\\\?\\hid#vid_1b1c&pid_" + re.escape(pid) + r"&mi_01(?:&col[0-9a-f]{2})?#", re.I)
    candidates = []
    for path in windows.paths():
        if allowed.match(path):
            with windows.handle(path, False) as handle:
                serial = windows.inspect(handle, pid)
                if serial:
                    candidates.append((path, serial))
    if len(candidates) != 1:
        raise ValueError("Connect exactly one matching device with 65-byte vendor reports.")
    path, serial = candidates[0]
    with windows.handle(path, True) as handle:
        if windows.inspect(handle, pid) != serial:
            raise ValueError("The device changed while opening it.")
        time.sleep(0.1)
        yield Link(windows, handle, serial)
