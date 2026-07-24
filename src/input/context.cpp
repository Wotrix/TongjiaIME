// nian-ime-core/src/input/context.cpp
#include "input/context.h"
#include <algorithm>

namespace nian::input {

class ContextImpl : public IContext {
public:
    Status AppendComposition(char ch) {
        composition_.push_back(ch);
        return base::kOk;
    }

    Status Backspace() {
        if (!composition_.empty()) composition_.pop_back();
        return base::kOk;
    }

    void ClearComposition() { composition_.clear(); }

    std::string_view GetComposition() const { return composition_; }

    void SetCandidates(std::vector<Candidate> candidates) {
        candidates_ = std::move(candidates);
        current_page_ = 0;
    }

    const std::vector<Candidate>& GetCandidates() const { return candidates_; }

    Status PageNext() {
        ++current_page_;
        return base::kOk;
    }

    Status PagePrev() {
        if (current_page_ > 0) --current_page_;
        return base::kOk;
    }

    Status CommitText(std::string_view text) {
        committed_text_ += text;
        ClearComposition();
        return base::kOk;
    }

    std::string_view GetCommittedText() const { return committed_text_; }

    Status MoveCursor(size_t pos) {
        if (pos <= composition_.size()) {
            cursor_pos_ = pos;
            return base::kOk;
        }
        return base::kInvalidParam;
    }

    size_t GetCursorPos() const { return cursor_pos_; }

private:
    std::string composition_;
    std::vector<Candidate> candidates_;
    std::string committed_text_;
    size_t cursor_pos_ = 0;
    size_t current_page_ = 0;
};

IContext* CreateContext() { return new ContextImpl(); }
void DestroyContext(IContext* context) { delete context; }

} // namespace nian::input
