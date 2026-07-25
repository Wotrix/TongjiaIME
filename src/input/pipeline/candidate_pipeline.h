#ifndef NIAN_INPUT_PIPELINE_CANDIDATE_PIPELINE_H_
#define NIAN_INPUT_PIPELINE_CANDIDATE_PIPELINE_H_

#include "engine/nian_dict.h"
#include "input/analyzer/analyzer.h"
#include "input/candidate/candidate_generator.h"
#include "input/decoder/decoder_adapter.h"
#include "input/ranker/ranker.h"
#include "input/language/language_model.h"

#include <cstddef>
#include <memory>

namespace nian::input::pipeline {

class CandidatePipeline {
public:
    CandidatePipeline(
        std::shared_ptr<const analyzer::AnalyzerResources> resources,
        const engine::IDict& dictionary,
        const ranker::CandidateRanker& ranker,
        analyzer::AnalyzerConfig analyzer_config = {},
        candidate::CandidateGeneratorConfig generator_config = {},
        decoder::DecoderAdapterConfig decoder_config = {});

    candidate::CandidateList Process(
        const analyzer::InputSnapshot& input,
        size_t top_k,
        const language::LanguageContext& context = {}) const;

private:
    analyzer::NianAnalyzer analyzer_;
    const engine::IDict* dictionary_ = nullptr;
    analyzer::AnalyzerConfig analyzer_config_;
    candidate::CandidateGeneratorConfig generator_config_;
    decoder::DecoderAdapter decoder_adapter_;
};

} // namespace nian::input::pipeline

#endif // NIAN_INPUT_PIPELINE_CANDIDATE_PIPELINE_H_
