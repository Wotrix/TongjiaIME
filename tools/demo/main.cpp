#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <iostream>
#include <limits>
#include <memory>
#include <string>
#include <vector>

#include "core/engine.h"
#include "core/session.h"
#include "input/context.h"
#include "input/lexicon/resource_provider.h"

#ifdef _WIN32
#include <windows.h>
#endif

namespace {

#ifdef _WIN32
std::wstring Utf8ToWidePath(const std::string& path) {
    if (path.empty() || path.size() > static_cast<size_t>((std::numeric_limits<int>::max)())) {
        return {};
    }

    const int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path.data(),
                                           static_cast<int>(path.size()), nullptr, 0);
    if (length <= 0) {
        return {};
    }

    std::wstring wide_path(static_cast<size_t>(length), L'\0');
    if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path.data(),
                            static_cast<int>(path.size()), wide_path.data(), length) != length) {
        return {};
    }
    return wide_path;
}
#endif

class FileResource final : public nian::input::lexicon::ReadOnlyResource {
public:
    explicit FileResource(const std::string& path) {
#ifdef _WIN32
        const std::wstring wide_path = Utf8ToWidePath(path);
        if (wide_path.empty()) {
            return;
        }
        file_ = CreateFileW(wide_path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr,
                            OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
        if (file_ == INVALID_HANDLE_VALUE) {
            file_ = nullptr;
            return;
        }
        LARGE_INTEGER size;
        if (!GetFileSizeEx(file_, &size) || size.QuadPart <= 0 ||
            static_cast<unsigned long long>(size.QuadPart) > SIZE_MAX) {
            CloseHandle(file_);
            file_ = nullptr;
            return;
        }
        mapping_ = CreateFileMappingA(file_, nullptr, PAGE_READONLY, 0, 0, nullptr);
        if (mapping_ == nullptr) {
            CloseHandle(file_);
            file_ = nullptr;
            return;
        }
        data_ = static_cast<const uint8_t*>(MapViewOfFile(mapping_, FILE_MAP_READ, 0, 0, 0));
        if (data_ == nullptr) {
            CloseHandle(mapping_);
            CloseHandle(file_);
            mapping_ = nullptr;
            file_ = nullptr;
            return;
        }
        size_ = static_cast<size_t>(size.QuadPart);
#else
        std::ifstream input(path, std::ios::binary | std::ios::ate);
        if (!input) {
            return;
        }
        const std::streamsize file_size = input.tellg();
        if (file_size <= 0) {
            return;
        }
        input.seekg(0);
        bytes_.resize(static_cast<size_t>(file_size));
        if (!input.read(reinterpret_cast<char*>(bytes_.data()), file_size)) {
            bytes_.clear();
            return;
        }
        data_ = bytes_.data();
        size_ = bytes_.size();
#endif
    }

    ~FileResource() override {
#ifdef _WIN32
        if (data_ != nullptr) {
            UnmapViewOfFile(data_);
        }
        if (mapping_ != nullptr) {
            CloseHandle(mapping_);
        }
        if (file_ != nullptr) {
            CloseHandle(file_);
        }
#endif
    }

    nian::input::lexicon::MemoryView view() const override {
        return {data_, size_};
    }

private:
#ifdef _WIN32
    HANDLE file_ = nullptr;
    HANDLE mapping_ = nullptr;
#else
    std::vector<uint8_t> bytes_;
#endif
    const uint8_t* data_ = nullptr;
    size_t size_ = 0;
};

class FileResourceProvider final : public nian::input::lexicon::IResourceProvider {
public:
    std::shared_ptr<const nian::input::lexicon::ReadOnlyResource> Open(
        const std::string& resource_id) const override {
        auto resource = std::make_shared<FileResource>(resource_id);
        return resource->view().data == nullptr ? nullptr : resource;
    }
};

} // namespace

int main(int argc, char* argv[]) {
    std::printf("NianIME CLI Demo\n");
    std::printf("===============\n\n");

    nian::core::EngineConfig config;
    config.enable_ai = false;
    config.enable_voice = false;
    if (argc > 1) {
        config.dictionary_resource_provider = std::make_shared<FileResourceProvider>();
        for (int index = 1; index < argc; ++index) {
            config.static_dictionary_resources.emplace_back(argv[index]);
        }
        std::printf("Loading ndict resources:\n");
        for (const std::string& resource : config.static_dictionary_resources) {
            std::printf("  %s\n", resource.c_str());
        }
    } else {
        std::printf("Using embedded dictionary. Pass core.ndict [tech.ndict] for production data.\n");
    }

    nian::core::Engine* engine = nian::core::Engine::GetInstance();
    if (engine->Init(config) != nian::base::kOk) {
        std::fprintf(stderr, "FATAL: Engine::Init failed.\n");
        return 1;
    }

    // Step 2 -- create a session backed by the initialized engine.
    nian::core::Session session(*engine);
    if (session.Init() != nian::base::kOk) {
        std::fprintf(stderr, "FATAL: Session::Init failed.\n");
        engine->Shutdown();
        return 1;
    }

    // Step 3 -- interactive loop.
    std::printf("Type pinyin (a-z), Backspace to delete, Enter to commit, q to quit.\n\n");

    std::string line;
    std::string composition;
    std::vector<nian::input::Candidate> candidates;
    bool running = true;

    while (running) {
        std::printf("> ");
        std::fflush(stdout);

        if (!std::getline(std::cin, line)) break;

        for (char ch : line) {
            if (ch == 'q' || ch == 'Q') {
                running = false;
                break;
            }

            uint32_t keycode = static_cast<uint32_t>(static_cast<unsigned char>(ch));

            if (ch == '\r' || ch == '\n') {
                if (!candidates.empty() && !composition.empty()) {
                    if (session.CommitCandidate(0) == nian::base::kOk) {
                        std::printf("  committed: %s\n", composition.c_str());
                    }
                }
                composition.clear();
                candidates.clear();
                continue;
            }

            if (session.HandleKey(keycode, 0, composition, candidates)
                == nian::base::kOk) {
                if (composition.empty()) {
                    std::printf("  (empty)\n");
                } else {
                    std::printf("  [%s]\n", composition.c_str());
                    if (!candidates.empty()) {
                        int idx = 1;
                        for (const auto& c : candidates) {
                            std::printf("    %d. %s\n", idx++, c.text.c_str());
                        }
                    }
                }
            }
        }
    }

    engine->Shutdown();
    std::printf("\nGoodbye.\n");
    return 0;
}
