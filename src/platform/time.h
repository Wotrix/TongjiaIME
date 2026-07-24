// nian-ime-core/src/platform/time.h




#ifndef NIAN_PLATFORM_TIME_H_
#define NIAN_PLATFORM_TIME_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>



namespace nian::platform {


class ITimeSource {
public:
    virtual ~ITimeSource() = default;


    virtual uint64_t NowMillis() = 0;


    virtual uint64_t NowMicros() = 0;
};


void SetTimeSource(ITimeSource* instance);


ITimeSource* GetTimeSource();

} // namespace nian::platform

#endif // NIAN_PLATFORM_TIME_H_
