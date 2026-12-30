# How to write a driver

noCUE wants to support every Corsair device. Nearly all of them are written without the device at hand, from the source of projects that have it working. So a driver has to be
right in what it sends, suspicious of what comes back, and honest about what nobody has tried.

## Where things go

One crate for each **family**: everything that is driven in the same way, whatever it is called on the box. What differs between models is data (a table), not code. A family
implements `Family<T>` from `crates/core/src/device.rs`, with one of these as `T`:

| Trait | For |
|---|---|
| `CoolingDevice` | Anything that turns fans or pumps. Its lights come through `lights()` |
| `LightingDevice` | Lights and nothing else |
| `ScreenDevice` | Screens |
| `MeterDevice` | Whatever only tells something, such as a power supply |

- `find` is called every second or two for as long as noCUE runs. It looks at what Windows knows about devices and **sends nothing**, because iCUE may be using them.
- `open` gets what the user has set for this device before (`Options`), and applies it.
- **Options** (`crates/core/src/option.rs`) are for everything else that a user can set: which fans hang on an RGB port, the brightness, the sensitivity of a mouse. The app shows
  them without knowing the device, so their names are plain English.
- `DeviceIdentity::id` is `family:SERIAL`. Without a serial number: the product number, or the place if several can be there. It never contains a slash.
- `is_tested` is true only for a model that somebody has seen working with noCUE. The app tells the user.

## Rules

1. **Send only what the reference sends**, byte for byte, and say in a comment which file and function it comes from. If two references disagree, or something looks like a mistake,
   say so and take the safer one.
2. **Know what the device keeps.** Its memory wears out, and some mistakes cannot be undone. Every command belongs to one of four classes, and the code says which:
   - *Passing*: gone at the latest when the power is cut. Any time.
   - *Kept*: a setting that the device remembers, such as the DPI of a mouse. Only for an option that the user has changed (`is_kept: true`): read it first, and write it once, only if
     it is different. Never in a loop and never while a slider moves.
   - *Stored*: profiles, macros, boot pictures and effects in the memory of the device. Only if the lead has agreed, and only when the user presses a button for exactly that.
   - *Never*: firmware, pairing, factory reset, serial numbers, and whatever can make a device useless. Not in the code. A fake device panics when it gets one.

   If it is unclear where a command belongs, take the stricter class.
3. **Everything takes a `Limit`** and respects it before every step: also in the middle of a frame, also when the device answers with nonsense for ever.
4. **Trust no answer.** Check the length, the echo of the command, the status and the range of every value. A value that makes no sense is missing, never zero and never a guess. No
   panic, no overflow and no endless loop, whatever comes back.
5. **One command at a time.** Several threads call a driver at once. Cooling goes before lighting: a frame may be dropped, a fan speed may not wait for one.
6. **Say goodbye.** Whatever a program has to do so that the device runs well without it belongs to `release`, or to onboard mode for a cooler. Also when the connection was just opened
   and something failed.
7. No serial numbers and no paths in error messages. Messages are for a user: what happened, and what to do next.

## Anything that cools

This decides whether a PC overheats, so it comes before everything else.

- **Nobody has tried it? Then nothing is sent to it until its owner agrees**, not even to hand it back. `crates/custody` sees to that, if `Model::is_tested` tells the truth.
- A pump never gets less than 50%, whatever it is asked for, and the driver is the last one to check that. The pump of a custom loop can hang on a port for fans, and the controller does
  not know. So the owner says for each port what hangs on it, and until then no such port goes below 50%.
- **What does the device do when the program dies?** Find out from the reference and write it at the top of the driver. If it goes on with the last speeds for ever, the driver needs a
  safe state (`DeviceMode::Onboard`): its own mode if it has one, otherwise a curve stored in the device that follows its own coolant, otherwise a fixed speed that is enough for any
  load. It has to be reached with as few commands as possible, and also through a second handle while the first one is stuck.
- **May two connections be open at once?** The rescue uses one of its own while the first may be stuck. If that can confuse the device, say so to the lead before anything else.
- noCUE must never leave a cooler worse off than it found it.

## Case lighting and power readings

Case layouts belong to the controller. A case section is a lighting zone, never a new motor channel. Preserve the whole-case zone ID unless the user selects individual sections. For the 1000D, include the logo and panel in the selected port's LED budget before allocating pass-through accessories. For the 5000T, the XT and LINK drivers have different frame layouts. Never use an adapter model hint alone to write a port setting.

USB supplies publish `power.out` in watts. Only a valid output reading gets `power.rated` and `load` (output as a percentage of the rated wattage). Keep `power.in.estimated` and `efficiency.estimated` distinct from measured output. The app uses `12v`, `5v` and `3v3` with the suffixes `.voltage`, `.current` and `.power`. An unavailable value must stay absent.

A LINK supply belongs to the hub. Its sensor IDs use its stable item key and the suffixes `-temperature`, `-fan-rpm`, `-rail-N-voltage`, `-rail-N-current` and `-estimated-output`. Rails 1, 2 and 3 correspond to +3.3 V, +5 V and +12 V. Keep optional PSU queries within their own deadline after sampling the motors and coolant. A missing estimate must never erase a hot coolant sample. A PSU tachometer belongs in the sensor list only, outside motor commands and stall detection.

## Tests

No driver is tried on a real device by whoever writes it. Each crate has a fake device that behaves like the real one, checks every byte it is sent and refuses what the real one
would refuse. Tests cover at least: the exact bytes of every command (from captures in the reference if there are any), every model in the table, answers that are late, short, wrong,
doubled or never come, unplugging at any moment, a stop in the middle of a frame, two threads at once, every option with values that do and do not fit, and saying goodbye after each kind
of failure.

At the end, say what is certain, what is only read from the reference, and what somebody who has the device should try first.
