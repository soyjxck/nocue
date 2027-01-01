// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

// Include the board SDK's Susi4.h first. Only the offline tests supply their own names.
#include <array>
#include <charconv>
#include <cstdint>
#include <iomanip>
#include <ostream>
#include <string>
#include <string_view>

namespace nocue {
using std::uint32_t;
using std::string_view;
constexpr auto fan = SUSI_ID_HWM_FAN_SYSTEM;
constexpr uint32_t max_rpm = 30000;
constexpr uint32_t known_modes = SUSI_FC_FLAG_SUPPORT_OFF_MODE | SUSI_FC_FLAG_SUPPORT_FULL_MODE |
                                 SUSI_FC_FLAG_SUPPORT_MANUAL_MODE | SUSI_FC_FLAG_SUPPORT_AUTO_MODE;
constexpr uint32_t known_auto = SUSI_FC_FLAG_SUPPORT_AUTO_PWM | SUSI_FC_FLAG_SUPPORT_AUTO_RPM |
                                SUSI_FC_FLAG_SUPPORT_AUTO_LOW_STOP | SUSI_FC_FLAG_SUPPORT_AUTO_LOW_LIMIT |
                                SUSI_FC_FLAG_SUPPORT_AUTO_HIGH_LIMIT;
constexpr char usage[] =
    "nocue-susi (inspect|inventory|diagnose) AIMB-788 --read-only [--compare-rpm CPUFAN1 SYSFAN1 SYSFAN2 SYSFAN3]\n"
    "Inspect system fan settings, list fan sensors or cross-check both reports.\n"
    "Supply four independent RPM readings in header order. Fan writes are unavailable.\n";

inline bool success(std::ostream& out, string_view operation, uint32_t status) {
    if (status == SUSI_STATUS_SUCCESS) return true;
    out << "Could not " << operation << ". SUSI returned 0x" << std::hex << status << std::dec << ".\n";
    return false;
}

inline bool read_name(std::ostream& out, uint32_t id, std::string& name, bool optional = false) {
    std::array<char, 256> bytes;
    bytes.fill('\x7f');
    uint32_t size = static_cast<uint32_t>(bytes.size());
    const auto status = SusiBoardGetStringA(id, bytes.data(), &size);
    if (optional && status == SUSI_STATUS_UNSUPPORTED) {
        name.clear();
        return true;
    }
    if (!success(out, optional ? "read a fan label" : "read board identity", status)) return false;
    // The SDK counts the final NUL. Reject truncated, embedded-NUL and terminal control data.
    if (size < 2 || size > bytes.size() || bytes[size - 1] != '\0') return false;
    string_view value(bytes.data(), size - 1);
    for (char c : value) {
        if (c < ' ' || c > '~') return false;
    }
    while (!value.empty() && value.back() == ' ') value.remove_suffix(1);
    if (value.empty()) return false;
    name.assign(value);
    return true;
}

inline bool identify(std::ostream& out) {
    const auto read = [&](uint32_t id, string_view field) {
        std::string value;
        if (!read_name(out, id, value)) return false;
        out << field << "  " << value << '\n';
        if (id == SUSI_ID_BOARD_NAME_STR) return value == "AIMB-788";
        if (id == SUSI_ID_BOARD_MANUFACTURER_STR) {
            return value == "Advantech" || value == "ADVANTECH" || value == "Advantech Co., Ltd.";
        }
        return true;
    };
    return read(SUSI_ID_BOARD_MANUFACTURER_STR, "Manufacturer") &&
           read(SUSI_ID_BOARD_NAME_STR, "Board") && read(SUSI_ID_BOARD_BIOS_REVISION_STR, "BIOS");
}

constexpr std::array<string_view, 4> headers{"CPUFAN1", "SYSFAN1", "SYSFAN2", "SYSFAN3"};
using Readings = std::array<uint32_t, headers.size()>;

inline bool close_rpm(uint32_t rpm, uint32_t reference) {
    const auto difference = rpm > reference ? rpm - reference : reference - rpm;
    return difference <= reference / 20;
}

inline bool compare(std::ostream& out, uint32_t rpm, const Readings& readings) {
    unsigned matches = 0;
    bool cpu = false;
    for (std::size_t i = 0; i < readings.size(); ++i) {
        if (close_rpm(rpm, readings[i])) {
            out << "RPM within 5% of " << headers[i] << ".\n";
            ++matches;
            if (i == 0) cpu = true;
        }
    }
    if (matches != 1 || cpu) {
        out << "No unique system fan match. Check the four independent readings.\n";
        return false;
    }
    out << "One speed matches. This cannot identify the physical header.\n";
    return true;
}

struct BoardValue {
    uint32_t id;
    string_view name;
};

// Preserve the raw version words without guessing the package version.
constexpr std::array<BoardValue, 4> versions{{
    {SUSI_ID_BOARD_PLATFORM_REV_VAL, "Platform revision"},
    {SUSI_ID_BOARD_FIRMWARE_VERSION_VAL, "Controller firmware"},
    {SUSI_ID_BOARD_LIB_VERSION_VAL, "SUSI library"},
    {SUSI_ID_BOARD_DRIVER_VERSION_VAL, "SUSI driver"},
}};

// SUSI4 table 4 defines these speed IDs independently of Smart Fan support.
constexpr std::array<BoardValue, 10> channels{{
    {SUSI_ID_HWM_FAN_CPU, "CPU"}, {fan, "system"}, {SUSI_ID_HWM_FAN_CPU2, "CPU 2"},
    {SUSI_ID_HWM_FAN_OEM0, "OEM 0"}, {SUSI_ID_HWM_FAN_OEM1, "OEM 1"},
    {SUSI_ID_HWM_FAN_OEM2, "OEM 2"}, {SUSI_ID_HWM_FAN_OEM3, "OEM 3"},
    {SUSI_ID_HWM_FAN_OEM4, "OEM 4"}, {SUSI_ID_HWM_FAN_OEM5, "OEM 5"},
    {SUSI_ID_HWM_FAN_OEM6, "OEM 6"},
}};

// A label is a claim made by firmware. Compare the same logical fan across
// two reports without ever using that label to choose a new SDK selector.
struct SystemFan {
    uint32_t rpm = 0;
    std::size_t header = 0;
};

inline bool inventory(std::ostream& out, const Readings* readings, SystemFan* system = nullptr) {
    for (const auto& version : versions) {
        uint32_t value = 0;
        const auto status = SusiBoardGetValue(version.id, &value);
        if (status == SUSI_STATUS_UNSUPPORTED) continue;
        if (!success(out, "read version information", status)) return false;
        out << version.name << " (raw)  0x" << std::hex << value << std::dec << '\n';
    }
    out << "SUSI fan sensors. Physical headers unverified.\n";
    std::array<bool, headers.size()> seen{};
    unsigned count = 0;
    bool complete = true;
    for (const auto& channel : channels) {
        uint32_t rpm = 0;
        const auto status = SusiBoardGetValue(channel.id, &rpm);
        if (status == SUSI_STATUS_UNSUPPORTED) continue;
        out << channel.name << " (0x" << std::hex << channel.id << std::dec << ")  ";
        if (!success(out, "read a fan speed", status)) return false;
        if (!rpm || rpm > max_rpm) {
            out << "No usable speed. Check the fan and tachometer.\n";
            complete = false;
            continue;
        }
        ++count;
        out << rpm << " RPM\n";
        std::string sensor, control;
#ifdef SUSI_ID_MAPPING_GET_NAME_HWM
        if (!read_name(out, SUSI_ID_MAPPING_GET_NAME_HWM(channel.id), sensor, true)) {
            out << "Invalid sensor label. Discard the readings.\n";
            return false;
        }
#endif
#ifdef SUSI_ID_MAPPING_GET_NAME_HWM_FANCONTROL
        if (!read_name(out, SUSI_ID_MAPPING_GET_NAME_HWM_FANCONTROL(channel.id), control, true)) {
            out << "Invalid control label. Discard the readings.\n";
            return false;
        }
#endif
        out << "  Sensor label  " << (sensor.empty() ? "unavailable" : sensor) << '\n'
            << "  Control label  " << (control.empty() ? "unavailable" : control) << '\n';
        if (!readings && !system) continue;

        // Never let a label resolve overlapping speeds, a second logical CPU, or aliases.
        std::size_t match = headers.size();
        unsigned matches = 0;
        for (std::size_t i = 0; i < headers.size(); ++i) {
            if (readings ? close_rpm(rpm, (*readings)[i]) : sensor == headers[i]) {
                match = i;
                ++matches;
            }
        }
        if (matches != 1) {
            out << (readings ? "  No unique speed match. Check the independent readings.\n"
                             : "  No recognized sensor label. Check the board and SDK.\n");
            complete = false;
        } else if (seen[match] || channel.id == SUSI_ID_HWM_FAN_CPU2 ||
                   (channel.id == SUSI_ID_HWM_FAN_CPU) != (match == 0) ||
                   sensor != headers[match] || control != headers[match]) {
            out << "  Cannot confirm distinct labels for " << headers[match] << ".\n";
            complete = false;
        } else {
            seen[match] = true;
            if (system && channel.id == fan) *system = {rpm, match};
        }
    }
    if (!count) {
        out << "No usable fan speeds. Check the board and SDK.\n";
        return false;
    }
    if (readings || system) {
        if (!complete || count != headers.size() || (system && !system->rpm)) {
            out << "Could not match all four headers. Discard the comparison.\n";
            return false;
        }
        if (readings) out << "All four labels and speeds agree. This cannot verify the wiring.\n";
        else out << "Four distinct label pairs agree. No independent speeds supplied. Wiring unverified.\n";
        if (system) out << "Logical system fan label  " << headers[system->header] << '\n';
    }
    return complete;
}

inline string_view source_name(uint32_t id) {
    // Never forward an unchecked device value as a board API selector.
    switch (id) {
    case SUSI_ID_HWM_TEMP_CPU: return "CPU";
    case SUSI_ID_HWM_TEMP_CPU2: return "CPU 2";
    case SUSI_ID_HWM_TEMP_SYSTEM: return "system";
    case SUSI_ID_HWM_TEMP_CHIPSET: return "chipset";
    case SUSI_ID_HWM_TEMP_OEM0: return "OEM 0";
    case SUSI_ID_HWM_TEMP_OEM1: return "OEM 1";
    case SUSI_ID_HWM_TEMP_OEM2: return "OEM 2";
    case SUSI_ID_HWM_TEMP_OEM3: return "OEM 3";
    case SUSI_ID_HWM_TEMP_OEM4: return "OEM 4";
    case SUSI_ID_HWM_TEMP_OEM5: return "OEM 5";
    default: return {};
    }
}

inline bool automatic(std::ostream& out, const SusiFanControl& config, uint32_t flags) {
    const auto& curve = config.AutoControl;
    const bool pwm = curve.OpMode == SUSI_FAN_AUTO_CTRL_OPMODE_PWM;
    const bool rpm = curve.OpMode == SUSI_FAN_AUTO_CTRL_OPMODE_RPM;
    if ((!pwm && !rpm) || (pwm && !(flags & SUSI_FC_FLAG_SUPPORT_AUTO_PWM)) ||
        (rpm && !(flags & SUSI_FC_FLAG_SUPPORT_AUTO_RPM))) {
        out << "Unknown or unsupported automatic setting " << curve.OpMode << ".\n";
        return false;
    }
    const auto low = pwm ? curve.MinPWM : curve.MinRPM;
    const auto high = pwm ? curve.MaxPWM : curve.MaxRPM;
    out << (pwm ? "Automatic PWM limits (raw)" : "Automatic RPM limits") << "  " << low << " to " << high << '\n';
    if (flags & SUSI_FC_FLAG_SUPPORT_AUTO_LOW_STOP) {
        out << "Low stop (0.1 K)  " << curve.LowStopLimit << ". The fan may stop below this threshold.\n";
    }
    if (flags & SUSI_FC_FLAG_SUPPORT_AUTO_LOW_LIMIT) out << "Low limit (0.1 K)  " << curve.LowLimit << '\n';
    if (flags & SUSI_FC_FLAG_SUPPORT_AUTO_HIGH_LIMIT) out << "High limit (0.1 K)  " << curve.HighLimit << '\n';
    if (low > high || high == 0 || high > (pwm ? 100u : max_rpm) ||
        ((flags & SUSI_FC_FLAG_SUPPORT_AUTO_LOW_LIMIT) && (flags & SUSI_FC_FLAG_SUPPORT_AUTO_HIGH_LIMIT) &&
         curve.LowLimit >= curve.HighLimit) ||
        ((flags & SUSI_FC_FLAG_SUPPORT_AUTO_LOW_STOP) && (flags & SUSI_FC_FLAG_SUPPORT_AUTO_LOW_LIMIT) &&
         curve.LowStopLimit > curve.LowLimit)) {
        out << "Unexpected fan limits. Check the board's Smart Fan settings and units.\n";
        return false;
    }
    const auto name = source_name(curve.TmlSource);
    out << "Thermal source  " << name << " (0x" << std::hex << curve.TmlSource << std::dec << ")\n";
    if (name.empty()) {
        out << "Unknown temperature source. Skipping the temperature query.\n";
        return false;
    }
    uint32_t support = 0;
    if (!success(out, "check the temperature source", SusiFanControlGetCaps(fan, curve.TmlSource, &support))) {
        return false;
    }
    out << "Temperature source capability (raw)  " << support << '\n';
    if (support == 0 || support == UINT32_MAX) {
        out << "Could not confirm temperature source support.\n";
        return false;
    }
    uint32_t temperature = 0;
    if (!success(out, "read the temperature", SusiBoardGetValue(curve.TmlSource, &temperature))) return false;
    if (temperature < 2232 || temperature > 4232) {
        out << "Temperature reading outside the inspection range.\n";
        return false;
    }
    out << "Source temperature  " << std::fixed << std::setprecision(2) << (temperature / 10.0 - 273.15) << " C\n";
    return true;
}

inline bool same_config(const SusiFanControl& a, const SusiFanControl& b, uint32_t flags) {
    // SUSI ignores fields that do not apply to the active mode. Avoid comparing padding or unused fields.
    if (a.Mode != b.Mode) return false;
    if (a.Mode == SUSI_FAN_CTRL_MODE_MANUAL) return a.PWM == b.PWM;
    if (a.Mode != SUSI_FAN_CTRL_MODE_AUTO) return true;
    const auto& x = a.AutoControl;
    const auto& y = b.AutoControl;
    return x.OpMode == y.OpMode && x.TmlSource == y.TmlSource &&
           (!(flags & SUSI_FC_FLAG_SUPPORT_AUTO_LOW_STOP) || x.LowStopLimit == y.LowStopLimit) &&
           (!(flags & SUSI_FC_FLAG_SUPPORT_AUTO_LOW_LIMIT) || x.LowLimit == y.LowLimit) &&
           (!(flags & SUSI_FC_FLAG_SUPPORT_AUTO_HIGH_LIMIT) || x.HighLimit == y.HighLimit) &&
           (x.OpMode == SUSI_FAN_AUTO_CTRL_OPMODE_PWM ? x.MinPWM == y.MinPWM && x.MaxPWM == y.MaxPWM
                                                     : x.MinRPM == y.MinRPM && x.MaxRPM == y.MaxRPM);
}

inline bool inspect(std::ostream& out, const Readings* readings, const SystemFan* system = nullptr) {
    out << "SUSI system fan ID  0x" << std::hex << fan << std::dec << ". Physical header unverified.\n";
    uint32_t modes = 0, flags = 0;
    if (!success(out, "read fan capabilities", SusiFanControlGetCaps(fan, SUSI_ID_FC_CONTROL_SUPPORT_FLAGS, &modes))) {
        return false;
    }
    out << "Control flags  0x" << std::hex << modes << std::dec << '\n';
    if (!modes || (modes & ~known_modes)) {
        out << "Unknown fan control capabilities.\n";
        return false;
    }
    if (modes & SUSI_FC_FLAG_SUPPORT_AUTO_MODE) {
        if (!success(out, "read automatic capabilities", SusiFanControlGetCaps(fan, SUSI_ID_FC_AUTO_SUPPORT_FLAGS, &flags))) {
            return false;
        }
        out << "Automatic flags  0x" << std::hex << flags << std::dec << '\n';
        if (flags & ~known_auto) {
            out << "Unknown automatic capabilities.\n";
            return false;
        }
    }
    out << "Automatic PWM support  " << ((flags & SUSI_FC_FLAG_SUPPORT_AUTO_PWM) ? "yes" : "no") << '\n';
    SusiFanControl config{};
    if (!success(out, "read Smart Fan settings", SusiFanControlGetConfig(fan, &config))) return false;
    uint32_t rpm = 0;
    if (!success(out, "read the system fan speed", SusiBoardGetValue(fan, &rpm))) return false;
    out << "System fan  " << rpm << " RPM\n";
    uint32_t required = 0;
    switch (config.Mode) {
    case SUSI_FAN_CTRL_MODE_AUTO: required = SUSI_FC_FLAG_SUPPORT_AUTO_MODE; break;
    case SUSI_FAN_CTRL_MODE_MANUAL: required = SUSI_FC_FLAG_SUPPORT_MANUAL_MODE; break;
    case SUSI_FAN_CTRL_MODE_FULL: required = SUSI_FC_FLAG_SUPPORT_FULL_MODE; break;
    case SUSI_FAN_CTRL_MODE_OFF: required = SUSI_FC_FLAG_SUPPORT_OFF_MODE; break;
    }
    if (!(modes & required)) {
        out << "Unknown or unsupported fan mode " << config.Mode << ".\n";
        return false;
    }
    if (config.Mode == SUSI_FAN_CTRL_MODE_AUTO) {
        if (!automatic(out, config, flags)) return false;
    } else if (config.Mode == SUSI_FAN_CTRL_MODE_MANUAL) {
        out << "Manual PWM setting  " << config.PWM << "%\n";
        if (config.PWM > 100) return false;
    } else {
        out << (config.Mode == SUSI_FAN_CTRL_MODE_OFF ? "Fan mode  off\n" : "Fan mode  full speed\n");
    }
    SusiFanControl confirm{};
    if (!success(out, "recheck Smart Fan settings", SusiFanControlGetConfig(fan, &confirm))) return false;
    if (!same_config(config, confirm, flags)) {
        out << "Smart Fan settings changed during inspection. Discard the readings.\n";
        return false;
    }
    if (rpm == 0 || rpm > max_rpm) {
        out << "No usable system fan speed. Check the fan and tachometer.\n";
        return false;
    }
    if (readings && !compare(out, rpm, *readings)) return false;
    if (system) {
        if (!close_rpm(rpm, system->rpm) || (readings && !close_rpm(rpm, (*readings)[system->header]))) {
            out << "System fan speed disagrees with the inventory. Repeat at steady speed.\n";
            return false;
        }
        out << "System fan speed stayed within 5% of the inventory.\n";
        if (config.Mode != SUSI_FAN_CTRL_MODE_AUTO) {
            out << "Automatic control is inactive. Check the firmware cooling policy.\n";
        } else {
            const auto& curve = config.AutoControl;
            const auto minimum = curve.OpMode == SUSI_FAN_AUTO_CTRL_OPMODE_PWM ? curve.MinPWM : curve.MinRPM;
            if (!minimum || (flags & SUSI_FC_FLAG_SUPPORT_AUTO_LOW_STOP)) {
                out << "Possible fan stop. Check the minimum and low stop settings in firmware.\n";
            }
        }
        out << "Firmware recovery and physical header unverified. Keep essential cooling independent.\n";
    }
    return true;
}

inline int run(int argc, const char* const* argv, std::ostream& out) {
    if (argc == 2 && string_view(argv[1]) == "--help") {
        out << usage;
        return 0;
    }
    if ((argc != 4 && argc != 9) || (string_view(argv[1]) != "inspect" && string_view(argv[1]) != "inventory" &&
                                    string_view(argv[1]) != "diagnose") ||
        string_view(argv[2]) != "AIMB-788" ||
        string_view(argv[3]) != "--read-only" || (argc == 9 && string_view(argv[4]) != "--compare-rpm")) {
        out << usage;
        return 2;
    }
    Readings readings{};
    if (argc == 9) {
        for (std::size_t i = 0; i < readings.size(); ++i) {
            const string_view s(argv[5 + i]);
            const auto end = s.data() + s.size();
            const auto result = std::from_chars(s.data(), end, readings[i]);
            if (result.ec != std::errc{} || result.ptr != end || !readings[i] || readings[i] > max_rpm) {
                out << "Use four whole RPM values from 1 to 30000.\n";
                return 2;
            }
        }
    }
    out << "Read only. Fan writes are unavailable.\n";
    if (!success(out, "initialize SUSI", SusiLibInitialize())) return 1;
    bool complete = false;
    if (identify(out)) {
        const auto* comparison = argc == 9 ? &readings : nullptr;
        if (string_view(argv[1]) == "diagnose") {
            SystemFan system;
            complete = inventory(out, comparison, &system) && inspect(out, comparison, &system);
        } else {
            complete = string_view(argv[1]) == "inventory" ? inventory(out, comparison) : inspect(out, comparison);
        }
    } else {
        out << "Could not verify the Advantech AIMB-788 and BIOS identity. Skipping fan queries.\n";
    }
    const bool closed = success(out, "close SUSI", SusiLibUninitialize());
    return complete && closed ? 0 : 1;
}
} // namespace nocue
