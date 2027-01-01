// SPDX-License-Identifier: GPL-3.0-or-later
#include <nocue/lighting.hpp>
#include <chrono>
#include <future>
#include <iostream>
#include <string_view>
#include <thread>

using namespace nocue;

static CorsairError healthBar(Lighting& lighting, int percent) {
    const CorsairDeviceFilter filter{static_cast<int>(CDT_All)};
    CorsairDeviceInfo devices[CORSAIR_DEVICE_COUNT_MAX]{};
    int count = 0;
    auto status = lighting.CorsairGetDevices(&filter, CORSAIR_DEVICE_COUNT_MAX, devices, &count);
    if (status != CE_Success) return status;
    if (count == 0) return CE_DeviceNotFound;

    for (int i = 0; i < count; ++i) {
        CorsairLedPosition positions[CORSAIR_DEVICE_LEDCOUNT_MAX]{};
        int leds = 0;
        status = lighting.CorsairGetLedPositions(devices[i].id, CORSAIR_DEVICE_LEDCOUNT_MAX, positions, &leds);
        if (status != CE_Success) return status;

        CorsairLedColor colors[CORSAIR_DEVICE_LEDCOUNT_MAX]{};
        for (int j = 0; j < leds; ++j) {
            colors[j] = {positions[j].id, 0, 0, 0, 255};
            if (j * 100 < percent * leds) {
                if (percent <= 30)
                    colors[j].r = 220;
                else
                    colors[j].g = 150;
            }
        }
        status = lighting.CorsairSetLedColorsBuffer(devices[i].id, leds, colors);
        if (status != CE_Success) return status;
    }

    // This console demo waits on its own thread. A game can poll a future on
    // subsequent ticks instead. Keep the callback context alive until completion.
    std::promise<CorsairError> completion;
    auto result = completion.get_future();
    status = lighting.CorsairSetLedColorsFlushBufferAsync(
        [](void* data, CorsairError error) { static_cast<std::promise<CorsairError>*>(data)->set_value(error); },
        &completion);
    return status == CE_Success ? result.get() : status;
}

int main(int argc, char** argv) {
    if (argc != 2 || std::string_view(argv[1]) != "--openrgb") {
        std::cout << "Pass --openrgb to display a health bar on all noCUE lighting zones for five seconds.\n";
        return 0;
    }
    Lighting lighting;
    auto status = lighting.CorsairConnect([](void*, const CorsairSessionStateChanged*) {}, nullptr);
    if (status != CE_Success) {
        std::cerr << "Cannot connect. Enable OpenRGB in noCUE and close other lighting clients.\n";
        return 1;
    }
    for (int health : {100, 75, 50, 25, 10}) {
        status = healthBar(lighting, health);
        if (status != CE_Success) {
            std::cerr << "Cannot show the health bar. Check the available zones and reconnect.\n";
            break;
        }
        std::this_thread::sleep_for(std::chrono::seconds(1));
    }
    lighting.CorsairDisconnect();
    return status == CE_Success ? 0 : 1;
}
