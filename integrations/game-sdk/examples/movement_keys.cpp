// SPDX-License-Identifier: GPL-3.0-or-later
#include <nocue/compat.hpp>
#include <chrono>
#include <iostream>
#include <string_view>
#include <thread>

using namespace nocue;

// Select the backend here. The effect keeps its original iCUE call sites.
namespace effects {
using compat::CorsairGetDevices;
using compat::CorsairGetLedLuidForKeyName;
using compat::CorsairSetLedColors;

CorsairError movement() {
    const CorsairDeviceFilter filter{CDT_Keyboard};
    CorsairDeviceInfo keyboard{};
    int count = 0;
    auto result = CorsairGetDevices(&filter, 1, &keyboard, &count);
    if (result != CE_Success) return result;
    if (!count) return CE_DeviceNotFound;

    CorsairLedLuid forward = 0;
    result = CorsairGetLedLuidForKeyName(keyboard.id, 'W', &forward);
    if (result != CE_Success) return result;
    const CorsairLedColor keys[] = {
        {forward, 255, 96, 0, 255}, {CLK_A, 0, 80, 200, 255},
        {CLK_S, 0, 80, 200, 255}, {CLK_D, 0, 80, 200, 255}};
    return CorsairSetLedColors(keyboard.id, 4, keys);
}
} // namespace effects

int main(int argc, char** argv) {
    const bool list = argc == 2 && std::string_view(argv[1]) == "--list";
    if (!list && (argc != 3 || std::string_view(argv[1]) != "--openrgb")) {
        std::cout << "Use --list for zone names or --openrgb \"Zone name\" to show WASD for five seconds.\n";
        return 0;
    }
    Lighting lighting;
    compat::Binding use(lighting);
    if (!list && lighting.setLayouts({{argv[2], CDT_Keyboard,
                                      {{CLK_W, 1, 0}, {CLK_A, 0, 1}, {CLK_S, 1, 1}, {CLK_D, 2, 1}}}}) != CE_Success)
        return 1;
    auto result = compat::CorsairConnect([](void*, const CorsairSessionStateChanged*) {}, nullptr);
    if (result != CE_Success) {
        std::cerr << "Enable noCUE OpenRGB and choose one unique zone with at least four LEDs.\n";
        return 1;
    }
    if (list) {
        for (const auto& name : lighting.zoneNames())
            std::cout << name << '\n';
    } else {
        result = effects::movement();
        if (result == CE_Success)
            std::this_thread::sleep_for(std::chrono::seconds(5));
        else
            std::cerr << "Cannot show movement keys. Check the zone and reconnect.\n";
    }
    compat::CorsairDisconnect();
    return result == CE_Success ? 0 : 1;
}
