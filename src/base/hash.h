// nian-ime-core/src/base/hash.h




#ifndef NIAN_BASE_HASH_H_
#define NIAN_BASE_HASH_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>



namespace nian::base {


uint32_t Fnv1a32(std::string_view data);


uint64_t Fnv1a64(std::string_view data);


uint64_t CombineHash(uint64_t a, uint64_t b);

} // namespace nian::base

#endif // NIAN_BASE_HASH_H_
