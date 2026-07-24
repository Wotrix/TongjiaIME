// nian-ime-core/src/voice/input_integrator.h




#ifndef NIAN_VOICE_INPUT_INTEGRATOR_H_
#define NIAN_VOICE_INPUT_INTEGRATOR_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "input/context.h"
#include "input/candidate/interface.h"
#include "base/status.h"


namespace nian::voice {

    using base::Status;

enum class CommitStrategy : uint8_t {
    DirectCommit = 0,
    AsCandidate,
    PreEdit
};

class InputIntegrator {
public:
    explicit InputIntegrator(input::IContext* context, input::ICandidateRanker* ranker);

    Status CommitRecognitionResult(
        const char* text,
        size_t len,
        CommitStrategy strategy
    );

    Status Cancel();

private:
    input::IContext* context_;
    input::ICandidateRanker* ranker_;
};

} // namespace nian::voice

#endif // NIAN_VOICE_INPUT_INTEGRATOR_H_
