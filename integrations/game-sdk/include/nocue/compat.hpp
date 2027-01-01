// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "lighting.hpp"

// For a game's existing lighting module or function pointer table. No
// exported symbols, preprocessor redirection or SDK library dependencies.
namespace nocue::compat {
namespace detail {
inline thread_local Lighting* current = nullptr;

template <auto Method> struct Entry;
template <typename... Args, CorsairError (Lighting::*Method)(Args...)> struct Entry<Method> {
    static CorsairError call(Args... args) {
        return current ? (current->*Method)(args...) : CE_NotConnected;
    }
};
} // namespace detail

// A stack binding on the calling thread. The caller owns the Lighting object
// and remains responsible for connecting and disconnecting it.
class Binding final {
  public:
    explicit Binding(Lighting& client) : previous_(detail::current) { detail::current = &client; }
    ~Binding() { detail::current = previous_; }
    Binding(const Binding&) = delete;
    Binding& operator=(const Binding&) = delete;

  private:
    Lighting* previous_;
};

inline constexpr auto& CorsairConnect = detail::Entry<&Lighting::CorsairConnect>::call;
inline constexpr auto& CorsairDisconnect = detail::Entry<&Lighting::CorsairDisconnect>::call;
inline constexpr auto& CorsairGetSessionDetails = detail::Entry<&Lighting::CorsairGetSessionDetails>::call;
inline constexpr auto& CorsairGetDevices = detail::Entry<&Lighting::CorsairGetDevices>::call;
inline constexpr auto& CorsairGetDeviceInfo = detail::Entry<&Lighting::CorsairGetDeviceInfo>::call;
inline constexpr auto& CorsairGetLedPositions = detail::Entry<&Lighting::CorsairGetLedPositions>::call;
inline constexpr auto& CorsairGetLedLuidForKeyName = detail::Entry<&Lighting::CorsairGetLedLuidForKeyName>::call;
inline constexpr auto& CorsairRequestControl = detail::Entry<&Lighting::CorsairRequestControl>::call;
inline constexpr auto& CorsairReleaseControl = detail::Entry<&Lighting::CorsairReleaseControl>::call;
inline constexpr auto& CorsairSetLedColors = detail::Entry<&Lighting::CorsairSetLedColors>::call;
inline constexpr auto& CorsairSetLedColorsBuffer = detail::Entry<&Lighting::CorsairSetLedColorsBuffer>::call;
inline constexpr auto& CorsairSetLedColorsFlushBufferAsync =
    detail::Entry<&Lighting::CorsairSetLedColorsFlushBufferAsync>::call;
inline constexpr auto& CorsairGetLedColors = detail::Entry<&Lighting::CorsairGetLedColors>::call;
} // namespace nocue::compat
