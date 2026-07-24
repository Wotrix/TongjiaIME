// nian-ime-core/src/input/lexicon/loader.cpp
// Text-based dictionary file loader

#include "input/lexicon/loader.h"
#include <cctype>
#include <cstdlib>
#include <fstream>
#include <sstream>

namespace nian::input::lexicon {

LoadResult load_text_dict(const std::string& filepath) {
    LoadResult result;

    std::ifstream file(filepath);
    if (!file.is_open()) {
        result.errors.push_back("Cannot open file: " + filepath);
        return result;
    }

    std::string line;
    size_t line_no = 0;

    while (std::getline(file, line)) {
        ++line_no;

        // Trim trailing \r for Windows line endings
        if (!line.empty() && line.back() == '\r') {
            line.pop_back();
        }

        // Skip empty lines and comments
        if (line.empty() || line[0] == '#') {
            continue;
        }

        ++result.lines_loaded;

        // Tokenize by whitespace
        std::istringstream iss(line);
        std::vector<std::string> tokens;
        std::string token;
        while (iss >> token) {
            tokens.push_back(token);
        }

        // Need at least 3 tokens: word + pinyin + frequency
        // Actually: word + 1 syllable + frequency = 3 min
        if (tokens.size() < 3) {
            ++result.lines_skipped;
            result.errors.push_back("Line " + std::to_string(line_no) +
                                    ": too few tokens (" + std::to_string(tokens.size()) + ")");
            continue;
        }

        // Parse frequency (last token)
        uint32_t frequency = 0;
        try {
            frequency = static_cast<uint32_t>(std::stoul(tokens.back()));
        } catch (...) {
            ++result.lines_skipped;
            result.errors.push_back("Line " + std::to_string(line_no) +
                                    ": invalid frequency '" + tokens.back() + "'");
            continue;
        }

        // First token is the Chinese word
        std::string word = tokens[0];

        // Middle tokens are pinyin syllables
        std::vector<std::string> pinyin_list;
        for (size_t i = 1; i < tokens.size() - 1; ++i) {
            pinyin_list.push_back(tokens[i]);
        }

        result.entries.emplace_back(std::move(word), std::move(pinyin_list), frequency);
    }

    return result;
}

} // namespace nian::input::lexicon
