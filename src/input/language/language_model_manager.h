#ifndef NIAN_INPUT_LANGUAGE_LANGUAGE_MODEL_MANAGER_H_
#define NIAN_INPUT_LANGUAGE_LANGUAGE_MODEL_MANAGER_H_

#include "input/language/ngram_model.h"
#include "input/lexicon/resource_provider.h"

#include <memory>
#include <string>

namespace nian::input::language {

// Owns the platform resource that backs the zero-copy N-gram view.
class LanguageModelManager {
public:
    explicit LanguageModelManager(
        std::shared_ptr<const lexicon::IResourceProvider> provider);

    bool Load(const std::string& resource_id);
    void Reset();
    bool is_loaded() const;
    const ILanguageModel* model() const;

private:
    std::shared_ptr<const lexicon::IResourceProvider> provider_;
    std::shared_ptr<const lexicon::ReadOnlyResource> resource_;
    NgramModel model_;
};

} // namespace nian::input::language

#endif // NIAN_INPUT_LANGUAGE_LANGUAGE_MODEL_MANAGER_H_
