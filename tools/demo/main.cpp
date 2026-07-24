#include <cstdio>
#include <cstdlib>
#include <iostream>
#include <string>
#include <vector>

#include "core/engine.h"
#include "core/session.h"
#include "input/context.h"

int main() {
    std::printf("NianIME CLI Demo\n");
    std::printf("===============\n\n");

    // Step 1 -- initialize the engine with the embedded dictionary.
    nian::core::EngineConfig config;
    config.dict_path.clear();
    config.enable_ai = false;
    config.enable_voice = false;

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