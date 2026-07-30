#include "input/expression/expression_json.h"

#include <cerrno>
#include <cmath>
#include <cstdlib>
#include <limits>
#include <locale.h>
#include <sstream>
#include <utility>

namespace nian::input::expression::json {

namespace {

class Parser {
public:
    explicit Parser(const std::string& input) : input_(input) {}

    bool ParseDocument(Value* value, std::string* error) {
        SkipWhitespace();
        if (!ParseValue(value)) {
            *error = ErrorMessage();
            return false;
        }
        SkipWhitespace();
        if (position_ != input_.size()) {
            Fail("unexpected trailing data");
            *error = ErrorMessage();
            return false;
        }
        return true;
    }

private:
    bool ParseValue(Value* value) {
        if (position_ == input_.size()) {
            return Fail("expected JSON value");
        }

        switch (input_[position_]) {
        case 'n':
            return ParseLiteral("null", Value::Storage(nullptr), value);
        case 't':
            return ParseLiteral("true", Value::Storage(true), value);
        case 'f':
            return ParseLiteral("false", Value::Storage(false), value);
        case '"': {
            std::string string;
            if (!ParseString(&string)) {
                return false;
            }
            *value = Value(Value::Storage(std::move(string)));
            return true;
        }
        case '[':
            return ParseArray(value);
        case '{':
            return ParseObject(value);
        default:
            if (input_[position_] == '-' || IsDigit(input_[position_])) {
                return ParseNumber(value);
            }
            return Fail("expected JSON value");
        }
    }

    bool ParseLiteral(const char* literal, Value::Storage storage, Value* value) {
        const std::string_view expected(literal);
        if (input_.compare(position_, expected.size(), expected) != 0) {
            return Fail("invalid literal");
        }
        position_ += expected.size();
        *value = Value(std::move(storage));
        return true;
    }

    bool ParseArray(Value* value) {
        ++position_;
        SkipWhitespace();

        Value::Array array;
        if (Consume(']')) {
            *value = Value(Value::Storage(std::move(array)));
            return true;
        }

        while (true) {
            Value item;
            if (!ParseValue(&item)) {
                return false;
            }
            array.push_back(std::move(item));
            SkipWhitespace();
            if (Consume(']')) {
                *value = Value(Value::Storage(std::move(array)));
                return true;
            }
            if (!Consume(',')) {
                return Fail("expected ',' or ']' in array");
            }
            SkipWhitespace();
            if (position_ == input_.size() || input_[position_] == ']') {
                return Fail("expected JSON value after ',' in array");
            }
        }
    }

    bool ParseObject(Value* value) {
        ++position_;
        SkipWhitespace();

        Value::Object object;
        if (Consume('}')) {
            *value = Value(Value::Storage(std::move(object)));
            return true;
        }

        while (true) {
            if (position_ == input_.size() || input_[position_] != '"') {
                return Fail("expected string key in object");
            }

            std::string key;
            if (!ParseString(&key)) {
                return false;
            }
            SkipWhitespace();
            if (!Consume(':')) {
                return Fail("expected ':' after object key");
            }
            SkipWhitespace();

            Value item;
            if (!ParseValue(&item)) {
                return false;
            }
            const auto insertion = object.emplace(std::move(key), std::move(item));
            if (!insertion.second) {
                return Fail("duplicate object key");
            }

            SkipWhitespace();
            if (Consume('}')) {
                *value = Value(Value::Storage(std::move(object)));
                return true;
            }
            if (!Consume(',')) {
                return Fail("expected ',' or '}' in object");
            }
            SkipWhitespace();
            if (position_ == input_.size() || input_[position_] == '}') {
                return Fail("expected string key after ',' in object");
            }
        }
    }

    bool ParseString(std::string* string) {
        if (!Consume('"')) {
            return Fail("expected string");
        }

        string->clear();
        while (position_ != input_.size()) {
            const unsigned char byte = static_cast<unsigned char>(input_[position_]);
            if (byte == '"') {
                ++position_;
                return true;
            }
            if (byte == '\\') {
                ++position_;
                if (!ParseEscape(string)) {
                    return false;
                }
                continue;
            }
            if (byte < 0x20U) {
                return Fail("unescaped control character in string");
            }
            if (byte < 0x80U) {
                string->push_back(static_cast<char>(byte));
                ++position_;
                continue;
            }
            if (!AppendUtf8Sequence(string)) {
                return false;
            }
        }

        return Fail("unterminated string");
    }

    bool ParseEscape(std::string* string) {
        if (position_ == input_.size()) {
            return Fail("unterminated string escape");
        }

        const char escape = input_[position_++];
        switch (escape) {
        case '"': string->push_back('"'); return true;
        case '\\': string->push_back('\\'); return true;
        case '/': string->push_back('/'); return true;
        case 'b': string->push_back('\b'); return true;
        case 'f': string->push_back('\f'); return true;
        case 'n': string->push_back('\n'); return true;
        case 'r': string->push_back('\r'); return true;
        case 't': string->push_back('\t'); return true;
        case 'u': return ParseUnicodeEscape(string);
        default: return Fail("invalid string escape");
        }
    }

