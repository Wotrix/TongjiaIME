#ifndef NIAN_INPUT_LANGUAGE_LANGUAGE_MODEL_H_
#define NIAN_INPUT_LANGUAGE_LANGUAGE_MODEL_H_

#include <string>
#include <vector>

namespace nian::input::language {

class ILanguageModel {
public:
    virtual ~ILanguageModel() = default;
    virtual float score(const std::vector<std::string>& words) const = 0;
};

struct LanguageContext {
    std::vector<std::string> preceding_words;
};

} // namespace nian::input::language

#endif // NIAN_INPUT_LANGUAGE_LANGUAGE_MODEL_H_
