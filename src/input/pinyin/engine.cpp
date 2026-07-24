// nian-ime-core/src/input/pinyin/engine.cpp
#include "input/pinyin/engine.h"

namespace nian::input::pinyin {

class PinyinEngineImpl : public IPinyinEngine {
public:
    bool HandleKey(uint32_t keycode, char ascii_char) override {
    (void)keycode;
        if (ascii_char >= 'a' && ascii_char <= 'z') {
            pinyin_.push_back(ascii_char);
            return true;
        }
        return false;
    }

    std::string_view GetPinyinString() const override { return pinyin_; }

    std::vector<Syllable> GetSyllables() const override {
        std::vector<Syllable> result;

        if (!pinyin_.empty()) {
            Syllable s;
            s.pinyin = pinyin_;
            result.push_back(s);
        }
        return result;
    }

    bool Backspace() override {
        if (!pinyin_.empty()) {
            pinyin_.pop_back();
            return true;
        }
        return false;
    }

    void Clear() override { pinyin_.clear(); }

    bool IsAllComplete() const override {

        return !pinyin_.empty();
    }

private:
    std::string pinyin_;
};

IPinyinEngine* CreatePinyinEngine(PinyinScheme scheme) {
    (void)scheme;
    return new PinyinEngineImpl();
}

void DestroyPinyinEngine(IPinyinEngine* engine) {
    delete engine;
}

} // namespace nian::input::pinyin
