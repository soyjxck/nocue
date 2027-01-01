// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <map>
#include <string>

#define CHECK(condition) do { if (!(condition)) { \
    std::cerr << __FILE__ << '(' << __LINE__ << ") failed " #condition "\n"; std::exit(1); \
} } while (false)

// Synthetic selectors and deliberately different field order. No SDK header, ABI, DLL or setters.
enum : uint32_t {
    SUSI_STATUS_SUCCESS = 42, SUSI_STATUS_UNSUPPORTED,
    SUSI_ID_BOARD_NAME_STR, SUSI_ID_BOARD_MANUFACTURER_STR, SUSI_ID_BOARD_BIOS_REVISION_STR,
    SUSI_ID_BOARD_PLATFORM_REV_VAL, SUSI_ID_BOARD_FIRMWARE_VERSION_VAL,
    SUSI_ID_BOARD_LIB_VERSION_VAL, SUSI_ID_BOARD_DRIVER_VERSION_VAL,
    SUSI_ID_HWM_FAN_CPU, SUSI_ID_HWM_FAN_CPU2, SUSI_ID_HWM_FAN_OEM0, SUSI_ID_HWM_FAN_OEM1, SUSI_ID_HWM_FAN_OEM2,
    SUSI_ID_HWM_FAN_OEM3, SUSI_ID_HWM_FAN_OEM4, SUSI_ID_HWM_FAN_OEM5, SUSI_ID_HWM_FAN_OEM6,
    SUSI_ID_HWM_FAN_SYSTEM, SUSI_ID_FC_CONTROL_SUPPORT_FLAGS, SUSI_ID_FC_AUTO_SUPPORT_FLAGS,
    SUSI_ID_HWM_TEMP_SYSTEM, SUSI_ID_HWM_TEMP_CHIPSET, SUSI_ID_HWM_TEMP_CPU, SUSI_ID_HWM_TEMP_CPU2,
    SUSI_ID_HWM_TEMP_OEM0, SUSI_ID_HWM_TEMP_OEM1, SUSI_ID_HWM_TEMP_OEM2,
    SUSI_ID_HWM_TEMP_OEM3, SUSI_ID_HWM_TEMP_OEM4, SUSI_ID_HWM_TEMP_OEM5,
    SUSI_FAN_AUTO_CTRL_OPMODE_PWM, SUSI_FAN_AUTO_CTRL_OPMODE_RPM,
    SUSI_FAN_CTRL_MODE_FULL, SUSI_FAN_CTRL_MODE_MANUAL, SUSI_FAN_CTRL_MODE_OFF, SUSI_FAN_CTRL_MODE_AUTO,
    SUSI_FC_FLAG_SUPPORT_AUTO_MODE = 1, SUSI_FC_FLAG_SUPPORT_MANUAL_MODE = 2,
    SUSI_FC_FLAG_SUPPORT_OFF_MODE = 4, SUSI_FC_FLAG_SUPPORT_FULL_MODE = 8,
    SUSI_FC_FLAG_SUPPORT_AUTO_PWM = 1, SUSI_FC_FLAG_SUPPORT_AUTO_RPM = 2,
    SUSI_FC_FLAG_SUPPORT_AUTO_LOW_LIMIT = 4, SUSI_FC_FLAG_SUPPORT_AUTO_HIGH_LIMIT = 8,
    SUSI_FC_FLAG_SUPPORT_AUTO_LOW_STOP = 16
};

struct SusiFanControl {
    struct {
        uint32_t MinPWM = 35, MaxPWM = 100, MinRPM = 700, MaxRPM = 1900;
        uint32_t LowLimit = 3100, HighLimit = 3400, LowStopLimit = 2900;
        uint32_t TmlSource = SUSI_ID_HWM_TEMP_SYSTEM, OpMode = SUSI_FAN_AUTO_CTRL_OPMODE_PWM;
    } AutoControl;
    uint32_t PWM = 45, Mode = SUSI_FAN_CTRL_MODE_AUTO;
};

#ifndef NOCUE_FAKE_NO_LABELS
#define SUSI_ID_MAPPING_GET_NAME_HWM(id) ((id) + 1000u)
#define SUSI_ID_MAPPING_GET_NAME_HWM_FANCONTROL(id) ((id) + 2000u)
#endif

struct FakeFan {
    uint32_t rpm;
    std::string sensor, control;
};

