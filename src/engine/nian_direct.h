// nian-ime-core/src/engine/nian_direct.h
// Inline preedit mode: key processing core
// Extracted from MetasequoiaIME QuanpinScheme

#ifndef NIAN_ENGINE_NIAN_DIRECT_H_
#define NIAN_ENGINE_NIAN_DIRECT_H_

#include "engine/nian_action.h"
#include "engine/nian_composition.h"
#include "engine/nian_split.h"
#include "engine/nian_dict.h"
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace nian::engine {

struct Candidate {
    std::string text;
    uint32_t weight = 0;
};

class InlinePreedit {
public:
    InlinePreedit();
    explicit InlinePreedit(std::unique_ptr<IDict> dict);

    ActionList handle_key(uint32_t keycode, ActionList& actions);

    const Composition& composition() const { return composition_; }
    const std::vector<Candidate>& candidates() const { return candidates_; }

    void reset();

    // Set dictionary
    void set_dict(std::unique_ptr<IDict> dict);

private:
    ActionList handle_alpha(char ch, ActionList& actions);
    ActionList handle_backspace(ActionList& actions);
    ActionList handle_digit(int digit, ActionList& actions);
    ActionList handle_space(ActionList& actions);
    ActionList handle_escape(ActionList& actions);

    void refresh_candidates();
    ActionList commit_pinyin(const std::string& new_pinyin, uint32_t old_len, ActionList& actions);
    ActionList commit_candidate(const Candidate& candidate, ActionList& actions);

private:
    Composition composition_;
    std::vector<Candidate> candidates_;
    std::string last_committed_pinyin_;
    std::unique_ptr<IDict> dict_;
};

} // namespace nian::engine

#endif // NIAN_ENGINE_NIAN_DIRECT_H_
