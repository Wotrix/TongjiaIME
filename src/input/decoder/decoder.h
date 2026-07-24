// nian-ime-core/src/input/decoder/decoder.h
// Main decoder interface

#ifndef NIAN_INPUT_DECODER_DECODER_H_
#define NIAN_INPUT_DECODER_DECODER_H_

#include "engine/nian_dict.h"
#include "input/decoder/dag.h"
#include "input/decoder/viterbi.h"
#include "input/decoder/path.h"
#include <memory>
#include <string>
#include <vector>

namespace nian::input::decoder {

// Result of decoding
struct DecodeResult {
    std::string sentence;               // Best sentence (e.g., "我爱北京")
    std::string segmentation;           // Pinyin segmentation (e.g., "wo'ai'bei'jing")
    std::vector<Path> paths;            // Top-K candidate paths
};

class NianDecoder {
public:
    explicit NianDecoder(engine::IDict& dict);

    // Main decode interface
    // Input: pinyin string (e.g., "woaibeijing")
    // Output: DecodeResult with best sentence and alternatives
    DecodeResult decode(const std::string& pinyin, size_t top_k = 5);

    // Get the dictionary reference
    engine::IDict& dict() const { return dict_; }

private:
    engine::IDict& dict_;
};

} // namespace nian::input::decoder

#endif // NIAN_INPUT_DECODER_DECODER_H_