struct Fake {
    std::string vendor = "Advantech", model = "AIMB-788", bios = "Example BIOS";
    bool oversized = false, unterminated = false;
    uint32_t modes = 15, flags = 31, support = 1, temperature = 3082;
    std::map<uint32_t, FakeFan> fans{
        {SUSI_ID_HWM_FAN_CPU, {900, "CPUFAN1", "CPUFAN1"}},
        {SUSI_ID_HWM_FAN_SYSTEM, {1200, "SYSFAN2", "SYSFAN2"}},
        {SUSI_ID_HWM_FAN_OEM0, {720, "SYSFAN1", "SYSFAN1"}},
        {SUSI_ID_HWM_FAN_OEM6, {1800, "SYSFAN3", "SYSFAN3"}},
    };
    int fan_queries = 0, labels = 0;
    uint32_t system_recheck = 0;
    int calls = 0, fail_at = 0, closes = 0, configs = 0, temperature_calls = 0, caps = 0;
    SusiFanControl config;
    bool change = false, ignored_change = false;
    uint32_t status() { return ++calls == fail_at ? 0xbadu : SUSI_STATUS_SUCCESS; }
};

inline Fake board;
inline uint32_t SusiLibInitialize() { return board.status(); }
inline uint32_t SusiLibUninitialize() { ++board.closes; return board.status(); }

inline uint32_t SusiBoardGetStringA(uint32_t id, char* data, uint32_t* size) {
    const auto status = board.status();
    if (status != SUSI_STATUS_SUCCESS) return status;
    std::string text;
    if (id == SUSI_ID_BOARD_MANUFACTURER_STR) text = board.vendor;
    else if (id == SUSI_ID_BOARD_NAME_STR) text = board.model;
    else if (id == SUSI_ID_BOARD_BIOS_REVISION_STR) text = board.bios;
    else {
        ++board.labels;
        CHECK(id >= 1000);
        const auto it = board.fans.find(id % 1000);
        CHECK(it != board.fans.end() && id < 3000);
        text = id >= 2000 ? it->second.control : it->second.sensor;
        if (text.empty()) return SUSI_STATUS_UNSUPPORTED;
    }
    CHECK(text.size() < *size);
    std::memcpy(data, text.c_str(), text.size() + 1);
    if (board.unterminated) data[text.size()] = '!';
    *size = board.oversized ? UINT32_MAX : static_cast<uint32_t>(text.size() + 1);
    return status;
}

inline uint32_t SusiFanControlGetCaps(uint32_t id, uint32_t item, uint32_t* result) {
    CHECK(id == SUSI_ID_HWM_FAN_SYSTEM);
    ++board.caps;
    if (item == SUSI_ID_FC_CONTROL_SUPPORT_FLAGS) *result = board.modes;
    else if (item == SUSI_ID_FC_AUTO_SUPPORT_FLAGS) *result = board.flags;
    else {
        CHECK(item == SUSI_ID_HWM_TEMP_SYSTEM);
        *result = board.support;
    }
    return board.status();
}

inline uint32_t SusiFanControlGetConfig(uint32_t id, SusiFanControl* result) {
    CHECK(id == SUSI_ID_HWM_FAN_SYSTEM);
    *result = board.config;
    if (++board.configs == 2) {
        if (board.change) result->AutoControl.MinPWM = 55;
        if (board.ignored_change) result->PWM = 60;
    }
    return board.status();
}

inline uint32_t SusiBoardGetValue(uint32_t id, uint32_t* result) {
    const auto status = board.status();
    if (status != SUSI_STATUS_SUCCESS) return status;
    if (id == SUSI_ID_BOARD_PLATFORM_REV_VAL) return SUSI_STATUS_UNSUPPORTED;
    if (id == SUSI_ID_BOARD_LIB_VERSION_VAL) *result = 0xbeef;
    else if (id == SUSI_ID_BOARD_DRIVER_VERSION_VAL) *result = 0x5555;
    else if (id == SUSI_ID_BOARD_FIRMWARE_VERSION_VAL) *result = 0xabc;
    else if (id == SUSI_ID_HWM_TEMP_SYSTEM) {
        ++board.temperature_calls;
        *result = board.temperature;
    } else {
        CHECK(id >= SUSI_ID_HWM_FAN_CPU && id <= SUSI_ID_HWM_FAN_SYSTEM);
        ++board.fan_queries;
        const auto it = board.fans.find(id);
        if (it == board.fans.end()) return SUSI_STATUS_UNSUPPORTED;
        *result = id == SUSI_ID_HWM_FAN_SYSTEM && board.fan_queries > 10 && board.system_recheck
                      ? board.system_recheck : it->second.rpm;
    }
    return status;
}
