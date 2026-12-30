# Commander Core (1B1C:0C32), as measured

Everything here was checked on a real H150i Elite LCD XT: firmware 2.0.19, pump version 6, 360 mm radiator, 6 fans.
Raw replies are in `tests/fixtures/commander-core-fw2.0.19.json`. The reference implementation is OpenLinkHub `src/devices/cc/cc.go` (GPL-3.0-or-later).

## Transport

- HID interface `MI_00` (usage page FF42, usage 1). `MI_01` is input only; ignore it. No administrator rights needed.
- Reports are 65 bytes: report id `00`, then 64 bytes of payload. PID 0C1C uses 96-byte payloads.
- Request payload: `08`, command bytes, data, zero padding. Reply payload: `00`, the command byte echoed, a status byte, then data.
- Status `00` is success. `03` means the endpoint is unavailable (always so in onboard mode). `05` means unsupported property.
- One request, one reply, about 1 ms; the worst seen was 42 ms. Match replies by the echoed command and discard others.

## Properties

`02 PP` reads property PP; the value starts at payload[3], little-endian.

| PP | Meaning | Value seen |
|---|---|---|
| 03 | mode: 1 onboard, 2 software | |
| 11, 12 | vendor id, product id | 1B1C, 0C32 |
| 13 | firmware: major, minor, u16 build | 2, 0, 19 |
| 57 | pump version | 6 |
| 58 | radiator length in mm, u16 | 360 |

`01 03 00 02` switches to software mode, `01 03 00 01` to onboard mode.

## Endpoints

Read: close `05 01 01 EP`, open `0D 01 EP`, read `08 01`, close. Reply: `00 08 status`, u16 data type, count, data from payload[6].
Write: close, open, `06 01` + u16 length + `00 00` + data type + data, close. The length covers the data type and the data.

| EP | Type | Contents |
|---|---|---|
| 17 | 06 | speeds: u16 RPM per channel |
| 18 | 07 | duties: per channel `index 00 percent 00`. Readable and writable |
| 1A | 09 | connected channels: 07 connected, 02 connected without a tachometer signal |
| 20 | 0F | LEDs per channel: u16 status (2 = connected), u16 count |
| 21 | 10 | temperatures: status (00 = valid), i16 tenths of a degree. First is coolant, second the external probe |

Channel 0 is the pump, 1-6 are fans. Here: 24 LEDs on the pump ring, 8 on each fan, 72 in all.

## Lighting

Colours use endpoint 22 through handle 0, so it can stay open while handle 1 is used for everything else:
close `05 01 00` (the last byte is the handle), open `0D 00 22`, then for each frame `06 00` + u16 length + `00 00` + `12 00` + R G B per LED in channel order.
What does not fit in the first packet follows in `07 00` packets. Each packet gets a reply.

## Behaviour that matters for safety

- **Software mode freezes when its program dies.** iCUE hung on exit and left the fans at one duty for 50 minutes, whatever the temperature.
- **Onboard mode looks after itself**: pump on fixed duty, fans following the coolant. Verified under a 240 W load: 2255 RPM pump, 2100 RPM fans.
- In onboard mode every endpoint above answers status 03, so there are no readings.
- Re-entering software mode keeps the last software duties, so write fresh ones at once.
- A read of modes and speeds straight after a mode switch took about 350 ms.

## Never do this

- Never write endpoint 1E (LED port types). A wrong value can leave LEDs stuck until it is repaired by hand; the ports already identify themselves.
- Never write endpoints 60-62 with 6D (the onboard curve). The stored one is the safety net.
- Never send firmware or bootloader commands.

## Who is talking to it (measured 2026-12-30, iCUE 5.54.46, firmware 2.0.19)

Windows gives a copy of every reply to every handle that is open on the interface, whoever asked. So a program that only opens the device and reads can hear
whether another one controls it. `hardware-check listen 300` did that beside iCUE for five minutes, with the PC under full load:

| Reply to | In 300 s |
|---|---:|
| `05` close | 888 |
| `0d` open | 888 |
| `09` (iCUE asks for this after opening an endpoint; noCUE does not need it) | 888 |
| `08` read | 720 |
| `06` write | 168 |

3552 replies in bursts one second apart. The longest silence was 999 ms, in a run of 20 seconds before it 997 ms. Opening, reading and closing the handle changed nothing for
iCUE.

noCUE itself asks for the mode in every pass of its loop, once a second, so it can be heard in the same way. Nobody has seen the cooler send anything by itself on this
interface. `hardware-check cooler` tests that in both modes.
