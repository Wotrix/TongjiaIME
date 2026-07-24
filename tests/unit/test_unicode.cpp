// nian-ime-core/tests/unit/test_unicode.cpp
// Disable C4819 for this file because it contains UTF-8 test data
#ifdef _MSC_VER
#pragma warning(disable: 4819)
#endif

#include "base/unicode.h"
#include "base/hash.h"
#include <cstdio>
#include <cassert>

using namespace nian::base;

void test_utf8_length_ascii() {
    assert(Utf8Length("hello") == 5);
    printf("[  OK  ] utf8_length_ascii\n");
}

void test_utf8_length_chinese() {
    assert(Utf8Length("你好") == 2);
    printf("[  OK  ] utf8_length_chinese\n");
}

void test_utf8_length_mixed() {
    assert(Utf8Length("a你b好c") == 5);
    printf("[  OK  ] utf8_length_mixed\n");
}

void test_utf8_length_empty() {
    assert(Utf8Length("") == 0);
    printf("[  OK  ] utf8_length_empty\n");
}

void test_fnv1a32_consistency() {
    auto h1 = Fnv1a32("hello");
    auto h2 = Fnv1a32("hello");
    assert(h1 == h2);
    printf("[  OK  ] fnv1a32_consistency\n");
}

void test_fnv1a32_different() {
    auto h1 = Fnv1a32("hello");
    auto h2 = Fnv1a32("world");
    assert(h1 != h2);
    printf("[  OK  ] fnv1a32_different\n");
}
