// nian-ime-core/src/voice/state_machine.h




#ifndef NIAN_VOICE_STATE_MACHINE_H_
#define NIAN_VOICE_STATE_MACHINE_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"

namespace nian::voice {

enum class VoiceState : uint8_t {
    Idle = 0,
    Recording,
    Recognizing,
    Processing,
    Completed,
    Error
};

enum class VoiceEvent : uint8_t {
    StartRecording = 0,
    StopRecording,
    RecognitionResult,
    PostProcessComplete,
    Cancel,
    Error
};

class VoiceStateMachine {
public:
    VoiceStateMachine() = default;

    bool OnEvent(VoiceEvent event);
    VoiceState GetState() const { return state_; }
    bool IsTerminal() const;
    void Reset();

private:
    VoiceState state_ = VoiceState::Idle;
};

} // namespace nian::voice

#endif // NIAN_VOICE_STATE_MACHINE_H_
