// SPDX-License-Identifier: GPL-3.0-or-later
#include "fake.hpp"
#include "../inspect.hpp"
#include <initializer_list>
#include <sstream>
#include <utility>

using Args = std::initializer_list<const char*>;
const Args inspect{"nocue-susi", "inspect", "AIMB-788", "--read-only"};
const Args inventory{"nocue-susi", "inventory", "AIMB-788", "--read-only"};
const Args diagnose{"nocue-susi", "diagnose", "AIMB-788", "--read-only"};
const Args compare_all{"nocue-susi", "inventory", "AIMB-788", "--read-only",
                       "--compare-rpm", "900", "720", "1210", "1800"};

std::string check(int code, Args args = inspect) {
    std::ostringstream output;
    const auto calls = board.calls;
    const auto closes = board.closes;
    const auto result = nocue::run(static_cast<int>(args.size()), args.begin(), output);
    if (result != code) std::cerr << output.str();
    CHECK(result == code);
    CHECK(board.closes - closes == (board.calls != calls && board.fail_at != calls + 1 ? 1 : 0));
    return output.str();
}

void arguments() {
    check(0, {"test", "--help"});
    check(2, {"test"});
    check(2, {"test", "boost", "AIMB-788", "--read-only"});
    check(2, {"test", "inspect", "AIMB-788"});
    check(2, {"test", "inspect", "AIMB-788", "--write"});
    check(2, {"test", "inspect", "AIMB-787", "--read-only"});
    check(2, {"test", "inventory", "AIMB-787", "--read-only"});
    check(2, {"test", "inventory", "AIMB-788", "--write"});
    check(2, {"test", "diagnose", "AIMB-788", "--write"});
    check(2, {"test", "diagnose", "AIMB-787", "--read-only"});
    check(2, {"test", "inspect", "AIMB-788", "--read-only", "--compare-rpm", "1", "2", "3"});
    for (const auto* bad : {"-1", "0", "1200x", "30001", "4294967296", ""}) {
        check(2, {"test", "inspect", "AIMB-788", "--read-only", "--compare-rpm", "1", "2", "3", bad});
    }
    CHECK(board.calls == 0);
}

void invalid_identity() {
    auto reject = [] {
        check(1);
        CHECK(board.caps == 0 && board.configs == 0);
        board = Fake{};
    };
    board.model = "AIMB-788X";
    reject();
    board.vendor = "Other";
    reject();
    board.bios = "  ";
    reject();
    board.model = std::string("AIMB-788\0x", 10);
    reject();
    board.bios = "BIOS\nline";
    reject();
    board.oversized = true;
    reject();
    board.unterminated = true;
    reject();
}

void settings() {
    board = Fake{};
    const auto result = check(0);
    CHECK(result.find("Automatic PWM limits (raw)  35 to 100") != std::string::npos);
    CHECK(result.find("System fan  1200 RPM") != std::string::npos);
    CHECK(result.find("35.05 C") != std::string::npos);
    CHECK(result.find("Low stop") != std::string::npos);
    CHECK(result.find("Physical header unverified") != std::string::npos);
    CHECK(board.configs == 2 && board.temperature_calls == 1);
    CHECK(board.fan_queries == 1 && board.labels == 0);
    const auto calls = board.calls;
    for (int fail = 1; fail <= calls; ++fail) {
        board = Fake{};
        board.fail_at = fail;
        CHECK(check(1).find("0xbad") != std::string::npos);
        CHECK(board.calls == (fail == 1 || fail == calls ? fail : fail + 1));
    }
    board = Fake{};
    board.ignored_change = true;
    board.flags = SUSI_FC_FLAG_SUPPORT_AUTO_PWM;
    CHECK(check(0).find("Low stop") == std::string::npos);
    board = Fake{};
    board.config.AutoControl.OpMode = SUSI_FAN_AUTO_CTRL_OPMODE_RPM;
    CHECK(check(0).find("Automatic RPM limits  700 to 1900") != std::string::npos);
    for (auto mode : {SUSI_FAN_CTRL_MODE_OFF, SUSI_FAN_CTRL_MODE_FULL, SUSI_FAN_CTRL_MODE_MANUAL}) {
        board = Fake{};
        board.modes &= ~static_cast<uint32_t>(SUSI_FC_FLAG_SUPPORT_AUTO_MODE);
        board.config.Mode = mode;
        CHECK(check(0).find("Automatic PWM support  no") != std::string::npos);
        CHECK(board.caps == 1 && board.temperature_calls == 0);
    }
    auto reject = [] {
        check(1);
        board = Fake{};
    };
    board = Fake{};
    board.flags = UINT32_MAX;
    reject();
    board.modes = 0;
    reject();
    board.modes = SUSI_FC_FLAG_SUPPORT_FULL_MODE;
    reject();
    board.config.Mode = UINT32_MAX;
    reject();
    board.flags = SUSI_FC_FLAG_SUPPORT_AUTO_RPM;
    reject();
    board.config.AutoControl.MaxPWM = 25;
    reject();
    board.config.AutoControl.LowLimit = 3500;
    reject();
    board.config.AutoControl.TmlSource = 0x12000;
    reject();
    board.support = 0;
    reject();
    board.temperature = UINT32_MAX;
    reject();
    board.fans.at(SUSI_ID_HWM_FAN_SYSTEM).rpm = 0;
    reject();
    board.fans.at(SUSI_ID_HWM_FAN_SYSTEM).rpm = 30001;
    reject();
    board.change = true;
    CHECK(check(1).find("changed during inspection") != std::string::npos);
}

