// nian-ime-core/tests/unit/test_pinyin.cpp
#include "input/pinyin/engine.h"
#include <cstdio>
#include <cassert>
#include <cstring>

using namespace nian::input::pinyin;

void test_pinyin_engine_basic_input() {
    auto* engine = CreatePinyinEngine(PinyinScheme::Quanpin);
    engine->HandleKey('n', 'n');
    engine->HandleKey('i', 'i');
    auto pinyin = engine->GetPinyinString();
    assert(strcmp(pinyin.data(), "ni") == 0);
    DestroyPinyinEngine(engine);
    printf("[  OK  ] pinyin_engine_basic_input\n");
}

void test_pinyin_engine_backspace() {
    auto* engine = CreatePinyinEngine(PinyinScheme::Quanpin);
    engine->HandleKey('n', 'n');
    engine->HandleKey('i', 'i');
    engine->Backspace();
    auto pinyin = engine->GetPinyinString();
    assert(strcmp(pinyin.data(), "n") == 0);
    DestroyPinyinEngine(engine);
    printf("[  OK  ] pinyin_engine_backspace\n");
}

void test_pinyin_engine_clear() {
    auto* engine = CreatePinyinEngine(PinyinScheme::Quanpin);
    engine->HandleKey('n', 'n');
    engine->HandleKey('i', 'i');
    engine->Clear();
    auto pinyin = engine->GetPinyinString();
    assert(strcmp(pinyin.data(), "") == 0);
    DestroyPinyinEngine(engine);
    printf("[  OK  ] pinyin_engine_clear\n");
}
