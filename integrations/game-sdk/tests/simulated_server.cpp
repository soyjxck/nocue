// SPDX-License-Identifier: GPL-3.0-or-later
#include "fake_bridge.hpp"
#include <iostream>
#include <thread>

using namespace fake;
using namespace nocue;
using namespace std::chrono_literals;

namespace {
using States = std::vector<CorsairSessionState>;
void record(void* context, const CorsairSessionStateChanged* event) {
    static_cast<States*>(context)->push_back(event->state);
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
