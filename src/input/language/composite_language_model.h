#ifndef NIAN_INPUT_LANGUAGE_COMPOSITE_LANGUAGE_MODEL_H_
#define NIAN_INPUT_LANGUAGE_COMPOSITE_LANGUAGE_MODEL_H_

#include "input/language/language_model.h"

#include <memory>
#include <string>
#include <utility>
#include <vector>

namespace nian::input::language {

struct CompositeModelEntry {
    std::unique_ptr<ILanguageModel> model;
    double weight = 1.0;
};

struct CompositeLMConfig {
    double base_weight = 0.7;
    double domain_weight = 0.3;
};

class CompositeLanguageModel final : public ILanguageModel {
public:
    CompositeLanguageModel() = default;
    ~CompositeLanguageModel() override = default;

    void AddModel(std::unique_ptr<ILanguageModel> model, double weight);
    void SetWeights(double base_weight, double domain_weight);
    void Clear();

    float score(const std::vector<std::string>& words) const override;

    size_t model_count() const { return entries_.size(); }

private:
    std::vector<CompositeModelEntry> entries_;
    CompositeLMConfig config_;
};

} // namespace nian::input::language

#endif // NIAN_INPUT_LANGUAGE_COMPOSITE_LANGUAGE_MODEL_H_
