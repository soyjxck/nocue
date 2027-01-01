// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <winsock2.h>
#include <nocue/lighting.hpp>
#include <algorithm>
#include <chrono>
#include <future>
#include <stdexcept>
#include <string>
#include <vector>

#define CHECK(expr)                                                                                                    \
    do {                                                                                                               \
        if (!(expr))                                                                                                   \
            throw std::runtime_error(std::string("Failed at line ") + std::to_string(__LINE__) + " in " + __FILE__ +   \
                                     " (" #expr ")");                                                                  \
    } while (false)

namespace fake {
using Bytes = std::vector<unsigned char>;

inline void word(Bytes& bytes, unsigned n) {
    bytes.push_back(static_cast<unsigned char>(n));
    bytes.push_back(static_cast<unsigned char>(n >> 8));
}
inline void number(Bytes& bytes, unsigned n) {
    word(bytes, n);
    word(bytes, n >> 16);
}
inline void text(Bytes& bytes, const std::string& value) {
    word(bytes, static_cast<unsigned>(value.size() + 1));
    bytes.insert(bytes.end(), value.begin(), value.end());
    bytes.push_back(0);
}
inline Bytes packet(unsigned index, unsigned op, const Bytes& body) {
    Bytes bytes{'O', 'R', 'G', 'B'};
    for (auto n : {index, op, static_cast<unsigned>(body.size())})
        number(bytes, n);
    bytes.insert(bytes.end(), body.begin(), body.end());
    return bytes;
}

// Independent fixture following the v4 description in the desktop app.
inline Bytes description(unsigned index, unsigned count, std::string location = "noCUE", std::string label = {}) {
    if (label.empty()) label = "Rig / Strip " + std::to_string(index);
    Bytes body;
    number(body, 4);
    text(body, label);
    text(body, "Corsair");
    text(body, "noCUE lighting zone");
    text(body, "0.2.2");
    text(body, "nocue-" + std::to_string(index));
    text(body, location);
    word(body, 1);
    number(body, 0);
    text(body, "Direct");
    for (auto field : {0u, 32u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 1u})
        number(body, field);
    word(body, 0);
    word(body, 1);
    text(body, label);
    for (auto field : {1u, count, count, count})
        number(body, field);
    word(body, 0);
    word(body, 0);
    word(body, count);
    for (unsigned i = 0; i < count; ++i) {
        text(body, "LED " + std::to_string(i + 1));
        number(body, i);
    }
    word(body, count);
    body.insert(body.end(), count * 4, 0);
    Bytes sized;
    number(sized, static_cast<unsigned>(body.size() + 4));
    sized.insert(sized.end(), body.begin(), body.end());
    return sized;
}

struct Socket {
    SOCKET fd;
    explicit Socket(SOCKET handle) : fd(handle) { CHECK(fd != INVALID_SOCKET); }
    Socket(const Socket&) = delete;
    ~Socket() {
        if (fd != INVALID_SOCKET) closesocket(fd);
    }
};

struct Peer : Socket {
    explicit Peer(SOCKET listener) : Socket(accept(listener, nullptr, nullptr)) {
        const DWORD limit = 4000;
        for (int opt : {SO_RCVTIMEO, SO_SNDTIMEO})
            CHECK(setsockopt(fd, SOL_SOCKET, opt, reinterpret_cast<const char*>(&limit), sizeof(limit)) == 0);
        const int one = 1;
        CHECK(setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, reinterpret_cast<const char*>(&one), sizeof(one)) == 0);
    }

    void expect(const Bytes& expected) const {
        Bytes actual(expected.size());
        std::size_t pos = 0;
        while (pos < actual.size()) {
            auto n = recv(fd, reinterpret_cast<char*>(actual.data() + pos), static_cast<int>(actual.size() - pos), 0);
            CHECK(n > 0);
            pos += static_cast<unsigned>(n);
        }
        CHECK(actual == expected);
    }
    void write(const Bytes& bytes) const {
        std::size_t pos = 0;
        while (pos < bytes.size()) {
            // Split both the header and the controller payload across sends.
            const auto chunk = pos < 20 ? 3 : 4093;
            auto n = send(fd, reinterpret_cast<const char*>(bytes.data() + pos),
                          std::min(chunk, static_cast<int>(bytes.size() - pos)), 0);
            CHECK(n > 0);
            pos += static_cast<unsigned>(n);
        }
    }
    void negotiate(unsigned controllers) const {
        expect(packet(0, 40, {4, 0, 0, 0}));
        write(packet(0, 40, {4, 0, 0, 0}));
        expect(packet(0, 0, {}));
        Bytes count;
        number(count, controllers);
        write(packet(0, 0, count));
    }
    void describe(unsigned index, const Bytes& data) const {
        expect(packet(index, 1, {4, 0, 0, 0}));
        write(packet(index, 1, data));
    }
    void frame(unsigned index, const Bytes& rgba) const {
        Bytes payload;
        number(payload, static_cast<unsigned>(rgba.size() + 6));
        word(payload, static_cast<unsigned>(rgba.size() / 4));
        payload.insert(payload.end(), rgba.begin(), rgba.end());
        expect(packet(index, 1050, payload));
    }
    void drop() {
        const linger reset{1, 0};
        CHECK(setsockopt(fd, SOL_SOCKET, SO_LINGER, reinterpret_cast<const char*>(&reset), sizeof(reset)) == 0);
        CHECK(closesocket(fd) == 0);
        fd = INVALID_SOCKET;
    }
    void eof() const {
        char byte;
        CHECK(recv(fd, &byte, 1, 0) == 0);
    }
};

// An ephemeral IPv4 loopback port only. The production port is never used.
template <class Server, class Client> void simulate(Server server, Client client, int connections = 1) {
    Socket listener(socket(AF_INET, SOCK_STREAM, IPPROTO_TCP));
    const int exclusive = 1;
    CHECK(setsockopt(listener.fd, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, reinterpret_cast<const char*>(&exclusive),
                     sizeof(exclusive)) == 0);
    sockaddr_in address{};
    address.sin_family = AF_INET;
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    CHECK(bind(listener.fd, reinterpret_cast<const sockaddr*>(&address), sizeof(address)) == 0);
    CHECK(listen(listener.fd, 1) == 0);
    int size = sizeof(address);
    CHECK(getsockname(listener.fd, reinterpret_cast<sockaddr*>(&address), &size) == 0);
    const auto port = ntohs(address.sin_port);
    CHECK(port && port != 6743);
    auto serving = std::async(std::launch::async, [&] {
        for (int i = 0; i < connections; ++i) {
            timeval timeout{4, 0};
            fd_set readSet{};
            FD_SET(listener.fd, &readSet);
            CHECK(select(0, &readSet, nullptr, nullptr, &timeout) == 1);
            Peer peer(listener.fd);
            server(peer);
        }
    });
    {
        nocue::Lighting lighting(port);
        client(lighting);
    }
    serving.get();
}
} // namespace fake
