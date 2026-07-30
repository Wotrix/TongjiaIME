// nian-ime-core/src/input/ranker/unified_ranker.h
// Final-score interface for the unified ranking layer.

#ifndef NIAN_INPUT_RANKER_UNIFIED_RANKER_H_
#define NIAN_INPUT_RANKER_UNIFIED_RANKER_H_

#include "input/ranker/ranking_feature.h"

namespace nian::input::ranker {

class UnifiedRanker {
public:
    explicit UnifiedRanker(RankingConfig config = {});

    double score(const RankingFeature& feature) const;
    const RankingConfig& config() const;

private:
    RankingConfig config_;
};

} // namespace nian::input::ranker

#endif // NIAN_INPUT_RANKER_UNIFIED_RANKER_H_
