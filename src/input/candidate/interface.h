// nian-ime-core/src/input/candidate/interface.h





#ifndef NIAN_INPUT_CANDIDATE_INTERFACE_H_
#define NIAN_INPUT_CANDIDATE_INTERFACE_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "input/context.h"
#include "base/status.h"


namespace nian::input {

    using base::Status;


struct RankContext {
    std::string_view committed_text;
    std::string_view composition;
    uint32_t input_history[8];
    size_t history_len;
};


class ICandidateRanker {
public:
    virtual ~ICandidateRanker() = default;


    virtual Status Rank(
        std::vector<Candidate>& candidates,
        const RankContext& context
    ) = 0;
};


ICandidateRanker* CreateTraditionalRanker();
void DestroyRanker(ICandidateRanker* ranker);

} // namespace nian::input

#endif // NIAN_INPUT_CANDIDATE_INTERFACE_H_
