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
enum CorsairLedGroup {
    CLG_Keyboard = 0,
    CLG_Mouse = 4,
    CLG_Mousemat = 5,
    CLG_Headset = 6,
    CLG_HeadsetStand = 7,
    CLG_MemoryModule = 8,
    CLG_Motherboard = 9,
    CLG_GraphicsCard = 10,
    CLG_DIY_Channel1 = 11,
    CLG_Touchbar = 14,
    CLG_GameController = 15
};
// Common physical key identifiers from the public SDK. Games with the full
// header can also provide other keyboard IDs in a ZoneLayout.
enum CorsairLedId_Keyboard {
    CLK_Invalid = 0, CLK_Escape = 1,
    CLK_F1 = 2, CLK_F2, CLK_F3, CLK_F4, CLK_F5, CLK_F6, CLK_F7, CLK_F8, CLK_F9, CLK_F10, CLK_F11, CLK_F12,
    CLK_1 = 15, CLK_2, CLK_3, CLK_4, CLK_5, CLK_6, CLK_7, CLK_8, CLK_9, CLK_0,
    CLK_Backspace = 27, CLK_Tab,
    CLK_Q = 29, CLK_W, CLK_E, CLK_R, CLK_T, CLK_Y, CLK_U, CLK_I, CLK_O, CLK_P,
    CLK_CapsLock = 41, CLK_A, CLK_S, CLK_D, CLK_F, CLK_G, CLK_H, CLK_J, CLK_K, CLK_L,
    CLK_Enter = 54, CLK_LeftShift,
    CLK_Z = 57, CLK_X, CLK_C, CLK_V, CLK_B, CLK_N, CLK_M,
    CLK_RightShift = 67, CLK_LeftCtrl, CLK_LeftGui, CLK_LeftAlt, CLK_Space, CLK_RightAlt,
    CLK_RightGui, CLK_Application, CLK_RightCtrl,
    CLK_UpArrow = 93, CLK_LeftArrow, CLK_DownArrow, CLK_RightArrow,
    CLK_Fn = 129
};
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
