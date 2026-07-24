// nian-ime-core/src/platform/memory.h




#ifndef NIAN_PLATFORM_MEMORY_H_
#define NIAN_PLATFORM_MEMORY_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"

namespace nian::platform {


class IAllocator {
public:
    virtual ~IAllocator() = default;


    virtual void* Allocate(size_t size) = 0;


    virtual void* Reallocate(void* ptr, size_t old_size, size_t new_size) = 0;


    virtual void Free(void* ptr, size_t size) = 0;
};


void SetAllocator(IAllocator* instance);


IAllocator* GetAllocator();

} // namespace nian::platform

#endif // NIAN_PLATFORM_MEMORY_H_
