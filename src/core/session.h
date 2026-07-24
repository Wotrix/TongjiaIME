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
#include "input/context.h"
#include "input/pinyin/engine.h"
#include "input/candidate/interface.h"
#include "voice/state_machine.h"


namespace nian::core {

    using base::Status;

class Session {
public:
    Session();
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
    std::unique_ptr<input::IContext> context_;
    std::unique_ptr<input::pinyin::IPinyinEngine> pinyin_engine_;
    std::unique_ptr<input::ICandidateRanker> ranker_;
    voice::VoiceStateMachine voice_state_;
};

} // namespace nian::core

#endif // NIAN_CORE_SESSION_H_
