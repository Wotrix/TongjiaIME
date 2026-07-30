#ifndef NIAN_INPUT_EXPRESSION_EXPRESSION_JSON_H_
#define NIAN_INPUT_EXPRESSION_EXPRESSION_JSON_H_

#include <cstddef>
#include <map>
#include <string>
#include <string_view>
#include <variant>
#include <vector>

namespace nian::input::expression::json {

class Value {
public:
    using Array = std::vector<Value>;
    using Object = std::map<std::string, Value, std::less<>>;
    using Storage = std::variant<std::nullptr_t, bool, double, std::string, Array, Object>;

    Value() = default;
    explicit Value(Storage storage);

    bool is_null() const;
    bool is_bool() const;
    bool is_number() const;
    bool is_string() const;
    bool is_array() const;
    bool is_object() const;

    bool as_bool() const;
    double as_number() const;
    const std::string& as_string() const;
    const Array& as_array() const;
    const Object& as_object() const;
    const Value* Find(std::string_view key) const;

private:
    Storage storage_ = nullptr;
};

bool Parse(const std::string& input, Value* value, std::string* error);

} // namespace nian::input::expression::json

#endif
