// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "lighting_types.hpp"
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace nocue {
// An explicit presentation of a single, uniquely named noCUE zone. For a
// keyboard, keys are in strip order and each occupies a contiguous run of LEDs.
struct ZoneLayout {
    std::string zone;
    CorsairDeviceType type;
    std::vector<CorsairLedPosition> keys{};
};

// One game-owned session. Call on a single lighting thread. Callbacks should
// signal the game and return without re-entering the adapter or throwing.
class Lighting final {
  public:
    explicit Lighting(std::uint16_t loopbackPort = 6743);
    ~Lighting();
    Lighting(const Lighting&) = delete;
    Lighting& operator=(const Lighting&) = delete;

    // Set while disconnected. An empty list restores the default strip layout.
    CorsairError setLayouts(std::vector<ZoneLayout> layouts);
    std::vector<std::string> zoneNames() const;

    CorsairError CorsairConnect(CorsairSessionStateChangedHandler handler, void* context);
    CorsairError CorsairGetSessionDetails(CorsairSessionDetails* details);
    CorsairError CorsairDisconnect();
    CorsairError CorsairGetDevices(const CorsairDeviceFilter* filter, int sizeMax, CorsairDeviceInfo* devices,
                                   int* size);
    CorsairError CorsairGetDeviceInfo(const CorsairDeviceId deviceId, CorsairDeviceInfo* info);
    CorsairError CorsairGetLedPositions(const CorsairDeviceId deviceId, int sizeMax, CorsairLedPosition* positions,
                                        int* size);
    CorsairError CorsairGetLedLuidForKeyName(const CorsairDeviceId deviceId, char keyName, CorsairLedLuid* luid);
    CorsairError CorsairRequestControl(const CorsairDeviceId deviceId, CorsairAccessLevel accessLevel);
    CorsairError CorsairReleaseControl(const CorsairDeviceId deviceId);

    CorsairError CorsairSetLedColors(const CorsairDeviceId deviceId, int size, const CorsairLedColor* colors);
    CorsairError CorsairSetLedColorsBuffer(const CorsairDeviceId deviceId, int size, const CorsairLedColor* colors);
    CorsairError CorsairSetLedColorsFlushBufferAsync(CorsairAsyncCallback callback, void* context);
    // Returns submitted RGB, before noCUE applies global settings.
    CorsairError CorsairGetLedColors(const CorsairDeviceId deviceId, int size, CorsairLedColor* colors);

  private:
    struct Session;
    std::uint16_t port_;
    std::vector<ZoneLayout> layouts_;
    std::unique_ptr<Session> session_;
};
} // namespace nocue
