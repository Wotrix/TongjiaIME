// nian-ime-core/tests/unit/test_voice_state_machine.cpp
#include "voice/state_machine.h"
#include <cstdio>
#include <cassert>

using namespace nian::voice;

void test_voice_state_idle_to_recording() {
    VoiceStateMachine sm;
    assert(sm.GetState() == VoiceState::Idle);
    sm.OnEvent(VoiceEvent::StartRecording);
    assert(sm.GetState() == VoiceState::Recording);
    printf("[  OK  ] voice_state_idle_to_recording\n");
}

void test_voice_state_full_flow() {
    VoiceStateMachine sm;
    sm.OnEvent(VoiceEvent::StartRecording);
    assert(sm.GetState() == VoiceState::Recording);
    sm.OnEvent(VoiceEvent::StopRecording);
    assert(sm.GetState() == VoiceState::Recognizing);
    sm.OnEvent(VoiceEvent::RecognitionResult);
    assert(sm.GetState() == VoiceState::Processing);
    sm.OnEvent(VoiceEvent::PostProcessComplete);
    assert(sm.GetState() == VoiceState::Completed);
    assert(sm.IsTerminal());
    printf("[  OK  ] voice_state_full_flow\n");
}

void test_voice_state_cancel() {
    VoiceStateMachine sm;
    sm.OnEvent(VoiceEvent::StartRecording);
    sm.OnEvent(VoiceEvent::Cancel);
    assert(sm.GetState() == VoiceState::Idle);
    printf("[  OK  ] voice_state_cancel\n");
}

void test_voice_state_reset() {
    VoiceStateMachine sm;
    sm.OnEvent(VoiceEvent::StartRecording);
    sm.OnEvent(VoiceEvent::StopRecording);
    sm.Reset();
    assert(sm.GetState() == VoiceState::Idle);
    printf("[  OK  ] voice_state_reset\n");
}
