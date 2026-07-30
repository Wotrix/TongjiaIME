#include "input/language/composite_language_model.h"

#include <algorithm>
#include <cmath>
#include <stdexcept>

namespace nian::input::language {

namespace {
constexpr float kFloorLogProbability = -20.0F;
} // namespace

void CompositeLanguageModel::AddModel(
    std::unique_ptr<ILanguageModel> model,
    double weight) {
    if (!model) {
        throw std::invalid_argument("CompositeLanguageModel: model cannot be null");
    }
    if (!std::isfinite(weight) || weight < 0.0) {
        throw std::invalid_argument(
            "CompositeLanguageModel: weight must be finite and non-negative");
    }
    entries_.push_back({std::move(model), weight});
}

void CompositeLanguageModel::SetWeights(double base_weight, double domain_weight) {
    if (!std::isfinite(base_weight) || base_weight < 0.0 ||
        !std::isfinite(domain_weight) || domain_weight < 0.0) {
        throw std::invalid_argument(
            "CompositeLanguageModel: weights must be finite and non-negative");
    }
    config_.base_weight = base_weight;
    config_.domain_weight = domain_weight;
}

void CompositeLanguageModel::Clear() {
    entries_.clear();
}

float CompositeLanguageModel::score(const std::vector<std::string>& words) const {
    if (entries_.empty()) {
        return kFloorLogProbability;
    }

    double total_score = 0.0;
    double total_weight = 0.0;

    for (const auto& entry : entries_) {
        if (!entry.model || entry.weight <= 0.0) {
            continue;
        }
        float model_score = entry.model->score(words);
        if (std::isfinite(model_score)) {
            total_score += static_cast<double>(model_score) * entry.weight;
            total_weight += entry.weight;
        }
    }

    if (total_weight <= 0.0) {
        return kFloorLogProbability;
    }

    return static_cast<float>(total_score / total_weight);
}

} // namespace nian::input::language
