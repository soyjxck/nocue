// SPDX-License-Identifier: GPL-3.0-or-later
// Wire contract: crates/app/src/integrations/openrgb.rs (noCUE, GPL-3.0-or-later).
#include "openrgb.hpp"
#include "nocue/lighting_types.hpp"

#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <winsock2.h>
#include <chrono>
#include <string_view>

namespace nocue::openrgb {
namespace {
using Clock = std::chrono::steady_clock;
constexpr unsigned protocol = 4;
constexpr unsigned maxControllers = 256;
constexpr unsigned maxLeds = 4096;
// A 4096-LED description can exceed the app's 64 KiB limit on *requests*.
constexpr unsigned maxReply = 128 * 1024;

void check(bool valid) {
    if (!valid) throw CE_IncompatibleProtocol;
}

struct Reader {
    std::string_view data;

    explicit Reader(const Bytes& bytes) : data(reinterpret_cast<const char*>(bytes.data()), bytes.size()) {}

    std::string_view take(std::size_t n) {
        check(n <= data.size());
        auto field = data.substr(0, n);
        data.remove_prefix(n);
        return field;
    }
    unsigned word() {
        auto bytes = take(2);
        return static_cast<unsigned char>(bytes[0]) | (unsigned(static_cast<unsigned char>(bytes[1])) << 8);
    }
    unsigned number() {
        const auto low = word();
        return low | (word() << 16);
    }
    std::string_view text() {
        auto value = take(word());
        check(!value.empty() && value.back() == '\0');
        value.remove_suffix(1);
        check(value.find('\0') == std::string_view::npos);
        return value;
    }
};

Controller decode(const Bytes& body, unsigned index) {
    Reader r(body);
    check(r.number() == body.size() && r.number() == 4); // strip
    const auto name = r.text();
    check(r.text() == "Corsair" && r.text() == "noCUE lighting zone");
    r.text(); // app version
    check(r.text() == "nocue-" + std::to_string(index) && r.text() == "noCUE");
    check(r.word() == 1 && r.number() == 0 && r.text() == "Direct");
    check(r.number() == 0 && (r.number() & (1u << 5)) != 0);
    r.take(9 * 4);                           // speed, brightness, colour ranges, current values and direction
    check(r.number() == 1 && r.word() == 0); // per-LED mode, no palette
    check(r.word() == 1 && r.text() == name && r.number() == 1); // one linear zone
    const auto count = r.number();
    check(count > 0 && count <= maxLeds && r.number() == count && r.number() == count);
    check(r.word() == 0 && r.word() == 0 && r.word() == count); // no matrix or segments
    for (unsigned i = 0; i < count; ++i) {
        r.text();
        check(r.number() == i);
    }
    check(r.word() == count && r.data.size() == count * 4);
    Controller controller{std::string(name), {}};
    controller.pixels.reserve(count);
    for (unsigned i = 0; i < count; ++i) {
        const auto rgb = r.number();
        controller.pixels.push_back({std::uint8_t(rgb), std::uint8_t(rgb >> 8), std::uint8_t(rgb >> 16)});
    }
    return controller;
}

void put(Bytes& bytes, unsigned value) {
    for (unsigned shift = 0; shift < 32; shift += 8)
        bytes.push_back(std::uint8_t(value >> shift));
}

void header(Bytes& bytes, unsigned index, unsigned op, unsigned size) {
    bytes.insert(bytes.end(), {'O', 'R', 'G', 'B'});
    put(bytes, index);
    put(bytes, op);
    put(bytes, size);
}

// The same absolute deadline applies even if a peer keeps sending single bytes.
void ready(SOCKET fd, bool writing, Clock::time_point deadline) {
    auto remaining = std::chrono::duration_cast<std::chrono::microseconds>(deadline - Clock::now()).count();
    if (remaining <= 0) throw CE_NotConnected;
    timeval timeout{static_cast<long>(remaining / 1000000), static_cast<long>(remaining % 1000000)};
    fd_set io{}, errors{};
    FD_SET(fd, &io);
    FD_SET(fd, &errors);
    const auto result = select(0, writing ? nullptr : &io, writing ? &io : nullptr, &errors, &timeout);
    if (result <= 0 || FD_ISSET(fd, &errors)) throw CE_NotConnected;
}
} // namespace

struct Bridge::Socket {
    SOCKET fd = INVALID_SOCKET;

