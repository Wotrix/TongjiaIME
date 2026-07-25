#ifndef NIAN_INPUT_LEXICON_RESOURCE_PROVIDER_H_
#define NIAN_INPUT_LEXICON_RESOURCE_PROVIDER_H_

#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>

namespace nian::input::lexicon {

struct MemoryView {
    const uint8_t* data = nullptr;
    size_t size = 0;
};

class ReadOnlyResource {
public:
    virtual ~ReadOnlyResource() = default;
    virtual MemoryView view() const = 0;
};

// Platform code owns file mapping and resource lifetime. The core receives
// only a validated read-only byte view through this boundary.
class IResourceProvider {
public:
    virtual ~IResourceProvider() = default;
    virtual std::shared_ptr<const ReadOnlyResource> Open(
        const std::string& resource_id) const = 0;
};

} // namespace nian::input::lexicon

#endif // NIAN_INPUT_LEXICON_RESOURCE_PROVIDER_H_
