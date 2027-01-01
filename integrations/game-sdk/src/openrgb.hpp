// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace nocue::openrgb {
using Bytes = std::vector<std::uint8_t>;
struct Rgb {
    std::uint8_t r, g, b;
};
struct Controller {
    std::string label;
    std::vector<Rgb> pixels;
};

// One connection owns its controller numbering. Never reconnect underneath a game.
class Bridge final {
  public:
    Bridge();
    ~Bridge();
    std::vector<Controller> discover(std::uint16_t port);
    bool send(const Bytes& batch);

  private:
    struct Socket;
    std::unique_ptr<Socket> socket_;
};

void appendFrame(Bytes& batch, unsigned index, const Controller& controller);
} // namespace nocue::openrgb
