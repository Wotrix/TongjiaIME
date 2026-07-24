// nian-ime-core/src/engine/nian_composition.h
// Inline preedit: composition state management

#ifndef NIAN_ENGINE_NIAN_COMPOSITION_H_
#define NIAN_ENGINE_NIAN_COMPOSITION_H_

#include <cstdint>
#include <string>
#include <vector>

namespace nian::engine {

enum class SegmentType : uint8_t {
    RawPinyin,
    Confirmed,
};

struct Segment {
    SegmentType type;
    std::string text;
    uint32_t caret_pos = 0;

    Segment(SegmentType t, std::string txt)
        : type(t), text(std::move(txt)) {}
};

class Composition {
public:
    Composition() = default;

    const std::string& raw_pinyin() const { return raw_pinyin_; }
    void set_raw_pinyin(std::string pinyin) { raw_pinyin_ = std::move(pinyin); }

    void clear() {
        raw_pinyin_.clear();
        segments_.clear();
        caret_pos_ = 0;
    }

    bool empty() const { return raw_pinyin_.empty() && segments_.empty(); }

    void append_confirmed(std::string text) {
        segments_.emplace_back(SegmentType::Confirmed, std::move(text));
    }

    bool backspace() {
        if (raw_pinyin_.empty()) return false;
        raw_pinyin_.pop_back();
        return true;
    }

    std::string display_text() const {
        std::string result;
        for (const auto& seg : segments_) {
            result += seg.text;
        }
        result += raw_pinyin_;
        return result;
    }

    uint32_t caret_position() const {
        uint32_t pos = 0;
        for (const auto& seg : segments_) {
            pos += static_cast<uint32_t>(seg.text.size());
        }
        pos += caret_pos_;
        return pos;
    }

    void set_caret_in_raw(uint32_t pos) {
        caret_pos_ = pos;
    }

    uint32_t raw_pinyin_length() const {
        return static_cast<uint32_t>(raw_pinyin_.size());
    }

private:
    std::string raw_pinyin_;
    std::vector<Segment> segments_;
    uint32_t caret_pos_ = 0;
};

} // namespace nian::engine

#endif // NIAN_ENGINE_NIAN_COMPOSITION_H_
