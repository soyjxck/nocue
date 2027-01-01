// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

// A game can keep its existing public SDK types. No SDK functions are linked.
#ifdef NOCUE_USE_ICUE_TYPES
#include <iCUESDK.h>
#include <iCUESDKLedIdEnum.h>
#else
// Standalone source vocabulary for the lighting subset documented at
// https://corsairofficial.github.io/cue-sdk/ . No C ABI or exported symbols.
namespace nocue {
inline constexpr unsigned CORSAIR_DEVICE_COUNT_MAX = 64;
inline constexpr unsigned CORSAIR_DEVICE_LEDCOUNT_MAX = 512;
inline constexpr unsigned CORSAIR_STRING_SIZE_M = 128;
using CorsairDeviceId = char[CORSAIR_STRING_SIZE_M];
using CorsairLedLuid = unsigned;

enum CorsairError {
    CE_Success = 0,
    CE_NotConnected = 1,
    CE_NoControl = 2,
    CE_IncompatibleProtocol = 3,
    CE_InvalidArguments = 4,
    CE_InvalidOperation = 5,
    CE_DeviceNotFound = 6,
    CE_NotAllowed = 7
};
enum CorsairSessionState {
    CSS_Invalid = 0,
    CSS_Closed = 1,
    CSS_Connecting = 2,
    CSS_Timeout = 3,
    CSS_ConnectionRefused = 4,
    CSS_ConnectionLost = 5,
    CSS_Connected = 6
};
enum CorsairDeviceType : unsigned {
    CDT_Unknown = 0,
    CDT_Keyboard = 1,
    CDT_Mouse = 2,
    CDT_Mousemat = 4,
    CDT_Headset = 8,
    CDT_HeadsetStand = 16,
    CDT_FanLedController = 32,
    CDT_LedController = 64,
    CDT_MemoryModule = 128,
    CDT_Cooler = 256,
    CDT_Motherboard = 512,
    CDT_GraphicsCard = 1024,
    CDT_Touchbar = 2048,
    CDT_GameController = 4096,
    CDT_All = 0xffffffffu
};
enum CorsairLedGroup { CLG_DIY_Channel1 = 11 };
enum CorsairAccessLevel {
    CAL_Shared = 0,
    CAL_ExclusiveLightingControl = 1,
    CAL_ExclusiveKeyEventsListening = 2,
    CAL_ExclusiveLightingControlAndKeyEventsListening = 3
};

struct CorsairVersion {
    int major, minor, patch;
};
struct CorsairSessionDetails {
    CorsairVersion clientVersion, serverVersion, serverHostVersion;
};
struct CorsairSessionStateChanged {
    CorsairSessionState state;
    CorsairSessionDetails details;
};
struct CorsairDeviceFilter {
    int deviceTypeMask;
};
struct CorsairDeviceInfo {
    CorsairDeviceType type;
    CorsairDeviceId id;
    char serial[CORSAIR_STRING_SIZE_M], model[CORSAIR_STRING_SIZE_M];
    int ledCount, channelCount;
};
struct CorsairLedPosition {
    CorsairLedLuid id;
    double cx, cy;
};
struct CorsairLedColor {
    CorsairLedLuid id;
    unsigned char r, g, b, a;
};
using CorsairSessionStateChangedHandler = void (*)(void*, const CorsairSessionStateChanged*);
using CorsairAsyncCallback = void (*)(void*, CorsairError);
} // namespace nocue
#endif
