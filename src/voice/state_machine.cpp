// nian-ime-core/src/voice/state_machine.cpp
#include "voice/state_machine.h"

namespace nian::voice {



static VoiceState transition_table_[6][6] = {
    // Idle
    { VoiceState::Recording, VoiceState::Idle, VoiceState::Idle, VoiceState::Idle, VoiceState::Idle, VoiceState::Error },
    // Recording
    { VoiceState::Recording, VoiceState::Recognizing, VoiceState::Recording, VoiceState::Recording, VoiceState::Idle, VoiceState::Error },
    // Recognizing
    { VoiceState::Recognizing, VoiceState::Recognizing, VoiceState::Processing, VoiceState::Recognizing, VoiceState::Idle, VoiceState::Error },
    // Processing
    { VoiceState::Processing, VoiceState::Processing, VoiceState::Processing, VoiceState::Completed, VoiceState::Idle, VoiceState::Error },

    { VoiceState::Completed, VoiceState::Completed, VoiceState::Completed, VoiceState::Completed, VoiceState::Completed, VoiceState::Completed },

    { VoiceState::Error, VoiceState::Error, VoiceState::Error, VoiceState::Error, VoiceState::Error, VoiceState::Error },
};

bool VoiceStateMachine::OnEvent(VoiceEvent event) {
    auto new_state = transition_table_[static_cast<uint8_t>(state_)][static_cast<uint8_t>(event)];
    state_ = new_state;
    return new_state != VoiceState::Error || event == VoiceEvent::Error;
}

bool VoiceStateMachine::IsTerminal() const {
    return state_ == VoiceState::Completed || state_ == VoiceState::Error;
}

void VoiceStateMachine::Reset() {
    state_ = VoiceState::Idle;
}

} // namespace nian::voice
