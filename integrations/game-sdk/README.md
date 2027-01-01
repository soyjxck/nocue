# Game lighting for noCUE

A Windows game with source access can send lighting effects to the [noCUE OpenRGB bridge](../../docs/INTEGRATIONS.md#openrgb). This C++17 static library implements a subset of the [public iCUE lighting API](https://corsairofficial.github.io/cue-sdk/) as methods on a game-owned `nocue::Lighting` object. You must build the adapter into the game or an authorised extension.

**Existing game binaries do not gain iCUE support.** There is no DLL replacement, injection, patch, or iCUE service emulation. The adapter uses only an IPv4 loopback TCP connection. It includes no hardware or service client.

## Build and test

Run these commands from the noCUE repository root with CMake 3.20 or newer and a Windows C++17 toolchain. The default build needs only the standard library and Windows Winsock 2.

```powershell
cmake -S integrations/game-sdk -B artifacts/game-sdk/build
cmake --build artifacts/game-sdk/build --config Release --parallel 1
ctest --test-dir artifacts/game-sdk/build -C Release --output-on-failure
```

The test runs a fake OpenRGB server on a private, automatically assigned loopback port. It never connects to port 6743. It checks fragmented discovery, exact RGB frames, long zones, disconnects, stale IDs, the async queue and malformed replies. It needs no game, SDK, noCUE app, service or hardware.

## Add the adapter to a game

Add this directory to the game's CMake build and link the game target. Replace the source path and target name as needed.

```cmake
add_subdirectory("../noCue/integrations/game-sdk" nocue-game-sdk)
target_link_libraries(my_game PRIVATE nocue_game_sdk)
```

If your game already uses the [official C++ headers](https://github.com/CorsairOfficial/cue-sdk/tree/master/src/include), set `NOCUE_ICUE_INCLUDE_DIR` to their directory at CMake configure time. The adapter will use the game's `iCUESDK.h`, `iCUESDKGlobal.h` and `iCUESDKLedIdEnum.h` declarations. The default build supplies standalone types in namespace `nocue`. Neither mode links an iCUE library. Maintain the same setting across translation units.

Keep one `nocue::Lighting` object alive while the player has enabled game lighting. Route the supported calls through that instance. For example, after connecting, this function lights the first LED on the first available zone.

```cpp
#include <nocue/lighting.hpp>
using namespace nocue;

CorsairError showHit(Lighting& lighting) {
    CorsairDeviceInfo devices[CORSAIR_DEVICE_COUNT_MAX]{};
    const CorsairDeviceFilter filter{static_cast<int>(CDT_All)};
    int n = 0;
    auto status = lighting.CorsairGetDevices(&filter, CORSAIR_DEVICE_COUNT_MAX, devices, &n);
    if (status != CE_Success) return status;
    if (n == 0) return CE_DeviceNotFound;

    CorsairLedPosition leds[CORSAIR_DEVICE_LEDCOUNT_MAX]{};
    status = lighting.CorsairGetLedPositions(devices[0].id, CORSAIR_DEVICE_LEDCOUNT_MAX, leds, &n);
    if (status != CE_Success) return status;
    if (n == 0) return CE_DeviceNotFound;
    const CorsairLedColor hit{leds[0].id, 240, 30, 10, 255};
    return lighting.CorsairSetLedColors(devices[0].id, 1, &hit);
}
```

[The complete health-bar example](examples/health_bar.cpp) shows connection, discovery, buffered updates across all zones, completion and disconnect. Running it without arguments only prints instructions.

## Player setup

1. In the noCUE Windows app, enable **Settings → Local connections → OpenRGB**. Keep the app running. The demo has no listener. The local bridge has no password, so enable it only on a trusted PC.
2. Enable the game's noCUE option. Only one client can use `127.0.0.1:6743` at a time. The dashboard is unnecessary.
3. To try the example, run the built `health_bar.exe` with `--openrgb`. It temporarily changes **all exposed zones** for five seconds. The executable is usually under `artifacts/game-sdk/build/Release` with Visual Studio or directly under the build directory with Ninja.
4. Disconnect when leaving the game or disabling lighting. The bridge refreshes streamed zones while connected. Saved effects resume within about three seconds of the last refresh. Global brightness, the lights switch and identify flashes still apply.

## Compatibility and limits

| Public calls | Adapter behaviour |
| --- | --- |
| `CorsairConnect`, `CorsairDisconnect` | Synchronous discovery with a three-second deadline. Reports connecting, connected or refused. Session version fields are zero. A failed write reports connection loss. Disconnect drains accepted batches, discards unflushed changes and reports closed. |
| `CorsairGetDevices`, `CorsairGetDeviceInfo`, `CorsairGetLedPositions` | Each noCUE zone appears as one or more `CDT_LedController` devices. Use `CDT_All` or include that bit in the filter. Each device has one linear DIY channel, logical positions starting at zero and one-based LED IDs in `CLG_DIY_Channel1`. Use the IDs returned by discovery. |
| `CorsairSetLedColors` | Sends a complete Direct frame for the affected zone. Partial updates preserve the other submitted pixels. A new zone starts black. Unknown LED IDs are ignored. The last duplicate wins. Alpha is blended over black, so set `a = 255` for full colour. |
| `CorsairSetLedColorsBuffer`, `CorsairSetLedColorsFlushBufferAsync` | Stage changes locally, then flush all changed zones. Slices of one zone share a frame. There can be one active batch and one waiting. If the queue is full, `CE_InvalidOperation` leaves changes staged for retry. A rejected flush has no callback. |
| `CorsairGetLedColors` | Returns the last submitted RGB with alpha 255, including accepted queued frames. Excludes unflushed changes and any later adjustments by noCUE. There is no hardware readback. |
| `CorsairRequestControl`, `CorsairReleaseControl` | Shared access only. Exclusive requests return `CE_NotAllowed`. Release leaves shared access active. Disconnect to end streaming. |

- Use one lighting thread for calls. Keep callbacks short, non-throwing and free of adapter calls. Completion runs on a writer thread. Connection loss can also be reported there. Keep callback contexts alive through completion or disconnect. Handle errors without interrupting gameplay.
- Reconnect and rediscover after a topology change or connection loss. IDs are session-specific. There is no background reconnect. The adapter checks the bridge's v4 Direct description before accepting devices. This check does not authenticate the listener.
- A zone of up to 4,096 LEDs is split into consecutive groups of up to 512. The model label shows the part number. Discovery fails with `CE_IncompatibleProtocol` if more than 64 logical devices would be required. Each colour call accepts 1 to 512 entries. A successful write means TCP accepted the data. The bridge may coalesce frames, so aim for at most 30 updates per second.
- Physical key positions, device-specific LED layouts, layered blending, event and key handling, properties, and other SDK calls are outside this subset. Games that filter only for keyboards or use fixed key IDs will need to map their effects to the discovered strips.
- The adapter is independent of Corsair. It is distributed under [GPL-3.0-or-later](../../LICENSE). No vendor headers or binaries are bundled.
