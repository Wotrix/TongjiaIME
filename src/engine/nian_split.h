// nian-ime-core/src/engine/nian_split.h



#ifndef NIAN_ENGINE_NIAN_SPLIT_H_
#define NIAN_ENGINE_NIAN_SPLIT_H_

#include <string>
#include <unordered_set>
#include <vector>

namespace nian::engine {

using Segments = std::vector<std::string>;


const std::vector<std::string>& intact_pinyin_list();


const std::unordered_set<std::string>& intact_pinyin_set();


const std::unordered_set<std::string>& prefix_pinyin_set();


std::vector<std::string> cut_greedy(const std::string& pinyin, bool intact_only);



std::vector<std::string> cut_min_segments(const std::string& pinyin, bool intact_only);


bool is_complete_pinyin(const std::string& pinyin);


std::vector<Segments> segment(const std::string& pinyin);

} // namespace nian::engine

#endif // NIAN_ENGINE_NIAN_SPLIT_H_
