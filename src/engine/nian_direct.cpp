// nian-ime-core/src/engine/nian_direct.cpp
// Inline preedit: key processing implementation

#include "engine/nian_direct.h"
#include "engine/nian_dict_embedded.h"
#include <cctype>

namespace nian::engine {

// Cross-platform virtual key codes
constexpr uint32_t VK_BACK = 0x08;
constexpr uint32_t VK_RETURN = 0x0D;
constexpr uint32_t VK_ESCAPE = 0x1B;
constexpr uint32_t VK_SPACE = 0x20;
constexpr uint32_t VK_OEM_7 = 0xDE;  // ' key

InlinePreedit::InlinePreedit() : dict_(CreateDictEmbedded()) {}

InlinePreedit::InlinePreedit(std::unique_ptr<IDict> dict)
    : dict_(std::move(dict)) {}

void InlinePreedit::set_dict(std::unique_ptr<IDict> dict) {
    dict_ = std::move(dict);
}

ActionList InlinePreedit::handle_key(uint32_t keycode, ActionList& actions) {
    actions.clear();

    // Backspace
    if (keycode == VK_BACK) {
        return handle_backspace(actions);
    }

    // Escape: cancel input
    if (keycode == VK_ESCAPE) {
        return handle_escape(actions);
    }

    // Space/Return: select first candidate
    if (keycode == VK_SPACE || keycode == VK_RETURN) {
        return handle_space(actions);
    }

    // Digit 1-9: select candidate
    if (keycode >= '1' && keycode <= '9') {
        return handle_digit(static_cast<int>(keycode - '0'), actions);
    }

    // ' key: multi-segment pinyin separator
    if (keycode == VK_OEM_7) {
        uint32_t old_len = composition_.raw_pinyin_length();
        std::string new_pinyin = composition_.raw_pinyin();
        new_pinyin.push_back('\'');
        return commit_pinyin(new_pinyin, old_len, actions);
    }

    // Alpha keys
    if (keycode >= 'A' && keycode <= 'Z') {
        return handle_alpha(static_cast<char>(keycode - 'A' + 'a'), actions);
    }

    if (keycode >= 'a' && keycode <= 'z') {
        return handle_alpha(static_cast<char>(keycode), actions);
    }

    // Other keys: ignore
    return actions;
}

ActionList InlinePreedit::handle_alpha(char ch, ActionList& actions) {
    // 1. Record old length
    uint32_t old_len = composition_.raw_pinyin_length();

    // 2. Update internal pinyin
    std::string new_pinyin = composition_.raw_pinyin();
    new_pinyin.push_back(ch);

    // 3. Commit new pinyin (replace old), pass old length
    ActionList result = commit_pinyin(new_pinyin, old_len, actions);

    // 4. Update candidates
    refresh_candidates();

    return result;
}

ActionList InlinePreedit::handle_backspace(ActionList& actions) {
    if (composition_.raw_pinyin().empty()) {
        // No pinyin to delete, let platform handle default backspace
        return actions;
    }

    // 1. Record old length
    uint32_t old_len = composition_.raw_pinyin_length();

    // 2. Delete last char from raw_pinyin
    composition_.backspace();

    // 3. Re-commit pinyin (replace old), pass old length
    ActionList result = commit_pinyin(composition_.raw_pinyin(), old_len, actions);

    // 4. Update candidates
    refresh_candidates();

    return result;
}

ActionList InlinePreedit::handle_digit(int digit, ActionList& actions) {
    if (candidates_.empty()) {
        // No candidates, let platform handle digit input
        return actions;
    }

    // Digit 1-9 maps to candidate 0-8
    int index = digit - 1;
    if (index < 0 || static_cast<size_t>(index) >= candidates_.size()) {
        return actions;
    }

    const Candidate& candidate = candidates_[index];
    return commit_candidate(candidate, actions);
}

ActionList InlinePreedit::handle_space(ActionList& actions) {
    if (!candidates_.empty()) {
        // Has candidates: select first
        return commit_candidate(candidates_[0], actions);
    }

    // No candidates: commit raw pinyin
    std::string raw_pinyin = composition_.raw_pinyin();
    if (!raw_pinyin.empty()) {
        // Delete pinyin + commit
        actions.push(Action::delete_backward(static_cast<int32_t>(raw_pinyin.size())));
        actions.push(Action::commit(raw_pinyin));
        composition_.clear();
        candidates_.clear();
    }

    return actions;
}

ActionList InlinePreedit::handle_escape(ActionList& actions) {
    // Cancel input: delete all pinyin
    std::string raw_pinyin = composition_.raw_pinyin();
    if (!raw_pinyin.empty()) {
        actions.push(Action::delete_backward(static_cast<int32_t>(raw_pinyin.size())));
    }

    composition_.clear();
    candidates_.clear();
    return actions;
}

void InlinePreedit::refresh_candidates() {
    candidates_.clear();

    if (!dict_ || !dict_->is_open()) {
        return;
    }

    const std::string& pinyin = composition_.raw_pinyin();
    if (pinyin.empty()) {
        return;
    }

    // Search exact match first
    DictResult result = dict_->search_exact(pinyin);

    // If no exact match, try prefix match
    if (result.entries.empty()) {
        result = dict_->search_prefix(pinyin, 10);
    }

    // Convert to candidates
    for (const auto& entry : result.entries) {
        candidates_.push_back({entry.word, entry.frequency});
    }
}

ActionList InlinePreedit::commit_pinyin(const std::string& new_pinyin, uint32_t old_len, ActionList& actions) {
    if (old_len == 0) {
        // First input: direct insert
        actions.push(Action::commit(new_pinyin));
    } else if (new_pinyin.size() < old_len) {
        // After backspace, new pinyin is shorter: delete extra chars
        uint32_t diff = old_len - static_cast<uint32_t>(new_pinyin.size());
        if (diff > 0) {
            actions.push(Action::delete_backward(static_cast<int32_t>(diff)));
        }
    } else {
        // New char: replace entire string (simple but may flicker)
        actions.push(Action::delete_backward(static_cast<int32_t>(old_len)));
        actions.push(Action::commit(new_pinyin));
    }

    composition_.set_raw_pinyin(new_pinyin);
    return actions;
}

ActionList InlinePreedit::commit_candidate(const Candidate& candidate, ActionList& actions) {
    std::string raw_pinyin = composition_.raw_pinyin();

    if (!raw_pinyin.empty()) {
        // 1. Delete pinyin
        actions.push(Action::delete_backward(static_cast<int32_t>(raw_pinyin.size())));
        // 2. Commit Chinese character
        actions.push(Action::commit(candidate.text));
    } else {
        // No pinyin, direct commit
        actions.push(Action::commit(candidate.text));
    }

    // Clear state
    composition_.clear();
    candidates_.clear();

    return actions;
}

void InlinePreedit::reset() {
    composition_.clear();
    candidates_.clear();
}

} // namespace nian::engine