void mapping() {
    auto compare = [](int code, const char* cpu, const char* sys1, const char* sys2, const char* sys3) {
        board = Fake{};
        return check(code, {"test", "inspect", "AIMB-788", "--read-only", "--compare-rpm", cpu, sys1, sys2, sys3});
    };
    const auto result = compare(0, "900", "720", "1210", "1800");
    CHECK(result.find("within 5% of SYSFAN2") != std::string::npos);
    CHECK(result.find("cannot identify") != std::string::npos);
    compare(1, "1200", "720", "1210", "1800");
    compare(1, "1190", "720", "1400", "1800");
    compare(1, "900", "720", "1400", "1800");
    compare(1, "900", "1200", "1210", "1800");
}

void fan_inventory() {
    board = Fake{};
    board.model = "AIMB-788X";
    check(1, inventory);
    CHECK(!board.fan_queries && !board.labels);
    board = Fake{};
    const auto output = check(0, inventory);
    CHECK(board.fan_queries == 10 && board.caps == 0 && board.configs == 0 && board.temperature_calls == 0);
    CHECK(output.find("Platform revision") == std::string::npos);
    CHECK(output.find("SUSI library (raw)  0xbeef") != std::string::npos);
    CHECK(output.find("SUSI driver (raw)  0x5555") != std::string::npos);
    CHECK(output.find("Controller firmware (raw)  0xabc") != std::string::npos);
    CHECK(output.find("OEM 6") != std::string::npos);
    CHECK(output.find("CPU 2") == std::string::npos);
    const auto calls = board.calls;
    for (int fail = 1; fail <= calls; ++fail) {
        board = Fake{};
        board.fail_at = fail;
        CHECK(check(1, inventory).find("0xbad") != std::string::npos);
        CHECK(board.calls == (fail == 1 || fail == calls ? fail : fail + 1));
    }
    board = Fake{};
    board.fans.clear();
    CHECK(check(1, inventory).find("No usable fan speeds") != std::string::npos);
    board = Fake{};
    board.fans.at(SUSI_ID_HWM_FAN_CPU).rpm = 0;
    check(1, inventory);
    board.fans.at(SUSI_ID_HWM_FAN_CPU).rpm = UINT32_MAX;
    check(1, inventory);
    board = Fake{};
#ifdef NOCUE_FAKE_NO_LABELS
    CHECK(output.find("Control label  unavailable") != std::string::npos);
    check(1, compare_all);
    CHECK(board.labels == 0);
#else
    CHECK(output.find("Control label  SYSFAN2") != std::string::npos);
    CHECK(output.find("Sensor label  CPUFAN1") != std::string::npos);
    CHECK(check(0, compare_all).find("cannot verify the wiring") != std::string::npos);
    CHECK(board.labels == 8);
    auto reject = [] {
        CHECK(check(1, compare_all).find("All four labels") == std::string::npos);
        board = Fake{};
    };
    board.fans.at(SUSI_ID_HWM_FAN_SYSTEM).control = "CPUFAN1";
    reject();
    board.fans.at(SUSI_ID_HWM_FAN_SYSTEM).sensor = "SYSFAN1";
    reject();
    board.fans.at(SUSI_ID_HWM_FAN_SYSTEM).sensor.clear();
    CHECK(check(0, inventory).find("Sensor label  unavailable") != std::string::npos);
    reject();
    board.fans.at(SUSI_ID_HWM_FAN_CPU).control = "CPUFAN1\n";
    CHECK(check(1, inventory).find("Invalid control label") != std::string::npos);
    board = Fake{};
    board.fans.at(SUSI_ID_HWM_FAN_OEM6).sensor = std::string("SYSFAN3\0x", 9);
    CHECK(check(1, inventory).find("Invalid sensor label") != std::string::npos);
    board = Fake{};
    board.fans.erase(SUSI_ID_HWM_FAN_OEM0);
    reject();
    board.fans[SUSI_ID_HWM_FAN_OEM2] = board.fans.at(SUSI_ID_HWM_FAN_SYSTEM);
    reject();
    board.fans.at(SUSI_ID_HWM_FAN_OEM0) = board.fans.at(SUSI_ID_HWM_FAN_SYSTEM);
    reject();
    std::swap(board.fans.at(SUSI_ID_HWM_FAN_CPU), board.fans.at(SUSI_ID_HWM_FAN_SYSTEM));
    reject();
    board.fans[SUSI_ID_HWM_FAN_CPU2] = board.fans.at(SUSI_ID_HWM_FAN_OEM0);
    board.fans.erase(SUSI_ID_HWM_FAN_OEM0);
    reject();
    check(1, {"test", "inventory", "AIMB-788", "--read-only", "--compare-rpm", "900", "1200", "1210", "1800"});
    board = Fake{};
    board.fans.at(SUSI_ID_HWM_FAN_CPU).rpm = 945;
    check(0, compare_all);
    board.fans.at(SUSI_ID_HWM_FAN_CPU).rpm = 946;
    reject();
#endif
}