    bool ParseUnicodeEscape(std::string* string) {
        unsigned int code_point = 0;
        if (!ParseHexCodeUnit(&code_point)) {
            return false;
        }

        if (code_point >= 0xD800U && code_point <= 0xDBFFU) {
            if (position_ + 2U > input_.size() || input_[position_] != '\\' ||
                input_[position_ + 1U] != 'u') {
                return Fail("high surrogate must be followed by a low surrogate");
            }
            position_ += 2U;
            unsigned int low_surrogate = 0;
            if (!ParseHexCodeUnit(&low_surrogate)) {
                return false;
            }
            if (low_surrogate < 0xDC00U || low_surrogate > 0xDFFFU) {
                return Fail("invalid low surrogate");
            }
            code_point = 0x10000U + ((code_point - 0xD800U) << 10U) +
                (low_surrogate - 0xDC00U);
        } else if (code_point >= 0xDC00U && code_point <= 0xDFFFU) {
            return Fail("unexpected low surrogate");
        }

        AppendCodePoint(string, code_point);
        return true;
    }

    bool ParseHexCodeUnit(unsigned int* code_unit) {
        if (position_ + 4U > input_.size()) {
            return Fail("incomplete Unicode escape");
        }

        unsigned int value = 0;
        for (int index = 0; index < 4; ++index) {
            const unsigned int digit = HexValue(input_[position_++]);
            if (digit == kInvalidHex) {
                return Fail("invalid Unicode escape");
            }
            value = (value << 4U) | digit;
        }
        *code_unit = value;
        return true;
    }

    bool AppendUtf8Sequence(std::string* string) {
        const std::size_t start = position_;
        const unsigned char first = static_cast<unsigned char>(input_[position_]);
        std::size_t length = 0;
        unsigned int code_point = 0;
        unsigned int minimum_code_point = 0;

        if (first >= 0xC2U && first <= 0xDFU) {
            length = 2;
            code_point = first & 0x1FU;
            minimum_code_point = 0x80U;
        } else if (first >= 0xE0U && first <= 0xEFU) {
            length = 3;
            code_point = first & 0x0FU;
            minimum_code_point = 0x800U;
        } else if (first >= 0xF0U && first <= 0xF4U) {
            length = 4;
            code_point = first & 0x07U;
            minimum_code_point = 0x10000U;
        } else {
            return Fail("invalid UTF-8 in string");
        }

        if (position_ + length > input_.size()) {
            return Fail("incomplete UTF-8 sequence in string");
        }
        for (std::size_t index = 1; index < length; ++index) {
            const unsigned char byte = static_cast<unsigned char>(input_[position_ + index]);
            if ((byte & 0xC0U) != 0x80U) {
                return Fail("invalid UTF-8 continuation byte in string");
            }
            code_point = (code_point << 6U) | (byte & 0x3FU);
        }
        if (code_point < minimum_code_point || code_point > 0x10FFFFU ||
            (code_point >= 0xD800U && code_point <= 0xDFFFU)) {
            return Fail("invalid UTF-8 code point in string");
        }

        string->append(input_, start, length);
        position_ += length;
        return true;
    }

    static bool ConvertJsonNumber(const std::string& number, double* value) {
        char* end = nullptr;
        errno = 0;

#if defined(_WIN32)
        _locale_t numeric_locale = _create_locale(LC_NUMERIC, "C");
        if (numeric_locale == nullptr) {
            return false;
        }
        const double parsed = _strtod_l(number.c_str(), &end, numeric_locale);
        _free_locale(numeric_locale);
#elif defined(__APPLE__) || defined(__linux__) || defined(__unix__)
        locale_t numeric_locale = newlocale(LC_NUMERIC_MASK, "C", nullptr);
        if (numeric_locale == nullptr) {
            return false;
        }
        const double parsed = strtod_l(number.c_str(), &end, numeric_locale);
        freelocale(numeric_locale);
#else
#error "A C-locale numeric conversion implementation is required for this platform."
#endif

        if (end == number.c_str() ||
            static_cast<std::size_t>(end - number.c_str()) != number.size() ||
            errno == ERANGE || !std::isfinite(parsed)) {
            return false;
        }

        *value = parsed;
        return true;
    }

