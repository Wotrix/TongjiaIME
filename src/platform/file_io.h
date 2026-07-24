// nian-ime-core/src/platform/file_io.h





#ifndef NIAN_PLATFORM_FILE_IO_H_
#define NIAN_PLATFORM_FILE_IO_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"


namespace nian::platform {

    using base::Status;



using FileReadCallback = void(*)(const uint8_t* data, size_t len, void* user_data);


class IFileIO {
public:
    virtual ~IFileIO() = default;





    virtual Status ReadAll(
        const char* path,
        size_t path_len,
        uint8_t** out_data,
        size_t* out_len
    ) = 0;


    virtual Status WriteAll(
        const char* path,
        size_t path_len,
        const uint8_t* data,
        size_t len
    ) = 0;


    virtual bool Exists(const char* path, size_t path_len) = 0;


    virtual void FreeBuffer(uint8_t* data) = 0;
};


void SetFileIO(IFileIO* instance);


IFileIO* GetFileIO();

} // namespace nian::platform

#endif // NIAN_PLATFORM_FILE_IO_H_
