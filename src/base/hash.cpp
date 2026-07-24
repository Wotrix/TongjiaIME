// nian-ime-core/src/base/hash.cpp
#include "base/hash.h"

namespace nian::base {

uint32_t Fnv1a32(std::string_view data) {
    uint32_t hash = 2166136261u;
    for (char c : data) {
        hash ^= static_cast<uint8_t>(c);
        hash *= 16777619u;
    }
    return hash;
}

uint64_t Fnv1a64(std::string_view data) {
    uint64_t hash = 14695981039346656037ull;
    for (char c : data) {
        hash ^= static_cast<uint8_t>(c);
        hash *= 1099511628211ull;
    }
    return hash;
}

uint64_t CombineHash(uint64_t a, uint64_t b) {
    return a ^ (b + 0x9e3779b9 + (a << 6) + (a >> 2));
}

} // namespace nian::base
