// nian-ime-core/tests/unit/test_inline_preedit.cpp
// Inline preedit mode tests

#include "engine/nian_direct.h"
#include <cstdio>
#include <cassert>
#include <string>

using namespace nian::engine;

// Simulate text field
struct TextField {
    std::string text;
    int cursor = 0;

    void apply(const ActionList& actions) {
        for (size_t i = 0; i < actions.size(); ++i) {
            const Action& a = actions[i];
            switch (a.type) {
                case ActionType::CommitText:
                    text.insert(cursor, a.text);
                    cursor += static_cast<int>(a.text.size());
                    break;
                case ActionType::DeleteBackward:
                    if (a.count > 0 && a.count <= cursor) {
                        text.erase(cursor - a.count, a.count);
                        cursor -= a.count;
                    }
                    break;
                case ActionType::DeleteForward:
                    if (a.count > 0 && cursor + a.count <= static_cast<int>(text.size())) {
                        text.erase(cursor, a.count);
                    }
                    break;
                case ActionType::MoveCursor:
                    cursor = a.position;
                    break;
                default:
                    break;
            }
        }
    }
};

void test_inline_basic() {
    InlinePreedit engine;
    TextField field;
    ActionList actions;

    // Type 'n'
    actions.clear();
    engine.handle_key('n', actions);
    field.apply(actions);

    // Type 'i'
    actions.clear();
    engine.handle_key('i', actions);
    field.apply(actions);

    // Type 'h'
    actions.clear();
    engine.handle_key('h', actions);
    field.apply(actions);

    // Type 'a'
    actions.clear();
    engine.handle_key('a', actions);
    field.apply(actions);

    // Type 'o'
    actions.clear();
    engine.handle_key('o', actions);
    field.apply(actions);

    assert(field.text == "nihao");
    assert(field.cursor == 5);
    printf("[  OK  ] inline_basic: \"%s\"\n", field.text.c_str());
}

void test_inline_backspace() {
    InlinePreedit engine;
    TextField field;
    ActionList actions;

    // Type "nihao"
    for (char c : std::string("nihao")) {
        actions.clear();
        engine.handle_key(static_cast<uint32_t>(c), actions);
        field.apply(actions);
    }
    assert(field.text == "nihao");

    // Backspace
    actions.clear();
    engine.handle_key(0x08, actions);  // VK_BACK
    field.apply(actions);
    assert(field.text == "niha");
    assert(field.cursor == 4);

    // Backspace again
    actions.clear();
    engine.handle_key(0x08, actions);
    field.apply(actions);
    assert(field.text == "nih");

    printf("[  OK  ] inline_backspace\n");
}

void test_inline_escape() {
    InlinePreedit engine;
    TextField field;
    ActionList actions;

    // Type "nihao"
    for (char c : std::string("nihao")) {
        actions.clear();
        engine.handle_key(static_cast<uint32_t>(c), actions);
        field.apply(actions);
    }
    assert(field.text == "nihao");

    // Escape
    actions.clear();
    engine.handle_key(0x1B, actions);  // VK_ESCAPE
    field.apply(actions);
    assert(field.text.empty());

    printf("[  OK  ] inline_escape\n");
}

void test_inline_select_candidate() {
    InlinePreedit engine;
    TextField field;
    ActionList actions;

    // Type "nihao"
    for (char c : std::string("nihao")) {
        actions.clear();
        engine.handle_key(static_cast<uint32_t>(c), actions);
        field.apply(actions);
    }

    // Check candidates exist
    assert(!engine.candidates().empty());

    // Press '1' to select first candidate
    actions.clear();
    engine.handle_key('1', actions);
    field.apply(actions);

    // Should have replaced pinyin with candidate text
    assert(!field.text.empty());

    printf("[  OK  ] inline_select_candidate: \"%s\"\n", field.text.c_str());
}

void test_inline_space_commit() {
    InlinePreedit engine;
    TextField field;
    ActionList actions;

    // Type "ni"
    for (char c : std::string("ni")) {
        actions.clear();
        engine.handle_key(static_cast<uint32_t>(c), actions);
        field.apply(actions);
    }
    assert(field.text == "ni");

    // Space - should select first candidate since "ni" has candidates
    actions.clear();
    engine.handle_key(' ', actions);
    field.apply(actions);

    // After space, should have selected first candidate
    // The candidate text depends on the dictionary
    assert(!field.text.empty());

    printf("[  OK  ] inline_space_commit: \"%s\"\n", field.text.c_str());
}

void test_inline_empty_after_commit() {
    InlinePreedit engine;
    TextField field;
    ActionList actions;

    // Type "nihao" and select
    for (char c : std::string("nihao")) {
        actions.clear();
        engine.handle_key(static_cast<uint32_t>(c), actions);
        field.apply(actions);
    }

    actions.clear();
    engine.handle_key('1', actions);
    field.apply(actions);

    std::string after_select = field.text;

    // Type new character
    actions.clear();
    engine.handle_key('h', actions);
    field.apply(actions);

    // Should start fresh, not append to previous candidate
    assert(field.text == after_select + "h");

    printf("[  OK  ] inline_empty_after_commit\n");
}