    bool ParseNumber(Value* value) {
        const std::size_t start = position_;
        if (Consume('-') && position_ == input_.size()) {
            return Fail("incomplete number");
        }

        if (Consume('0')) {
            if (position_ != input_.size() && IsDigit(input_[position_])) {
                return Fail("leading zero in number");
            }
        } else {
            if (position_ == input_.size() || !IsOneToNine(input_[position_])) {
                return Fail("invalid number");
            }
            do {
                ++position_;
            } while (position_ != input_.size() && IsDigit(input_[position_]));
        }

        if (Consume('.')) {
            if (position_ == input_.size() || !IsDigit(input_[position_])) {
                return Fail("fraction requires a digit");
            }
            do {
                ++position_;
            } while (position_ != input_.size() && IsDigit(input_[position_]));
        }

        if (position_ != input_.size() && (input_[position_] == 'e' || input_[position_] == 'E')) {
            ++position_;
            if (position_ != input_.size() && (input_[position_] == '+' || input_[position_] == '-')) {
                ++position_;
            }
            if (position_ == input_.size() || !IsDigit(input_[position_])) {
                return Fail("exponent requires a digit");
            }
            do {
                ++position_;
            } while (position_ != input_.size() && IsDigit(input_[position_]));
        }

        const std::string number = input_.substr(start, position_ - start);
        double parsed = 0.0;
        if (!ConvertJsonNumber(number, &parsed)) {
            return Fail("number is not finite");
        }

        *value = Value(Value::Storage(parsed));
        return true;
    }

    void SkipWhitespace() {
        while (position_ != input_.size()) {
            const char character = input_[position_];
            if (character != ' ' && character != '\t' && character != '\n' && character != '\r') {
                return;
            }
            ++position_;
        }
    }

    bool Consume(char expected) {
        if (position_ == input_.size() || input_[position_] != expected) {
            return false;
        }
        ++position_;
        return true;
    }

    bool Fail(const char* message) {
        if (error_.empty()) {
            error_ = message;
        }
        return false;
    }

    std::string ErrorMessage() const {
        std::ostringstream stream;
        stream << error_ << " at byte " << position_;
        return stream.str();
    }

    static bool IsDigit(char character) {
        return character >= '0' && character <= '9';
    }

    static bool IsOneToNine(char character) {
        return character >= '1' && character <= '9';
    }

    static unsigned int HexValue(char character) {
        if (character >= '0' && character <= '9') {
            return static_cast<unsigned int>(character - '0');
        }
        if (character >= 'a' && character <= 'f') {
            return static_cast<unsigned int>(character - 'a' + 10);
        }
        if (character >= 'A' && character <= 'F') {
            return static_cast<unsigned int>(character - 'A' + 10);
        }
        return kInvalidHex;
    }

    static void AppendCodePoint(std::string* string, unsigned int code_point) {
        if (code_point <= 0x7FU) {
            string->push_back(static_cast<char>(code_point));
        } else if (code_point <= 0x7FFU) {
            string->push_back(static_cast<char>(0xC0U | (code_point >> 6U)));
            string->push_back(static_cast<char>(0x80U | (code_point & 0x3FU)));
        } else if (code_point <= 0xFFFFU) {
            string->push_back(static_cast<char>(0xE0U | (code_point >> 12U)));
            string->push_back(static_cast<char>(0x80U | ((code_point >> 6U) & 0x3FU)));
            string->push_back(static_cast<char>(0x80U | (code_point & 0x3FU)));
        } else {
            string->push_back(static_cast<char>(0xF0U | (code_point >> 18U)));
            string->push_back(static_cast<char>(0x80U | ((code_point >> 12U) & 0x3FU)));
            string->push_back(static_cast<char>(0x80U | ((code_point >> 6U) & 0x3FU)));
            string->push_back(static_cast<char>(0x80U | (code_point & 0x3FU)));
        }
    }

    static constexpr unsigned int kInvalidHex = std::numeric_limits<unsigned int>::max();

    const std::string& input_;
    std::size_t position_ = 0;
    std::string error_;
};

} // namespace

Value::Value(Storage storage) : storage_(std::move(storage)) {}

bool Value::is_null() const {
    return std::holds_alternative<std::nullptr_t>(storage_);
}

bool Value::is_bool() const {
    return std::holds_alternative<bool>(storage_);
}

bool Value::is_number() const {
    return std::holds_alternative<double>(storage_);
}

bool Value::is_string() const {
    return std::holds_alternative<std::string>(storage_);
}

bool Value::is_array() const {
    return std::holds_alternative<Array>(storage_);
}

bool Value::is_object() const {
    return std::holds_alternative<Object>(storage_);
}

bool Value::as_bool() const {
    return std::get<bool>(storage_);
}

double Value::as_number() const {
    return std::get<double>(storage_);
}

const std::string& Value::as_string() const {
    return std::get<std::string>(storage_);
}

const Value::Array& Value::as_array() const {
    return std::get<Array>(storage_);
}

const Value::Object& Value::as_object() const {
    return std::get<Object>(storage_);
}

const Value* Value::Find(std::string_view key) const {
    if (!is_object()) {
        return nullptr;
    }

    const Object& object = as_object();
    const auto iterator = object.find(key);
    return iterator == object.end() ? nullptr : &iterator->second;
}

bool Parse(const std::string& input, Value* value, std::string* error) {
    if (error != nullptr) {
        error->clear();
    }
    if (value == nullptr) {
        if (error != nullptr) {
            *error = "output value must not be null";
        }
        return false;
    }

    Parser parser(input);
    std::string parser_error;
    if (!parser.ParseDocument(value, &parser_error)) {
        if (error != nullptr) {
            *error = std::move(parser_error);
        }
        return false;
    }
    return true;
}

} // namespace nian::input::expression::json
