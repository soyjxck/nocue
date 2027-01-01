// SPDX-License-Identifier: GPL-3.0-or-later
#include "fake_bridge.hpp"
#include <nocue/compat.hpp>
#include <iostream>
#include <limits>
#include <thread>
#include <type_traits>

using namespace fake;
using namespace nocue;
using namespace std::chrono_literals;

namespace {
#ifdef NOCUE_USE_ICUE_TYPES
// Type checks only. The tests never load or call into the vendor SDK.
static_assert(std::is_same_v<decltype(&compat::CorsairConnect), decltype(&::CorsairConnect)>);
static_assert(std::is_same_v<decltype(&compat::CorsairDisconnect), decltype(&::CorsairDisconnect)>);
static_assert(std::is_same_v<decltype(&compat::CorsairGetSessionDetails), decltype(&::CorsairGetSessionDetails)>);
static_assert(std::is_same_v<decltype(&compat::CorsairGetDevices), decltype(&::CorsairGetDevices)>);
static_assert(std::is_same_v<decltype(&compat::CorsairGetDeviceInfo), decltype(&::CorsairGetDeviceInfo)>);
static_assert(std::is_same_v<decltype(&compat::CorsairGetLedPositions), decltype(&::CorsairGetLedPositions)>);
static_assert(std::is_same_v<decltype(&compat::CorsairGetLedLuidForKeyName), decltype(&::CorsairGetLedLuidForKeyName)>);
static_assert(std::is_same_v<decltype(&compat::CorsairRequestControl), decltype(&::CorsairRequestControl)>);
static_assert(std::is_same_v<decltype(&compat::CorsairReleaseControl), decltype(&::CorsairReleaseControl)>);
static_assert(std::is_same_v<decltype(&compat::CorsairSetLedColors), decltype(&::CorsairSetLedColors)>);
static_assert(std::is_same_v<decltype(&compat::CorsairSetLedColorsBuffer), decltype(&::CorsairSetLedColorsBuffer)>);
static_assert(std::is_same_v<decltype(&compat::CorsairSetLedColorsFlushBufferAsync),
                             decltype(&::CorsairSetLedColorsFlushBufferAsync)>);
static_assert(std::is_same_v<decltype(&compat::CorsairGetLedColors), decltype(&::CorsairGetLedColors)>);
#endif

using States = std::vector<CorsairSessionState>;
void record(void* context, const CorsairSessionStateChanged* event) {
    static_cast<States*>(context)->push_back(event->state);
}

void mappedGame() {
    static_assert(CLK_W == 30 && CLK_A == 42 && CLK_S == 43 && CLK_D == 44);
    using Write = CorsairError (*)(const char*, int, const CorsairLedColor*);
    static_assert(std::is_same_v<decltype(&compat::CorsairSetLedColors), Write>);
    const Write write = &compat::CorsairSetLedColors;
    CHECK(compat::CorsairDisconnect() == CE_NotConnected);
    States states;
    simulate(
        [](const Peer& peer) {
            peer.negotiate(3);
            peer.describe(0, description(0, 2));
            peer.describe(1, description(1, 7));
            peer.describe(2, description(2, 1));
            peer.frame(1, {1, 2, 3, 0,   0, 0, 0, 0,   0, 0, 0, 0,   0, 0, 0, 0,
                           0, 0, 0, 0,   9, 8, 7, 0,   9, 8, 7, 0});
            peer.frame(0, {0, 0, 0, 0,   11, 12, 13, 0});
            peer.frame(1, {1, 2, 3, 0,   0, 128, 0, 0, 0, 128, 0, 0, 55, 0, 0, 0,
                           55, 0, 0, 0,  9, 8, 7, 0,   9, 8, 7, 0});
            peer.eof();
        },
        [&](Lighting& game) {
            compat::Binding bind(game);
            CorsairSessionDetails details{};
            details.clientVersion.major = 7;
            CHECK(compat::CorsairGetSessionDetails(nullptr) == CE_InvalidArguments);
            CHECK(compat::CorsairGetSessionDetails(&details) == CE_Success && details.clientVersion.major == 0);
            const ZoneLayout keyboard{"Rig / Strip 1", CDT_Keyboard,
                                      {{CLK_W, 1, 0}, {CLK_A, 0, 1}, {CLK_S, 1, 1}, {CLK_D, 2, 1}}};
            CHECK(game.setLayouts({keyboard, {"Rig / Strip 0", CDT_Mouse}}) == CE_Success);
            CHECK(game.setLayouts({keyboard, keyboard}) == CE_InvalidArguments);
            CHECK(compat::CorsairConnect(record, &states) == CE_Success);
            CHECK(game.setLayouts({}) == CE_InvalidOperation);
            CHECK(game.zoneNames() == std::vector<std::string>({"Rig / Strip 0", "Rig / Strip 1", "Rig / Strip 2"}));
            {
                Lighting other(0);
                compat::Binding nested(other);
                CHECK(compat::CorsairDisconnect() == CE_NotConnected);
            }
            CHECK(std::async(std::launch::async, [] { return compat::CorsairDisconnect(); }).get() == CE_NotConnected);
            const CorsairDeviceFilter both{CDT_Keyboard | CDT_Mouse}, only{CDT_Keyboard}, rest{CDT_LedController};
            CorsairDeviceInfo pair[2]{}, info{};
            int n = -1;
            CHECK(compat::CorsairGetDevices(&both, 1, pair, &n) == CE_InvalidArguments && n == 0);
            CHECK(compat::CorsairGetDevices(&both, 2, pair, &n) == CE_Success && n == 2);
            CHECK(pair[0].type == CDT_Mouse && pair[0].ledCount == 2 && pair[0].channelCount == 0);
            CHECK(compat::CorsairGetDevices(&rest, 1, &info, &n) == CE_Success && n == 1 && info.ledCount == 1);
            CHECK(compat::CorsairGetDevices(&only, 1, &info, &n) == CE_Success && n == 1);
            CHECK(info.type == CDT_Keyboard && info.ledCount == 4 && info.channelCount == 0);
            CorsairLedPosition keys[4]{};
            CHECK(compat::CorsairGetLedPositions(pair[0].id, 4, keys, &n) == CE_Success && keys[1].id == 0x40002);
            CHECK(compat::CorsairGetLedPositions(info.id, 4, keys, &n) == CE_Success && n == 4);
            CHECK(keys[0].id == CLK_W && keys[3].id == CLK_D && keys[3].cx == 2 && keys[3].cy == 1);
            CorsairLedLuid key = 500;
            CHECK(compat::CorsairGetLedLuidForKeyName(info.id, 'W', nullptr) == CE_InvalidArguments);
            CHECK(compat::CorsairGetLedLuidForKeyName("lost", 'W', &key) == CE_DeviceNotFound && !key);
            CHECK(compat::CorsairGetLedLuidForKeyName(pair[0].id, 'W', &key) == CE_InvalidArguments);
            CHECK(compat::CorsairGetLedLuidForKeyName(info.id, 'w', &key) == CE_InvalidArguments);
            CHECK(compat::CorsairGetLedLuidForKeyName(info.id, 'Z', &key) == CE_InvalidArguments);
            CHECK(compat::CorsairGetLedLuidForKeyName(info.id, 'W', &key) == CE_Success && key == 30);
            const CorsairLedColor direct[] = {{key, 1, 2, 3, 255}, {CLK_D, 9, 8, 7, 255}, {CLK_Q, 2, 2, 2, 255}};
            CHECK(write(info.id, 3, direct) == CE_Success);
            const CorsairLedColor mouse{0x40002, 11, 12, 13, 255};
            CorsairLedColor changes[] = {{CLK_A, 0, 255, 0, 128}, {CLK_S, 55, 0, 0, 255}};
            CHECK(compat::CorsairSetLedColorsBuffer(pair[0].id, 1, &mouse) == CE_Success);
            CHECK(compat::CorsairSetLedColorsBuffer(info.id, 2, changes) == CE_Success);
            CHECK(compat::CorsairGetLedColors(info.id, 2, changes) == CE_Success && changes[0].g == 0);
            CHECK(compat::CorsairSetLedColorsFlushBufferAsync(nullptr, nullptr) == CE_Success);
            CHECK(compat::CorsairGetLedColors(info.id, 2, changes) == CE_Success && changes[0].g == 128);
            CHECK(changes[1].r == 55 && changes[1].a == 255);
            CHECK(compat::CorsairDisconnect() == CE_Success && game.zoneNames().empty());
        });
    CHECK(compat::CorsairConnect(record, &states) == CE_NotConnected);
}

void invalidLayouts() {
    Lighting game(0);
    const auto bad = std::numeric_limits<double>::infinity();
    for (const ZoneLayout& layout : std::vector<ZoneLayout>{
             {"", CDT_Mouse}, {"x", CDT_All}, {"x", CDT_Keyboard}, {"x", CDT_Mouse, {{CLK_W, 0, 0}}},
             {"x", CDT_Keyboard, {{0, 1, 2}}}, {"x", CDT_Keyboard, {{0xb0001, 1, 2}}},
             {"x", CDT_Keyboard, {{CLK_W, bad, 0}}}, {"x", CDT_Keyboard, {{CLK_W, 0, 0}, {CLK_W, 1, 1}}}})
        CHECK(game.setLayouts({layout}) == CE_InvalidArguments);
    for (int fault = 0; fault < 3; ++fault) {
        States states;
        simulate(
            [&](const Peer& peer) {
                peer.negotiate(fault == 2 ? 2 : 1);
                peer.describe(0, description(0, fault == 1 ? 1 : 2));
                if (fault == 2) peer.describe(1, description(1, 2, "noCUE", "Rig / Strip 0"));
                peer.eof();
            },
            [&](Lighting& client) {
                const auto zone = fault == 0 ? "missing" : "Rig / Strip 0";
                CHECK(client.setLayouts({{zone, CDT_Keyboard, {{CLK_W, 0, 0}, {CLK_A, 1, 1}}}}) == CE_Success);
                CHECK(client.CorsairConnect(record, &states) == (fault == 0 ? CE_DeviceNotFound : CE_InvalidArguments));
                CHECK(states.back() == CSS_ConnectionRefused);
            });
    }
}

void deviceGroups() {
    struct Group {
        CorsairDeviceType type;
        unsigned group;
    };
    const Group groups[] = {
        {CDT_Mouse, 4}, {CDT_Mousemat, 5}, {CDT_Headset, 6}, {CDT_HeadsetStand, 7},
        {CDT_MemoryModule, 8}, {CDT_Motherboard, 9}, {CDT_GraphicsCard, 10},
        {CDT_FanLedController, 11}, {CDT_Cooler, 11}, {CDT_LedController, 11},
        {CDT_Touchbar, 14}, {CDT_GameController, 15}};
    std::vector<ZoneLayout> layouts;
    for (const auto& group : groups)
        layouts.push_back({"Rig / Strip " + std::to_string(layouts.size()), group.type});
    layouts.push_back({"long keyboard", CDT_Keyboard, {{CLK_W, 0, 0}, {CLK_S, 0, 1}}});
    States states;
    simulate(
        [&](const Peer& peer) {
            const auto last = static_cast<unsigned>(layouts.size() - 1);
            peer.negotiate(last + 1);
            for (unsigned i = 0; i < last; ++i)
                peer.describe(i, description(i, 1));
            peer.describe(last, description(last, 4096, "noCUE", "long keyboard"));
            Bytes expected(4096 * 4, 0);
            for (unsigned i = 2048; i < 4096; ++i)
                expected[i * 4] = 255;
            peer.frame(last, expected);
            peer.eof();
        },
        [&](Lighting& client) {
            CHECK(client.setLayouts(layouts) == CE_Success);
            CHECK(client.CorsairConnect(record, &states) == CE_Success);
            int n = 0;
            CorsairDeviceInfo device{};
            for (const auto& group : groups) {
                const CorsairDeviceFilter only{static_cast<int>(group.type)};
                CHECK(client.CorsairGetDevices(&only, 1, &device, &n) == CE_Success && n == 1);
                CHECK(device.type == group.type && device.channelCount == (group.group == 11 ? 1 : 0));
                CorsairLedPosition position{};
                CHECK(client.CorsairGetLedPositions(device.id, 1, &position, &n) == CE_Success && n == 1);
                CHECK(position.id == (group.group << 16) + 1);
            }
            const CorsairDeviceFilter keyboard{CDT_Keyboard};
            CHECK(client.CorsairGetDevices(&keyboard, 1, &device, &n) == CE_Success && n == 1);
            CHECK(device.ledCount == 2);
            const CorsairLedColor red{CLK_S, 255, 0, 0, 255};
            CHECK(client.CorsairSetLedColors(device.id, 1, &red) == CE_Success);
            CHECK(client.CorsairDisconnect() == CE_Success);
            CHECK(client.setLayouts({}) == CE_Success);
        });
}

void checkFrames(const Peer& peer) {
    peer.negotiate(2);
    peer.describe(0, description(0, 3));
    peer.describe(1, description(1, 4096));
    peer.frame(0, {128, 64, 0, 0, 0, 0, 0, 0, 1, 2, 3, 0});
    peer.frame(0, {10, 20, 30, 0, 0, 0, 0, 0, 1, 2, 3, 0});
    peer.frame(0, {10, 20, 30, 0, 4, 5, 6, 0, 1, 2, 3, 0});
    Bytes strip(4096 * 4, 0);
    strip[0] = 33;
    strip[4095 * 4 + 2] = 77;
    peer.frame(1, strip);
    peer.frame(0, {10, 20, 30, 0, 7, 8, 9, 0, 1, 2, 3, 0});
    peer.frame(0, {10, 20, 30, 0, 90, 80, 70, 0, 1, 2, 3, 0});
    peer.eof();
}

struct Gate {
    std::promise<CorsairError> started;
    std::promise<void> release;
    std::promise<CorsairError> done;

