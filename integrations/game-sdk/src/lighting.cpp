// SPDX-License-Identifier: GPL-3.0-or-later
#include "nocue/lighting.hpp"
#include "openrgb.hpp"

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <condition_variable>
#include <cstring>
#include <mutex>
#include <optional>
#include <system_error>
#include <thread>
#include <unordered_set>

namespace nocue {
namespace {
using openrgb::Rgb;
constexpr unsigned ledsPerDevice = CORSAIR_DEVICE_LEDCOUNT_MAX;
std::atomic<std::uint64_t> nextSession{1};

std::optional<CorsairLedGroup> ledGroup(CorsairDeviceType type) {
    switch (type) {
    case CDT_Keyboard: return CLG_Keyboard;
    case CDT_Mouse: return CLG_Mouse;
    case CDT_Mousemat: return CLG_Mousemat;
    case CDT_Headset: return CLG_Headset;
    case CDT_HeadsetStand: return CLG_HeadsetStand;
    case CDT_MemoryModule: return CLG_MemoryModule;
    case CDT_Motherboard: return CLG_Motherboard;
    case CDT_GraphicsCard: return CLG_GraphicsCard;
    case CDT_Touchbar: return CLG_Touchbar;
    case CDT_GameController: return CLG_GameController;
    case CDT_LedController:
    case CDT_FanLedController:
    case CDT_Cooler: return CLG_DIY_Channel1;
    default: return {};
    }
}

struct Run {
    unsigned first, end;
};

struct Device {
    CorsairDeviceInfo info{};
    unsigned controller, offset, length;
    const ZoneLayout* layout;

    CorsairLedPosition position(unsigned i) const {
        if (info.type == CDT_Keyboard) return layout->keys[i];
        const auto group = unsigned(ledGroup(info.type).value_or(CLG_DIY_Channel1)) << 16;
        return {group + i + 1, double(i), 0.0};
    }

    std::optional<Run> pixels(CorsairLedLuid id) const {
        const auto count = unsigned(info.ledCount);
        if (info.type == CDT_Keyboard) {
            for (unsigned i = 0; i < count; ++i)
                if (layout->keys[i].id == id)
                    return Run{i * length / count, (i + 1) * length / count};
            return {};
        }
        const auto first = position(0).id;
        if (id < first || id >= first + count) return {};
        const auto pixel = offset + id - first;
        return Run{pixel, pixel + 1};
    }
};

void copyText(char (&dest)[CORSAIR_STRING_SIZE_M], const std::string& source) {
    auto n = std::min(source.size(), sizeof(dest) - 1);
    // Do not cut a UTF-8 code point in half.
    while (n && n < source.size() && (source[n] & 0xc0) == 0x80)
        --n;
    std::memcpy(dest, source.data(), n);
    dest[n] = '\0';
}

Rgb opaque(const CorsairLedColor& color) {
    // Direct has no background layer. Treat black as the background.
    auto channel = [&](unsigned value) { return std::uint8_t((value * color.a + 127) / 255); };
    return {channel(color.r), channel(color.g), channel(color.b)};
}

void notify(CorsairSessionStateChangedHandler handler, void* context, CorsairSessionState state) {
    const CorsairSessionStateChanged event{state, {}};
    handler(context, &event);
}

struct Job {
    openrgb::Bytes batch;
    CorsairAsyncCallback callback;
    void* context;
};
} // namespace

struct Lighting::Session {
    CorsairSessionStateChangedHandler handler;
    void* context;
    openrgb::Bridge bridge;
    std::vector<openrgb::Controller> zones;
    std::vector<Device> devices;
    std::vector<std::vector<std::optional<Rgb>>> staged;

    // Only immutable byte batches cross from the game's lighting thread to the writer.
    std::atomic<bool> lost{false};
    std::mutex lock;
    std::condition_variable changed;
    std::optional<Job> queued;
    bool sending = false, stop = false;
    std::thread writer;

