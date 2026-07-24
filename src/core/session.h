// nian-ime-core/src/core/session.h




#ifndef NIAN_CORE_SESSION_H_
#define NIAN_CORE_SESSION_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <memory>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"
#include "core/engine.h"
#include "input/context.h"
#include "input/pinyin/engine.h"
#include "input/candidate/interface.h"
#include "input/pipeline/candidate_pipeline.h"
#include "input/ranker/ranker.h"
#include "input/userdict/user_dictionary.h"
#include "voice/state_machine.h"


namespace nian::core {

    using base::Status;

class Session {
public:
    Session();
    explicit Session(Engine& engine);
    ~Session();


    Status Init();


    Status HandleKey(
        uint32_t keycode,
        uint32_t modifiers,
        std::string& out_composition,
        std::vector<input::Candidate>& out_candidates
    );


    Status CommitCandidate(size_t index);


    input::IContext* GetContext() const { return context_.get(); }


    voice::VoiceStateMachine& GetVoiceStateMachine() { return voice_state_; }

private:
    Engine* engine_ = nullptr;
    std::unique_ptr<input::IContext> context_;
    std::unique_ptr<input::userdict::UserDictionary> user_dictionary_;
    std::unique_ptr<input::ranker::CandidateRanker> ranker_;
    std::unique_ptr<input::pipeline::CandidatePipeline> pipeline_;
    std::string composition_;
    input::candidate::CandidateList pipeline_candidates_;
    voice::VoiceStateMachine voice_state_;
};

} // namespace nian::core

#endif // NIAN_CORE_SESSION_H_