void cross_check() {
    board = Fake{};
#ifdef NOCUE_FAKE_NO_LABELS
    CHECK(check(1, diagnose).find("No recognized sensor label") != std::string::npos);
    CHECK(board.configs == 0 && board.caps == 0);
#else
    const auto report = check(0, diagnose);
    CHECK(report.find("Logical system fan label  SYSFAN2") != std::string::npos);
    CHECK(report.find("No independent speeds supplied") != std::string::npos);
    CHECK(report.find("Possible fan stop") != std::string::npos);
    CHECK(report.find("Firmware recovery and physical header unverified") != std::string::npos);
    CHECK(board.fan_queries == 11 && board.configs == 2 && board.closes == 1);
    const auto calls = board.calls;
    for (int fail = 1; fail <= calls; ++fail) {
        board = Fake{};
        board.fail_at = fail;
        CHECK(check(1, diagnose).find("0xbad") != std::string::npos);
    }
    board = Fake{};
    board.fans.at(SUSI_ID_HWM_FAN_SYSTEM).sensor = "CPUFAN1";
    check(1, diagnose);
    CHECK(!board.configs);
    board = Fake{};
    board.fans.at(SUSI_ID_HWM_FAN_OEM6) = board.fans.at(SUSI_ID_HWM_FAN_SYSTEM);
    check(1, diagnose);
    CHECK(!board.configs);
    board = Fake{};
    board.fans[SUSI_ID_HWM_FAN_OEM1] = board.fans.at(SUSI_ID_HWM_FAN_SYSTEM);
    board.fans.erase(SUSI_ID_HWM_FAN_SYSTEM);
    check(1, diagnose);
    CHECK(!board.configs);
    board = Fake{};
    board.system_recheck = 1260;
    board.config.Mode = SUSI_FAN_CTRL_MODE_MANUAL;
    CHECK(check(0, diagnose).find("Automatic control is inactive") != std::string::npos);
    board = Fake{};
    board.system_recheck = 1261;
    CHECK(check(1, diagnose).find("disagrees with the inventory") != std::string::npos);
    board = Fake{};
    board.flags = SUSI_FC_FLAG_SUPPORT_AUTO_PWM;
    board.config.AutoControl.MinPWM = 0;
    CHECK(check(0, diagnose).find("Possible fan stop") != std::string::npos);
    board = Fake{};
    const Args independent{"test", "diagnose", "AIMB-788", "--read-only",
                           "--compare-rpm", "900", "720", "1210", "1800"};
    check(0, independent);
    board = Fake{};
    // 1,140 is just within the first speed's tolerance but outside SYSFAN2's.
    board.system_recheck = 1140;
    check(1, independent);
    // A unique match to a different system header on the second pass must also fail.
    board = Fake{};
    board.fans.at(SUSI_ID_HWM_FAN_OEM0).rpm = 1100;
    board.system_recheck = 1140;
    const Args shifted{"test", "diagnose", "AIMB-788", "--read-only",
                       "--compare-rpm", "900", "1100", "1250", "1800"};
    CHECK(check(1, shifted).find("disagrees with the inventory") != std::string::npos);
#endif
}

int main() {
    arguments();
    invalid_identity();
    settings();
    mapping();
    fan_inventory();
    cross_check();
    std::cout << "AIMB-788 inspector simulations passed.\n";
}
