#include "input/expression/expression_json.h"

#include <cassert>
#include <clocale>
#include <cstdio>
#include <cstring>
#include <string>

namespace {

using nian::input::expression::json::Parse;
using nian::input::expression::json::Value;

void ExpectRejected(const std::string& input) {
    Value value;
    std::string error;
    assert(!Parse(input, &value, &error));
    assert(!error.empty());
}

class NumericLocaleGuard {
public:
    NumericLocaleGuard() {
        const char* current = std::setlocale(LC_NUMERIC, nullptr);
        if (current != nullptr) {
            saved_locale_ = current;
        }
    }

    ~NumericLocaleGuard() {
        if (!saved_locale_.empty()) {
            std::setlocale(LC_NUMERIC, saved_locale_.c_str());
        }
    }

private:
    std::string saved_locale_;
};

bool SetInstalledNonCDecimalLocale() {
    static const char* const kCandidates[] = {
        "German_Germany.1252", "de-DE", "de_DE.UTF-8",
        "French_France.1252", "fr-FR", "fr_FR.UTF-8",
        "Italian_Italy.1252", "it-IT", "it_IT.UTF-8",
        "Russian_Russia.1251", "ru-RU", "ru_RU.UTF-8",
    };

    for (const char* candidate : kCandidates) {
        if (std::setlocale(LC_NUMERIC, candidate) == nullptr) {
            continue;
        }
        const lconv* numeric = std::localeconv();
        if (numeric != nullptr && numeric->decimal_point != nullptr &&
            std::strcmp(numeric->decimal_point, ".") != 0) {
            return true;
        }
    }
    return false;
}

void test_expression_json_parses_schema_values() {
    Value value;
    std::string error;
    assert(Parse(
        R"({"version":1,"name":"success","enabled":true,"items":["完成",2]})",
        &value, &error));
    assert(value.is_object());
    assert(value.Find("version")->as_number() == 1.0);
    assert(value.Find("name")->as_string() == "success");
    assert(value.Find("enabled")->as_bool());
    assert(value.Find("items")->as_array().size() == 2);
    std::printf("[  OK  ] expression_json_parses_schema_values\n");
}

void test_expression_json_rejects_object_and_delimiter_errors() {
    ExpectRejected(R"({"duplicate":1,"duplicate":2})");
    ExpectRejected(R"({"missing_colon" 1})");
    ExpectRejected(R"({"missing_comma":1 "next":2})");
    ExpectRejected(R"({"trailing_comma":1,})");
    ExpectRejected("[1 2]");
    ExpectRejected("[1,]");
    std::printf("[  OK  ] expression_json_rejects_object_and_delimiter_errors\n");
}

void test_expression_json_rejects_trailing_data() {
    Value value;
    std::string error;
    assert(!Parse("{} trailing", &value, &error));
    assert(!error.empty());
    std::printf("[  OK  ] expression_json_rejects_trailing_data\n");
}

void test_expression_json_rejects_invalid_numbers() {
    ExpectRejected("");
    ExpectRejected("-");
    ExpectRejected("01");
    ExpectRejected("1.");
    ExpectRejected("1e");
    ExpectRejected("1e+");
    ExpectRejected("1e309");
    ExpectRejected("-1e309");
    std::printf("[  OK  ] expression_json_rejects_invalid_numbers\n");
}

void test_expression_json_rejects_invalid_string_encoding() {
    ExpectRejected(R"("\x")");
    ExpectRejected(R"("\u12G4")");
    ExpectRejected(std::string("\"line\nbreak\""));
    ExpectRejected(std::string("\"") + static_cast<char>(0xC0) + "\"");
    ExpectRejected(std::string("\"") + static_cast<char>(0xE2) +
                   static_cast<char>(0x28) + static_cast<char>(0xA1) + "\"");
    std::printf("[  OK  ] expression_json_rejects_invalid_string_encoding\n");
}

void test_expression_json_handles_utf16_surrogates() {
    Value value;
    std::string error;
    assert(Parse(R"("\uD83D\uDE00")", &value, &error));
    assert(value.is_string());
    assert(value.as_string() == std::string("\xF0\x9F\x98\x80"));

    ExpectRejected(R"("\uD83D")");
    ExpectRejected(R"("\uD83D\u0041")");
    ExpectRejected(R"("\uDE00")");
    std::printf("[  OK  ] expression_json_handles_utf16_surrogates\n");
}

void test_expression_json_requires_output_value() {
    std::string error;
    assert(!Parse("null", nullptr, &error));
    assert(!error.empty());
    std::printf("[  OK  ] expression_json_requires_output_value\n");
}

void test_expression_json_parses_json_decimal_independently_of_numeric_locale() {
    {
        Value value;
        std::string error;
        assert(Parse("1.5", &value, &error));
        assert(value.is_number());
        assert(value.as_number() == 1.5);
    }

    NumericLocaleGuard locale_guard;
    if (SetInstalledNonCDecimalLocale()) {
        Value value;
        std::string error;
        assert(Parse("1.5", &value, &error));
        assert(value.is_number());
        assert(value.as_number() == 1.5);
        std::printf("[  OK  ] expression_json_parses_json_decimal_under_non_c_locale\n");
        return;
    }

    std::printf("[ SKIP ] no installed non-C LC_NUMERIC locale; direct 1.5 parsing verified\n");
}

} // namespace

int main() {
    test_expression_json_parses_schema_values();
    test_expression_json_rejects_object_and_delimiter_errors();
    test_expression_json_rejects_trailing_data();
    test_expression_json_rejects_invalid_numbers();
    test_expression_json_rejects_invalid_string_encoding();
    test_expression_json_handles_utf16_surrogates();
    test_expression_json_requires_output_value();
    test_expression_json_parses_json_decimal_independently_of_numeric_locale();
    return 0;
}
