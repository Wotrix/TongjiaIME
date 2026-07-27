#include "input/language/language_model.h"
#include "input/language/ngram_model.h"
#include "input/ranker/candidate_score.h"
#include "input/ranker/ranker.h"
#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <sstream>
#include <string>
#include <vector>
using LanguageContext = nian::input::language::LanguageContext;
using MemoryView = nian::input::lexicon::MemoryView;
using Candidate = nian::input::ranker::Candidate;
using RankingWeights = nian::input::ranker::RankingWeights;
namespace {
std::vector<uint8_t> read_file(const char* path) {
    std::ifstream stream(path, std::ios::binary | std::ios::ate);
    if (!stream) { std::cerr << "error: cannot open " << path << "\n"; std::exit(1); }
    auto size = static_cast<size_t>(stream.tellg());
    std::vector<uint8_t> buffer(size);
    stream.seekg(0);
    stream.read(reinterpret_cast<char*>(buffer.data()), static_cast<std::streamsize>(size));
    return buffer;
}
std::vector<std::string> split(const std::string& text, char delim) {
    std::vector<std::string> parts;
    std::istringstream stream(text);
    std::string part;
    while (std::getline(stream, part, delim)) { if (!part.empty()) parts.push_back(part); }
    return parts;
}
struct TsvCase {
    std::string case_id;
    std::vector<std::string> context_words;
    std::vector<Candidate> candidates;
    std::string expected_default_best;
    std::string expected_lm_best;
    std::string actual_default_best;
    std::string actual_lm_best;
};
std::vector<TsvCase> parse_tsv(const char* path) {
    std::ifstream stream(path);
    if (!stream) { std::cerr << "error: cannot open " << path << "\n"; std::exit(1); }
    std::string line;
    std::getline(stream, line);
    std::vector<TsvCase> cases;
    TsvCase* current = nullptr;
    while (std::getline(stream, line)) {
        if (line.empty() || line[0] == '#') continue;
        auto cols = split(line, '\t');
        if (cols.size() < 8) continue;
        Candidate c;
        c.word = cols[2];
        c.words = split(cols[3], ' ');
        c.frequency = static_cast<uint32_t>(std::stoul(cols[4]));
        c.path_score = std::stod(cols[5]);
        if (current == nullptr || current->case_id != cols[0]) {
            TsvCase tc;
            tc.case_id = cols[0];
            tc.context_words = cols[1].empty() ? std::vector<std::string>{} : split(cols[1], ' ');
            tc.expected_default_best = cols[6];
            tc.expected_lm_best = cols[7];
            cases.push_back(std::move(tc));
            current = &cases.back();
        }
        current->candidates.push_back(std::move(c));
    }
    return cases;
}
std::string escape_json(const std::string& raw) {
    std::string out;
    out.reserve(raw.size() + 2);
    for (char ch : raw) {
        switch (ch) {
            case '"':  out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\n': out += "\\n";  break;
            case '\r': out += "\\r";  break;
            case '\t': out += "\\t";  break;
            default:   out += ch;     break;
        }
    }
    return out;
}
void write_json(const std::vector<TsvCase>& parsed,
                const std::string& model_path,
                size_t model_size,
                size_t vocab_count,
                size_t uni_count,
                size_t bi_count,
                size_t tri_count,
                const std::string& report_path) {
    std::ostringstream json;
    json << "{\n";
    json << "  \"report_version\": 1,\n";
    json << "  \"task\": \"runtime_ranking_eval\",\n";
    json << "  \"model\": {\n";
    json << "    \"path\": \"" << escape_json(model_path) << "\",\n";
    json << "    \"size_bytes\": " << model_size << ",\n";
    json << "    \"vocabulary_count\": " << vocab_count << ",\n";
    json << "    \"unigram_count\": " << uni_count << ",\n";
    json << "    \"bigram_count\": " << bi_count << ",\n";
    json << "    \"trigram_count\": " << tri_count << "\n";
    json << "  },\n";
    json << "  \"cases\": [\n";
    for (size_t ci = 0; ci < parsed.size(); ++ci) {
        const auto& tc = parsed[ci];
        json << "    {\n";
        json << "      \"case_id\": \"" << escape_json(tc.case_id) << "\",\n";
        json << "      \"context\": [";
        for (size_t wi = 0; wi < tc.context_words.size(); ++wi) {
            if (wi) json << ", ";
            json << "\"" << escape_json(tc.context_words[wi]) << "\"";
        }
        json << "],\n";
        json << "      \"expected_default_best\": \"" << escape_json(tc.expected_default_best) << "\",\n";
        json << "      \"actual_default_best\": \"" << escape_json(tc.actual_default_best) << "\",\n";
        json << "      \"expected_lm_best\": \"" << escape_json(tc.expected_lm_best) << "\",\n";
        json << "      \"actual_lm_best\": \"" << escape_json(tc.actual_lm_best) << "\",\n";
        bool default_ok = tc.actual_default_best == tc.expected_default_best;
        json << "      \"default_matches_expected\": " << (default_ok ? "true" : "false") << ",\n";
        bool lm_ok = tc.actual_lm_best == tc.expected_lm_best;
        json << "      \"lm_matches_expected\": " << (lm_ok ? "true" : "false") << "\n";
        json << "    }";
        if (ci + 1 < parsed.size()) json << ",";
        json << "\n";
    }
    json << "  ]\n";
    json << "}\n";
    std::ofstream out(report_path);
    out << json.str();
}
} // namespace
int main(int argc, char* argv[]) {
    std::string model_path, cases_path, output_path;
    for (int i = 1; i < argc; ++i) {
        std::string arg = argv[i];
        if (arg == "--model" && i + 1 < argc) model_path = argv[++i];
        else if (arg == "--cases" && i + 1 < argc) cases_path = argv[++i];
        else if (arg == "--output" && i + 1 < argc) output_path = argv[++i];
    }
    if (model_path.empty() || cases_path.empty() || output_path.empty()) {
        std::cerr << "usage: nian_ngram_runtime_eval --model <model.ngram> --cases <ranking.tsv> --output <report.json>\n";
        return 1;
    }
    auto model_data = read_file(model_path.c_str());
    MemoryView view{model_data.data(), model_data.size()};
    nian::input::language::NgramModel lm;
    if (!lm.Load(view)) { std::cerr << "error: failed to load ngram model\n"; return 1; }
    auto& hdr = *reinterpret_cast<const nian::input::language::NgramHeader*>(model_data.data());
    auto cases = parse_tsv(cases_path.c_str());
    if (cases.empty()) { std::cerr << "error: no ranking cases found\n"; return 1; }
    RankingWeights no_lm_weights;
    no_lm_weights.language = 0.0;
    RankingWeights with_lm_weights;
    with_lm_weights.language = 0.4;
    nian::input::ranker::CandidateRanker baseline_ranker(no_lm_weights);
    nian::input::ranker::CandidateRanker lm_ranker(&lm, with_lm_weights);
    for (auto& tc : cases) {
        LanguageContext ctx{tc.context_words};
        auto baseline_result = baseline_ranker.rank(tc.candidates);
        auto lm_result = lm_ranker.rank(tc.candidates, ctx);
        tc.actual_default_best = baseline_result.empty() ? "" : baseline_result.front().word;
        tc.actual_lm_best = lm_result.empty() ? "" : lm_result.front().word;
    }
    write_json(cases, model_path, model_data.size(),
               hdr.vocabulary_count, hdr.unigram_count,
               hdr.bigram_count, hdr.trigram_count, output_path);
    std::cout << "report saved: " << output_path << "\n";
    return 0;
}
