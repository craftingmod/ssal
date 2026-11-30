#pragma once

#include <algorithm>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <vector>

namespace ssal::audio {

// One socket reader produces frames and one AAudio callback consumes them.
class PcmQueue {
public:
    void configure(size_t capacity, size_t frameBytes) {
        capacity_ = capacity;
        frameBytes_ = frameBytes;
        data_.resize(capacity * frameBytes);
    }

    size_t push(const uint8_t* input, size_t frames) {
        uint64_t written = written_.load(std::memory_order_relaxed);
        uint64_t read = read_.load(std::memory_order_acquire);
        frames = std::min(frames, capacity_ - static_cast<size_t>(written - read));
        size_t offset = written % capacity_;
        size_t first = std::min(frames, capacity_ - offset);
        std::memcpy(data_.data() + offset * frameBytes_, input, first * frameBytes_);
        std::memcpy(data_.data(), input + first * frameBytes_, (frames - first) * frameBytes_);
        written_.store(written + frames, std::memory_order_release);
        return frames;
    }

    void render(void* output, size_t frames) {
        uint64_t read = read_.load(std::memory_order_relaxed);
        uint64_t written = written_.load(std::memory_order_acquire);
        auto* dst = static_cast<uint8_t*>(output);
        size_t ready = std::min(frames, static_cast<size_t>(written - read));
        size_t offset = read % capacity_;
        size_t first = std::min(ready, capacity_ - offset);
        std::memcpy(dst, data_.data() + offset * frameBytes_, first * frameBytes_);
        std::memcpy(dst + first * frameBytes_, data_.data(), (ready - first) * frameBytes_);
        read_.store(read + ready, std::memory_order_release);
        if (ready < frames) {
            std::memset(dst + ready * frameBytes_, 0, (frames - ready) * frameBytes_);
            silentFrames_.fetch_add(frames - ready, std::memory_order_relaxed);
        }
    }

    size_t queuedFrames() const {
        return written_.load(std::memory_order_relaxed) - read_.load(std::memory_order_acquire);
    }

    uint64_t silentFrames() const { return silentFrames_.load(std::memory_order_relaxed); }

    // Called by the producer after AAudio has paused and flushed.
    void discard() { read_.store(written_.load(std::memory_order_relaxed), std::memory_order_release); }

private:
    static_assert(std::atomic<uint64_t>::is_always_lock_free);
    size_t capacity_ = 0;
    size_t frameBytes_ = 0;
    std::vector<uint8_t> data_;
    std::atomic<uint64_t> written_{0};
    std::atomic<uint64_t> read_{0};
    std::atomic<uint64_t> silentFrames_{0};
};

} // namespace ssal::audio