    Socket() {
        WSADATA startup{};
        if (WSAStartup(MAKEWORD(2, 2), &startup) != 0) throw CE_NotConnected;
    }
    ~Socket() {
        if (fd != INVALID_SOCKET) closesocket(fd);
        WSACleanup();
    }

    void connectLocal(std::uint16_t port, Clock::time_point until) {
        fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
        u_long nonblocking = 1;
        if (fd == INVALID_SOCKET || ioctlsocket(fd, static_cast<long>(FIONBIO), &nonblocking) != 0)
            throw CE_NotConnected;
        sockaddr_in address{};
        address.sin_family = AF_INET;
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        address.sin_port = htons(port);
        if (::connect(fd, reinterpret_cast<sockaddr*>(&address), sizeof(address)) != 0) {
            if (WSAGetLastError() != WSAEWOULDBLOCK) throw CE_NotConnected;
            ready(fd, true, until);
            int error = 0, length = sizeof(error);
            if (getsockopt(fd, SOL_SOCKET, SO_ERROR, reinterpret_cast<char*>(&error), &length) != 0 || error != 0)
                throw CE_NotConnected;
        }
        const int on = 1;
        setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, reinterpret_cast<const char*>(&on), sizeof(on));
    }

    void write(const Bytes& bytes, Clock::time_point until) {
        std::size_t offset = 0;
        while (offset < bytes.size()) {
            ready(fd, true, until);
            const int n = ::send(fd, reinterpret_cast<const char*>(bytes.data() + offset),
                                 static_cast<int>(bytes.size() - offset), 0);
            if (n == SOCKET_ERROR && WSAGetLastError() == WSAEWOULDBLOCK) continue;
            if (n <= 0) throw CE_NotConnected;
            offset += static_cast<std::size_t>(n);
        }
    }

    Bytes read(unsigned size, Clock::time_point until) {
        Bytes bytes(size);
        unsigned offset = 0;
        while (offset < size) {
            ready(fd, false, until);
            const int n = recv(fd, reinterpret_cast<char*>(bytes.data() + offset), static_cast<int>(size - offset), 0);
            if (n == SOCKET_ERROR && WSAGetLastError() == WSAEWOULDBLOCK) continue;
            if (n <= 0) throw CE_NotConnected;
            offset += static_cast<unsigned>(n);
        }
        return bytes;
    }

    Bytes request(unsigned index, unsigned op, Clock::time_point until) {
        Bytes bytes;
        header(bytes, index, op, op == 0 ? 0 : 4);
        if (op != 0) put(bytes, protocol);
        write(bytes, until);
        const auto reply = read(16, until);
        Reader r(reply);
        check(r.take(4) == "ORGB" && r.number() == index && r.number() == op);
        const auto size = r.number();
        check(op == 1 ? size >= 4 && size <= maxReply : size == 4);
        return read(size, until);
    }
};

Bridge::Bridge() : socket_(std::make_unique<Socket>()) {
}
Bridge::~Bridge() = default;

std::vector<Controller> Bridge::discover(std::uint16_t port) {
    const auto until = Clock::now() + std::chrono::seconds(3);
    socket_->connectLocal(port, until);
    check(Reader(socket_->request(0, 40, until)).number() >= protocol);
    const auto count = Reader(socket_->request(0, 0, until)).number();
    check(count <= maxControllers);
    std::vector<Controller> devices;
    for (unsigned i = 0; i < count; ++i) {
        devices.push_back(decode(socket_->request(i, 1, until), i));
    }
    return devices;
}

void appendFrame(Bytes& batch, unsigned index, const Controller& controller) {
    const auto count = static_cast<unsigned>(controller.pixels.size());
    const auto size = 6 + count * 4;
    header(batch, index, 1050, size);
    put(batch, size);
    batch.push_back(std::uint8_t(count));
    batch.push_back(std::uint8_t(count >> 8));
    for (const auto& rgb : controller.pixels)
        batch.insert(batch.end(), {rgb.r, rgb.g, rgb.b, 0});
}

bool Bridge::send(const Bytes& batch) {
    try {
        socket_->write(batch, Clock::now() + std::chrono::milliseconds(500));
        return true;
    } catch (CorsairError) {
        // Stop the bridge's keepalives even if the game delays disconnecting.
        socket_.reset();
        return false;
    }
}
} // namespace nocue::openrgb
