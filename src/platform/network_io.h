// nian-ime-core/src/platform/network_io.h





#ifndef NIAN_PLATFORM_NETWORK_IO_H_
#define NIAN_PLATFORM_NETWORK_IO_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"


namespace nian::platform {

    using base::Status;





using HttpResponseCallback = void(*)(int status_code, const uint8_t* body, size_t body_len, void* user_data);





using HttpStreamCallback = void(*)(const uint8_t* chunk, size_t chunk_len, bool is_final, void* user_data);


class INetworkIO {
public:
    virtual ~INetworkIO() = default;


    // url: UTF-8 URL





    virtual StatusHttpPost(
        const char* url, size_t url_len,
        const char* headers, size_t headers_len,
        const uint8_t* body, size_t body_len,
        HttpResponseCallback callback,
        void* user_data
    ) = 0;


    virtual StatusHttpPostStream(
        const char* url, size_t url_len,
        const char* headers, size_t headers_len,
        const uint8_t* body, size_t body_len,
        HttpStreamCallback callback,
        void* user_data
    ) = 0;


    virtual void Cancel() = 0;
};


void SetNetworkIO(INetworkIO* instance);


INetworkIO* GetNetworkIO();

} // namespace nian::platform

#endif // NIAN_PLATFORM_NETWORK_IO_H_
