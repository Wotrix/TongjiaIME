// nian-ime-core/src/input/pinyin/engine.h




#ifndef NIAN_INPUT_PINYIN_ENGINE_H_
#define NIAN_INPUT_PINYIN_ENGINE_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"

namespace nian::input::pinyin {

enum class PinyinScheme : uint8_t {
    Quanpin = 0,
    Shuangpin,
    Wubi
};

struct Syllable {
    std::string pinyin;
    std::string initial;
    std::string final;
};

class IPinyinEngine {
public:
    virtual ~IPinyinEngine() = default;
    virtual bool HandleKey(uint32_t keycode, char ascii_char) = 0;
    virtual std::string_view GetPinyinString() const = 0;
    virtual std::vector<Syllable> GetSyllables() const = 0;
    virtual bool Backspace() = 0;
    virtual void Clear() = 0;
    virtual bool IsAllComplete() const = 0;
};

IPinyinEngine* CreatePinyinEngine(PinyinScheme scheme);
void DestroyPinyinEngine(IPinyinEngine* engine);

} // namespace nian::input::pinyin

#endif // NIAN_INPUT_PINYIN_ENGINE_H_
