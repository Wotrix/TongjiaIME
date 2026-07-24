// nian-ime-core/src/engine/nian_action.h
// Inline preedit mode: actions output by engine

#ifndef NIAN_ENGINE_ACTION_H_
#define NIAN_ENGINE_ACTION_H_

#include <cstdint>
#include <string>
#include <vector>

namespace nian::engine {

// Action types
enum class ActionType : uint8_t {
    None = 0,
    CommitText,         // Insert text at cursor
    DeleteBackward,     // Delete n chars before cursor
    DeleteForward,      // Delete n chars after cursor
    ReplaceRange,       // Replace [pos, pos+len) with text
    MoveCursor,         // Move cursor to position
    ClearComposition,   // Clear composition
};

// Single action
struct Action {
    ActionType type = ActionType::None;
    int32_t count = 0;          // For DeleteBackward/DeleteForward
    int32_t position = 0;       // For MoveCursor/ReplaceRange
    int32_t replace_len = 0;    // For ReplaceRange: length to replace
    std::string text;           // For CommitText/ReplaceRange

    Action() = default;

    static Action commit(std::string t) {
        Action a;
        a.type = ActionType::CommitText;
        a.text = std::move(t);
        return a;
    }

    static Action delete_backward(int32_t n = 1) {
        Action a;
        a.type = ActionType::DeleteBackward;
        a.count = n;
        return a;
    }

    static Action delete_forward(int32_t n = 1) {
        Action a;
        a.type = ActionType::DeleteForward;
        a.count = n;
        return a;
    }

    static Action replace_range(int32_t pos, int32_t len, std::string t) {
        Action a;
        a.type = ActionType::ReplaceRange;
        a.position = pos;
        a.replace_len = len;
        a.text = std::move(t);
        return a;
    }

    static Action move_cursor(int32_t pos) {
        Action a;
        a.type = ActionType::MoveCursor;
        a.position = pos;
        return a;
    }

    static Action clear() {
        Action a;
        a.type = ActionType::ClearComposition;
        return a;
    }
};

// Action list
class ActionList {
public:
    ActionList() = default;

    void push(Action action) {
        actions_.push_back(std::move(action));
    }

    void clear() {
        actions_.clear();
    }

    size_t size() const { return actions_.size(); }
    bool empty() const { return actions_.empty(); }

    const Action& operator[](size_t i) const { return actions_[i]; }

    auto begin() const { return actions_.begin(); }
    auto end() const { return actions_.end(); }

private:
    std::vector<Action> actions_;
};

} // namespace nian::engine

#endif // NIAN_ENGINE_ACTION_H_
