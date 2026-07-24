// nian-ime-core/src/platform/threading.h





#ifndef NIAN_PLATFORM_THREADING_H_
#define NIAN_PLATFORM_THREADING_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"


namespace nian::platform {

    using base::Status;


using TaskCallback = void(*)(void* user_data);


using TimerCallback = void(*)(void* user_data);


class IThreading {
public:
    virtual ~IThreading() = default;


    virtual Status PostTask(TaskCallback callback, void* user_data) = 0;




    virtual uint64_t PostDelayedTask(uint64_t delay_ms, TimerCallback callback, void* user_data) = 0;


    virtual void CancelTimer(uint64_t timer_id) = 0;


    virtual uint64_t GetTimeMillis() = 0;
};


void SetThreading(IThreading* instance);


IThreading* GetThreading();

} // namespace nian::platform

#endif // NIAN_PLATFORM_THREADING_H_
