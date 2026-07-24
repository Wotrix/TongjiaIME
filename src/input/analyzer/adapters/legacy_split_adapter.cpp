#include "input/analyzer/adapters/legacy_split_adapter.h"

#include <string>

namespace nian::input::analyzer {

const std::vector<std::string>& LegacySplitAdapter::syllables() const {
    return nian::engine::intact_pinyin_list();
}

bool LegacySplitAdapter::is_complete(std::string_view text) const {
    const std::string value(text);
    return nian::engine::intact_pinyin_set().find(value) !=
           nian::engine::intact_pinyin_set().end();
}

bool LegacySplitAdapter::is_prefix(std::string_view text) const {
    const std::string value(text);
    return nian::engine::prefix_pinyin_set().find(value) !=
           nian::engine::prefix_pinyin_set().end();
}

std::vector<std::string> LegacySplitAdapter::best_path(std::string_view text,
                                                        bool intact_only) const {
    return nian::engine::cut_min_segments(std::string(text), intact_only);
}

std::vector<nian::engine::Segments> LegacySplitAdapter::explicit_segments(
    std::string_view text) const {
    return nian::engine::segment(std::string(text));
}

} // namespace nian::input::analyzer
