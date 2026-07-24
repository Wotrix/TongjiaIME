// nian-ime-core/src/input/candidate/traditional_ranker.cpp
#include "input/candidate/interface.h"
#include <algorithm>

namespace nian::input {

class TraditionalRanker : public ICandidateRanker {
public:
    Status Rank(std::vector<Candidate>& candidates, const RankContext& context) override {
    (void)context;
        std::sort(candidates.begin(), candidates.end(),
            [](const Candidate& a, const Candidate& b) {
                return a.score > b.score;
            });
        return base::kOk;
    }
};

ICandidateRanker* CreateTraditionalRanker() { return new TraditionalRanker(); }
void DestroyRanker(ICandidateRanker* ranker) { delete ranker; }

} // namespace nian::input