    static void hold(void* context, CorsairError error) {
        auto& gate = *static_cast<Gate*>(context);
        gate.started.set_value(error);
        gate.release.get_future().wait_for(3s);
    }
    static void complete(void* context, CorsairError error) { static_cast<Gate*>(context)->done.set_value(error); }
};

void lighting() {
    States states;
    Gate gate;
    simulate(checkFrames, [&](Lighting& game) {
        CHECK(game.CorsairDisconnect() == CE_NotConnected);
        CHECK(game.CorsairConnect(nullptr, nullptr) == CE_InvalidArguments);
        CHECK(game.CorsairConnect(record, &states) == CE_Success);
        CHECK(game.CorsairConnect(record, &states) == CE_InvalidOperation);
        CHECK(states == States({CSS_Connecting, CSS_Connected}));

        const CorsairDeviceFilter all{static_cast<int>(CDT_All)}, keyboard{CDT_Keyboard};
        CorsairDeviceInfo devices[CORSAIR_DEVICE_COUNT_MAX]{};
        int n = -1;
        CHECK(game.CorsairGetDevices(&keyboard, 64, devices, &n) == CE_Success && n == 0);
        CHECK(game.CorsairGetDevices(nullptr, 64, devices, &n) == CE_InvalidArguments);
        CHECK(game.CorsairGetDevices(&all, 8, devices, &n) == CE_InvalidArguments && n == 0);
        CHECK(game.CorsairGetDevices(&all, 64, devices, &n) == CE_Success && n == 9);
        const auto& id = devices[0].id;
        CorsairDeviceInfo info{};
        CHECK(game.CorsairGetDeviceInfo(id, &info) == CE_Success);
        CHECK(info.type == CDT_LedController && info.channelCount == 1 && info.ledCount == 3);
        CHECK(std::string(info.model) == "Rig / Strip 0" && !info.serial[0]);
        CHECK(devices[8].ledCount == 512 && std::string(devices[8].model) == "[8] Rig / Strip 1");
        CHECK(game.CorsairGetDeviceInfo("missing", &info) == CE_DeviceNotFound);
        CHECK(game.CorsairRequestControl(nullptr, CAL_Shared) == CE_Success);
        CHECK(game.CorsairRequestControl(id, CAL_ExclusiveLightingControl) == CE_NotAllowed);
        CHECK(game.CorsairReleaseControl(nullptr) == CE_Success);

        CorsairLedPosition positions[3]{};
        CHECK(game.CorsairGetLedPositions(id, 2, positions, &n) == CE_InvalidArguments && n == 0);
        CHECK(game.CorsairGetLedPositions(id, 3, positions, &n) == CE_Success && n == 3);
        CHECK(positions[0].id == 0xb0001 && positions[2].id == 0xb0003 && positions[2].cx == 2);
        const CorsairLedColor first[] = {
            {0xb0001, 0, 0, 255, 255}, {0xb0003, 1, 2, 3, 255}, {0xb0001, 255, 128, 0, 128}, {1, 255, 255, 255, 255}};
        CHECK(game.CorsairSetLedColors(id, 1, nullptr) == CE_InvalidArguments);
        CHECK(game.CorsairSetLedColors(id, -1, first) == CE_InvalidArguments);
        CHECK(game.CorsairSetLedColors(id, 513, first) == CE_InvalidArguments);
        CHECK(game.CorsairSetLedColors(nullptr, 1, first) == CE_InvalidArguments);
        CHECK(game.CorsairSetLedColors(id, 1, first + 3) == CE_Success); // no matching ID, no packet
        CHECK(game.CorsairSetLedColors(id, 4, first) == CE_Success);

        CorsairLedColor middle{0xb0002, 4, 5, 6, 255};
        const CorsairLedColor direct{0xb0001, 10, 20, 30, 255};
        CHECK(game.CorsairSetLedColorsBuffer(id, 1, &middle) == CE_Success);
        CHECK(game.CorsairSetLedColors(id, 1, &direct) == CE_Success);
        CorsairLedColor read[] = {{0xb0002, 0, 0, 0, 0}, {0xb0002, 0, 0, 0, 0}};
        CHECK(game.CorsairGetLedColors(id, 2, read) == CE_InvalidArguments);
        CHECK(game.CorsairGetLedColors(id, 1, read) == CE_Success && read[0].r == 0);
        const CorsairLedColor head{0xb0001, 33, 0, 0, 255}, tail{0xb0200, 0, 0, 77, 255};
        CHECK(game.CorsairSetLedColorsBuffer(devices[1].id, 1, &head) == CE_Success);
        CHECK(game.CorsairSetLedColorsBuffer(devices[8].id, 1, &tail) == CE_Success);
        CHECK(game.CorsairSetLedColorsFlushBufferAsync(Gate::hold, &gate) == CE_Success);
        auto started = gate.started.get_future();
        CHECK(started.wait_for(2s) == std::future_status::ready && started.get() == CE_Success);
        CHECK(game.CorsairGetLedColors(id, 1, read) == CE_Success && read[0].r == 4 && read[0].a == 255);

        middle = {0xb0002, 7, 8, 9, 255};
        CHECK(game.CorsairSetLedColorsBuffer(id, 1, &middle) == CE_Success);
        CHECK(game.CorsairSetLedColorsFlushBufferAsync(Gate::complete, &gate) == CE_Success);
        middle = {0xb0002, 90, 80, 70, 255};
        CHECK(game.CorsairSetLedColorsBuffer(id, 1, &middle) == CE_Success);
        CHECK(game.CorsairSetLedColorsFlushBufferAsync(nullptr, nullptr) == CE_InvalidOperation);
        gate.release.set_value();
        auto done = gate.done.get_future();
        CHECK(done.wait_for(2s) == std::future_status::ready && done.get() == CE_Success);
        CHECK(game.CorsairSetLedColorsFlushBufferAsync(nullptr, nullptr) == CE_Success);
        CHECK(game.CorsairDisconnect() == CE_Success);
        CHECK(states.back() == CSS_Closed);
        CHECK(game.CorsairSetLedColors(id, 1, &direct) == CE_NotConnected);
    });
}

void reconnect() {
    States states;
    simulate(
        [](const Peer& peer) {
            peer.negotiate(1);
            peer.describe(0, description(0, 2));
            peer.eof();
        },
        [&](Lighting& game) {
            CHECK(game.CorsairConnect(record, &states) == CE_Success);
            CorsairDeviceInfo old{};
            CorsairDeviceFilter filter{CDT_LedController};
            int n = 0;
            CHECK(game.CorsairGetDevices(&filter, 1, &old, &n) == CE_Success && n == 1);
            const CorsairLedColor pending{0xb0001, 10, 0, 0, 255};
            CHECK(game.CorsairSetLedColorsBuffer(old.id, 1, &pending) == CE_Success);
            CHECK(game.CorsairDisconnect() == CE_Success);
            CHECK(game.CorsairConnect(record, &states) == CE_Success);
            CHECK(game.CorsairSetLedColors(old.id, 1, &pending) == CE_DeviceNotFound);
            CHECK(game.CorsairSetLedColorsFlushBufferAsync(nullptr, nullptr) == CE_Success);
            CHECK(game.CorsairDisconnect() == CE_Success);
        },
        2);
}

void disconnectDuringPlay() {
    States states;
    std::promise<void> dropped;
    simulate(
        [&](Peer& peer) {
            peer.negotiate(1);
            peer.describe(0, description(0, 1));
            peer.frame(0, {7, 9, 11, 0});
            peer.drop();
            dropped.set_value();
        },
        [&](Lighting& game) {
            CHECK(game.CorsairConnect(record, &states) == CE_Success);
            CorsairDeviceInfo device{};
            CorsairDeviceFilter filter{CDT_LedController};
            int n = 0;
            CHECK(game.CorsairGetDevices(&filter, 1, &device, &n) == CE_Success && n == 1);
            const CorsairLedColor color{0xb0001, 7, 9, 11, 255};
            CHECK(game.CorsairSetLedColors(device.id, 1, &color) == CE_Success);
            CHECK(dropped.get_future().wait_for(2s) == std::future_status::ready);
            // TCP can accept a write while a reset is still in transit.
            auto until = std::chrono::steady_clock::now() + 2s;
            while (game.CorsairSetLedColors(device.id, 1, &color) == CE_Success) {
                CHECK(std::chrono::steady_clock::now() < until);
                std::this_thread::sleep_for(1ms);
            }
            CHECK(game.CorsairSetLedColorsBuffer(device.id, 1, &color) == CE_NotConnected);
            CHECK(game.CorsairDisconnect() == CE_Success);
            CHECK(states == States({CSS_Connecting, CSS_Connected, CSS_ConnectionLost, CSS_Closed}));
        });
}

void noZones() {
    States states;
    simulate(
        [](const Peer& peer) {
            peer.negotiate(0);
            peer.eof();
        },
        [&](Lighting& game) {
            CHECK(game.CorsairConnect(record, &states) == CE_Success);
            CorsairDeviceInfo device{};
            const CorsairDeviceFilter filter{CDT_LedController};
            int n = -1;
            CHECK(game.CorsairGetDevices(&filter, 1, &device, &n) == CE_Success && n == 0);
            CHECK(game.CorsairDisconnect() == CE_Success);
        });
}

template <class Server> void reject(Server server, CorsairError expected = CE_IncompatibleProtocol) {
    States states;
    simulate(server, [&](Lighting& game) {
        CHECK(game.CorsairConnect(record, &states) == expected);
        CHECK(states == States({CSS_Connecting, CSS_ConnectionRefused}));
        CHECK(game.CorsairDisconnect() == CE_NotConnected);
    });
}

void invalidReplies() {
    for (int fault = 0; fault < 5; ++fault) {
        reject([&](const Peer& peer) {
            peer.expect(packet(0, 40, {4, 0, 0, 0}));
            auto reply = packet(0, 40, {4, 0, 0, 0});
            if (fault == 0) reply[0] = 'X';
            if (fault == 1) reply[4] = 2;
            if (fault == 2) reply[8] = 1;
            if (fault == 3) reply[15] = 0xff;
            if (fault == 4) reply[16] = 3;
            if (fault != 4) reply.resize(16);
            peer.write(reply);
            peer.eof();
        });
    }
    reject(
        [](const Peer& peer) {
            peer.expect(packet(0, 40, {4, 0, 0, 0}));
            peer.write({'O', 'R', 'G'});
        },
        CE_NotConnected);
    reject([](const Peer& peer) {
        peer.negotiate(257);
        peer.eof();
    });
    reject([](const Peer& peer) {
        peer.negotiate(9);
        for (unsigned i = 0; i < 9; ++i)
            peer.describe(i, description(i, 4096));
        peer.eof(); // over 64 virtual devices
    });
    for (auto count : {0u, 4097u}) {
        reject([&](const Peer& peer) {
            peer.negotiate(1);
            peer.describe(0, description(0, count));
            peer.eof();
        });
    }
    reject([](const Peer& peer) {
        peer.negotiate(1);
        peer.describe(0, description(0, 2, "another server"));
        peer.eof();
    });
    reject([](const Peer& peer) {
        peer.negotiate(1);
        auto body = description(0, 1);
        body[8] = body[9] = 0xff; // corrupt the length of the label
        peer.describe(0, body);
        peer.eof();
    });
    reject([](const Peer& peer) {
        peer.negotiate(1);
        auto body = description(0, 1);
        body[body.size() - 6] = 2; // final LED count disagrees with the zone
        peer.describe(0, body);
        peer.eof();
    });
}
} // namespace

int main() {
    WSADATA data{};
    if (WSAStartup(MAKEWORD(2, 2), &data) != 0) return 1;
    try {
        lighting();
        mappedGame();
        invalidLayouts();
        deviceGroups();
        reconnect();
        disconnectDuringPlay();
        noZones();
        invalidReplies();
        std::cout << "Simulated noCUE bridge tests passed.\n";
    } catch (const std::exception& error) {
        std::cerr << error.what() << '\n';
        WSACleanup();
        return 1;
    }
    WSACleanup();
}
