// SPDX-License-Identifier: GPL-3.0-or-later
#include "nocue/lighting.hpp"
#include "openrgb.hpp"

#include <algorithm>
#include <atomic>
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
constexpr unsigned group = unsigned(CLG_DIY_Channel1) << 16;
std::atomic<std::uint64_t> nextSession{1};

struct Device {
    CorsairDeviceInfo info{};
    unsigned controller, offset;

    std::optional<unsigned> pixel(CorsairLedLuid id) const {
        if (id <= group || id > group + unsigned(info.ledCount)) return {};
        return offset + (id - group - 1);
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

    Session(std::uint16_t port, CorsairSessionStateChangedHandler callback, void* data)
        : handler(callback), context(data), zones(bridge.discover(port)), staged(zones.size()) {
        const auto prefix = "nocue-" + std::to_string(nextSession++) + "-";
        for (unsigned i = 0; i < zones.size(); ++i) {
            const auto& zone = zones[i];
            const auto count = static_cast<unsigned>(zone.pixels.size());
            for (unsigned offset = 0; offset < count; offset += ledsPerDevice) {
                if (devices.size() == CORSAIR_DEVICE_COUNT_MAX) throw CE_IncompatibleProtocol;
                Device d{{}, i, offset};
                d.info.type = CDT_LedController;
                d.info.channelCount = 1;
                d.info.ledCount = static_cast<int>(std::min(ledsPerDevice, count - offset));
                copyText(d.info.id, prefix + std::to_string(devices.size()));
                auto part = count > ledsPerDevice ? "[" + std::to_string(1 + offset / ledsPerDevice) + "] " : "";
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
            const auto pixel = d->pixel(colors[i].id);
            if (!pixel) continue;
            if (buffer) {
                if (pending.empty()) pending.resize(zone.pixels.size());
                pending[*pixel] = opaque(colors[i]);
            } else {
                zone.pixels[*pixel] = opaque(colors[i]);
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

CorsairError Lighting::CorsairConnect(CorsairSessionStateChangedHandler handler, void* context) {
    if (!handler || !port_) return CE_InvalidArguments;
    if (session_) return CE_InvalidOperation;
    notify(handler, context, CSS_Connecting);
    try {
        session_ = std::make_unique<Session>(port_, handler, context);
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
    if (!(unsigned(filter->deviceTypeMask) & CDT_LedController)) return CE_Success;
    if (unsigned(capacity) < session_->devices.size()) return CE_InvalidArguments;
    for (const auto& d : session_->devices)
        devices[(*size)++] = d.info;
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
        positions[i] = {group + 1 + unsigned(i), double(i), 0.0};
    *size = d->info.ledCount;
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
        if (auto pixel = d->pixel(colors[i].id)) {
            auto rgb = session_->zones[d->controller].pixels[*pixel];
            colors[i] = {colors[i].id, rgb.r, rgb.g, rgb.b, 255};
        }
    }
    return CE_Success;
}
} // namespace nocue
