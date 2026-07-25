#include "input/pipeline/candidate_pipeline.h"

#include <utility>

namespace nian::input::pipeline {

CandidatePipeline::CandidatePipeline(
    std::shared_ptr<const analyzer::AnalyzerResources> resources,
    const engine::IDict& dictionary,
    const ranker::CandidateRanker& ranker,
    analyzer::AnalyzerConfig analyzer_config,
    candidate::CandidateGeneratorConfig generator_config,
    decoder::DecoderAdapterConfig decoder_config)
    : analyzer_(std::move(resources)),
      dictionary_(&dictionary),
      analyzer_config_(analyzer_config),
      generator_config_(generator_config),
      decoder_adapter_(ranker, decoder_config) {}

candidate::CandidateList CandidatePipeline::Process(
    const analyzer::InputSnapshot& input,
    size_t top_k,
    const language::LanguageContext& context) const {
    if (dictionary_ == nullptr || !dictionary_->is_open() || top_k == 0) {
        return {};
    }

    const analyzer::AnalysisResult analysis =
        analyzer_.Analyze(input, analyzer_config_);
    const candidate::CandidateList generated =
        candidate::GenerateCandidates(analysis, *dictionary_, generator_config_);
    const decoder::CandidatePool pool =
        decoder_adapter_.BuildPool(analysis, generated);
    return decoder_adapter_.Decode(analysis, pool, top_k, context);
}

} // namespace nian::input::pipeline
