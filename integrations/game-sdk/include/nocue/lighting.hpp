// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "lighting_types.hpp"
#include <cstdint>
#include <memory>

namespace nocue {
// One game-owned session. Call on a single lighting thread. Callbacks should
// signal the game and return without re-entering the adapter or throwing.
class Lighting final {
  public:
    explicit Lighting(std::uint16_t loopbackPort = 6743);
    ~Lighting();
    Lighting(const Lighting&) = delete;
    Lighting& operator=(const Lighting&) = delete;

    CorsairError CorsairConnect(CorsairSessionStateChangedHandler handler, void* context);
    CorsairError CorsairDisconnect();
    CorsairError CorsairGetDevices(const CorsairDeviceFilter* filter, int sizeMax, CorsairDeviceInfo* devices,
                                   int* size);
    CorsairError CorsairGetDeviceInfo(const CorsairDeviceId deviceId, CorsairDeviceInfo* info);
    CorsairError CorsairGetLedPositions(const CorsairDeviceId deviceId, int sizeMax, CorsairLedPosition* positions,
                                        int* size);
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
    std::unique_ptr<Session> session_;
};
} // namespace nocue