    Session(std::uint16_t port, const std::vector<ZoneLayout>& layouts, CorsairSessionStateChangedHandler callback,
            void* data)
        : handler(callback), context(data), zones(bridge.discover(port)), staged(zones.size()) {
        // OpenRGB indices can change between sessions. Never assign a mapping
        // to a different strip because the desired label disappeared or repeats.
        std::vector<const ZoneLayout*> mapped(zones.size());
        for (const auto& layout : layouts) {
            bool found = false;
            for (unsigned i = 0; i < zones.size(); ++i) {
                if (zones[i].label != layout.zone) continue;
                if (found || layout.keys.size() > zones[i].pixels.size()) throw CE_InvalidArguments;
                mapped[i] = &layout;
                found = true;
            }
            if (!found) throw CE_DeviceNotFound;
        }
        const auto prefix = "nocue-" + std::to_string(nextSession++) + "-";
        for (unsigned i = 0; i < zones.size(); ++i) {
            const auto& zone = zones[i];
            const auto count = static_cast<unsigned>(zone.pixels.size());
            const auto* layout = mapped[i];
            const auto type = layout ? layout->type : CDT_LedController;
            const auto span = type == CDT_Keyboard ? count : ledsPerDevice;
            for (unsigned offset = 0; offset < count; offset += span) {
                if (devices.size() == CORSAIR_DEVICE_COUNT_MAX) throw CE_IncompatibleProtocol;
                Device d{{}, i, offset, std::min(span, count - offset), layout};
                d.info.type = type;
                d.info.channelCount = ledGroup(type) == CLG_DIY_Channel1 ? 1 : 0;
                d.info.ledCount = type == CDT_Keyboard ? int(layout->keys.size()) : int(d.length);
                copyText(d.info.id, prefix + std::to_string(devices.size()));
                auto part = count > span ? "[" + std::to_string(1 + offset / span) + "] " : "";
                copyText(d.info.model, part + zone.label);
                devices.push_back(d);
            }
        }
        writer = std::thread([this] { run(); });
    }

    ~Session() {
        {
            std::lock_guard guard(lock);
            stop = true;
        }
        changed.notify_one();
        writer.join();
    }

    const Device* find(const char* id) const {
        for (const auto& d : devices)
            if (std::strncmp(id, d.info.id, sizeof(d.info.id)) == 0) return &d;
        return nullptr;
    }

    CorsairError transmit(const openrgb::Bytes& batch) {
        if (lost) return CE_NotConnected;
        if (bridge.send(batch)) return CE_Success;
        lost = true;
        notify(handler, context, CSS_ConnectionLost);
        return CE_NotConnected;
    }

    void run() {
        std::unique_lock guard(lock);
        for (;;) {
            changed.wait(guard, [&] { return stop || queued; });
            if (!queued) return;
            auto job = std::move(*queued);
            queued.reset();
            sending = true;
            guard.unlock();
            auto result = transmit(job.batch);
            if (job.callback) job.callback(job.context, result);
            guard.lock();
            sending = false;
            changed.notify_all();
        }
    }

    CorsairError write(const char* id, int count, const CorsairLedColor* colors, bool buffer) {
        if (!id || !colors || count < 1 || unsigned(count) > ledsPerDevice) return CE_InvalidArguments;
        auto d = find(id);
        if (!d) return CE_DeviceNotFound;
        const auto index = d->controller;
        auto& zone = zones[index];
        auto& pending = staged[index];
        bool changedColor = false;
        for (int i = 0; i < count; ++i) {
            const auto run = d->pixels(colors[i].id);
            if (!run) continue;
            const auto color = opaque(colors[i]);
            if (buffer) {
                if (pending.empty()) pending.resize(zone.pixels.size());
                std::fill(pending.begin() + run->first, pending.begin() + run->end, color);
            } else {
                std::fill(zone.pixels.begin() + run->first, zone.pixels.begin() + run->end, color);
            }
            changedColor = true;
        }
        if (buffer || !changedColor) return CE_Success;
        // Direct writes must not overtake an accepted flush.
        std::unique_lock guard(lock);
        changed.wait(guard, [&] { return !queued && !sending; });
        guard.unlock();
        openrgb::Bytes batch;
        openrgb::appendFrame(batch, index, zone);
        return transmit(batch);
    }

    CorsairError flush(CorsairAsyncCallback callback, void* data) {
        std::lock_guard guard(lock);
        // Bound the queue to a single waiting batch. A rejected flush stays staged.
        if (queued) return CE_InvalidOperation;
        Job job{{}, callback, data};
        for (unsigned i = 0; i < zones.size(); ++i) {
            auto& pending = staged[i];
            if (pending.empty()) continue;
            auto& zone = zones[i];
            for (unsigned j = 0; j < pending.size(); ++j)
                if (pending[j]) zone.pixels[j] = *pending[j];
            pending.clear();
            openrgb::appendFrame(job.batch, i, zone);
        }
        queued = std::move(job);
        changed.notify_one();
        return CE_Success;
    }
};

Lighting::Lighting(std::uint16_t port) : port_(port) {
}
Lighting::~Lighting() = default;

CorsairError Lighting::setLayouts(std::vector<ZoneLayout> layouts) {
    if (session_) return CE_InvalidOperation;
    if (layouts.size() > CORSAIR_DEVICE_COUNT_MAX) return CE_InvalidArguments;
    std::unordered_set<std::string> names;
    for (const auto& layout : layouts) {
        if (layout.zone.empty() || layout.zone.find('\0') != std::string::npos || !names.insert(layout.zone).second ||
            !ledGroup(layout.type) || (layout.type == CDT_Keyboard) != !layout.keys.empty())
            return CE_InvalidArguments;
        std::unordered_set<CorsairLedLuid> ids;
        for (const auto& key : layout.keys)
            if (!key.id || key.id > CLK_Fn || !ids.insert(key.id).second ||
                !std::isfinite(key.cx) || !std::isfinite(key.cy))
                return CE_InvalidArguments;
    }
    layouts_ = std::move(layouts);
    return CE_Success;
}

std::vector<std::string> Lighting::zoneNames() const {
    std::vector<std::string> names;
    if (session_ && !session_->lost)
        for (const auto& zone : session_->zones)
            names.push_back(zone.label);
    return names;
}

CorsairError Lighting::CorsairConnect(CorsairSessionStateChangedHandler handler, void* context) {
    if (!handler || !port_) return CE_InvalidArguments;
    if (session_) return CE_InvalidOperation;
    notify(handler, context, CSS_Connecting);
    try {
        session_ = std::make_unique<Session>(port_, layouts_, handler, context);
    } catch (CorsairError error) {
        notify(handler, context, CSS_ConnectionRefused);
        return error;
    } catch (const std::system_error&) {
        notify(handler, context, CSS_ConnectionRefused);
        return CE_InvalidOperation;
    }
    notify(handler, context, CSS_Connected);
    return CE_Success;
}

CorsairError Lighting::CorsairGetSessionDetails(CorsairSessionDetails* details) {
    if (!details) return CE_InvalidArguments;
    *details = {}; // No iCUE runtime is present. Match our session notifications.
    return CE_Success;
}

CorsairError Lighting::CorsairDisconnect() {
    if (!session_) return CE_NotConnected;
    auto handler = session_->handler;
    auto context = session_->context;
    session_.reset();
    notify(handler, context, CSS_Closed);
    return CE_Success;
}

CorsairError Lighting::CorsairGetDevices(const CorsairDeviceFilter* filter, int capacity, CorsairDeviceInfo* devices,
                                         int* size) {
    if (!session_ || session_->lost) return CE_NotConnected;
    if (!filter || !filter->deviceTypeMask || !devices || !size || capacity < 0) return CE_InvalidArguments;
    *size = 0;
    const auto& all = session_->devices;
    const auto matches = [&](const Device& d) { return (unsigned(filter->deviceTypeMask) & d.info.type) != 0; };
    if (std::count_if(all.begin(), all.end(), matches) > capacity) return CE_InvalidArguments;
    for (const auto& d : all)
        if (matches(d)) devices[(*size)++] = d.info;
    return CE_Success;
}

CorsairError Lighting::CorsairGetDeviceInfo(const CorsairDeviceId id, CorsairDeviceInfo* info) {
    if (!session_ || session_->lost) return CE_NotConnected;
    if (!id || !info) return CE_InvalidArguments;
    auto d = session_->find(id);
    if (!d) return CE_DeviceNotFound;
    *info = d->info;
    return CE_Success;
}

CorsairError Lighting::CorsairGetLedPositions(const CorsairDeviceId id, int capacity, CorsairLedPosition* positions,
                                              int* size) {
    if (!session_ || session_->lost) return CE_NotConnected;
    if (!id || !positions || !size) return CE_InvalidArguments;
    *size = 0;
    auto d = session_->find(id);
    if (!d) return CE_DeviceNotFound;
    if (capacity < d->info.ledCount) return CE_InvalidArguments;
    for (int i = 0; i < d->info.ledCount; ++i)
        positions[i] = d->position(unsigned(i));
    *size = d->info.ledCount;
    return CE_Success;
}

CorsairError Lighting::CorsairGetLedLuidForKeyName(const CorsairDeviceId id, char name, CorsairLedLuid* luid) {
    if (!luid) return CE_InvalidArguments;
    *luid = 0;
    if (!session_ || session_->lost) return CE_NotConnected;
    if (!id || name < 'A' || name > 'Z') return CE_InvalidArguments;
    auto d = session_->find(id);
    if (!d) return CE_DeviceNotFound;
    static constexpr std::array<CorsairLedLuid, 26> qwerty{
        CLK_A, CLK_B, CLK_C, CLK_D, CLK_E, CLK_F, CLK_G, CLK_H, CLK_I, CLK_J, CLK_K, CLK_L, CLK_M,
        CLK_N, CLK_O, CLK_P, CLK_Q, CLK_R, CLK_S, CLK_T, CLK_U, CLK_V, CLK_W, CLK_X, CLK_Y, CLK_Z};
    const auto key = qwerty[unsigned(name - 'A')];
    if (d->info.type != CDT_Keyboard || !d->pixels(key)) return CE_InvalidArguments;
    *luid = key;
    return CE_Success;
}

CorsairError Lighting::CorsairRequestControl(const CorsairDeviceId id, CorsairAccessLevel level) {
    if (!session_ || session_->lost) return CE_NotConnected;
    if (id && !session_->find(id)) return CE_DeviceNotFound;
    return level == CAL_Shared ? CE_Success : CE_NotAllowed;
}

CorsairError Lighting::CorsairReleaseControl(const CorsairDeviceId id) {
    return CorsairRequestControl(id, CAL_Shared);
}

CorsairError Lighting::CorsairSetLedColors(const CorsairDeviceId id, int size, const CorsairLedColor* colors) {
    if (!session_ || session_->lost) return CE_NotConnected;
    return session_->write(id, size, colors, false);
}

CorsairError Lighting::CorsairSetLedColorsBuffer(const CorsairDeviceId id, int size, const CorsairLedColor* colors) {
    if (!session_ || session_->lost) return CE_NotConnected;
    return session_->write(id, size, colors, true);
}

CorsairError Lighting::CorsairSetLedColorsFlushBufferAsync(CorsairAsyncCallback callback, void* context) {
    if (!session_ || session_->lost) return CE_NotConnected;
    return session_->flush(callback, context);
}

CorsairError Lighting::CorsairGetLedColors(const CorsairDeviceId id, int size, CorsairLedColor* colors) {
    if (!session_ || session_->lost) return CE_NotConnected;
    if (!id || !colors || size < 1 || unsigned(size) > ledsPerDevice) return CE_InvalidArguments;
    auto d = session_->find(id);
    if (!d) return CE_DeviceNotFound;
    std::unordered_set<CorsairLedLuid> seen;
    for (int i = 0; i < size; ++i)
        if (!seen.insert(colors[i].id).second) return CE_InvalidArguments;
    for (int i = 0; i < size; ++i) {
        if (auto run = d->pixels(colors[i].id)) {
            auto rgb = session_->zones[d->controller].pixels[run->first];
            colors[i] = {colors[i].id, rgb.r, rgb.g, rgb.b, 255};
        }
    }
    return CE_Success;
}
} // namespace nocue
