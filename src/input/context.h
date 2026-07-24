// nian-ime-core/src/input/context.h





#ifndef NIAN_INPUT_CONTEXT_H_
#define NIAN_INPUT_CONTEXT_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"


namespace nian::input {

    using base::Status;


enum class CandidateSource : uint8_t {
    StaticDict = 0,
    UserDict,
    CloudSuggestion,
    AiSuggestion,
    EnglishDict,
    QuickPhrase
};


struct Candidate {
    std::string text;
    CandidateSource source;
    uint32_t frequency;
    float score;
};



class IContext {
public:
    virtual ~IContext() = default;




    virtual Status AppendComposition(char ch) = 0;


    virtual Status Backspace() = 0;


    virtual void ClearComposition() = 0;


    virtual std::string_view GetComposition() const = 0;




    virtual void SetCandidates(std::vector<Candidate> candidates) = 0;


    virtual const std::vector<Candidate>& GetCandidates() const = 0;


    virtual Status PageNext() = 0;
    virtual Status PagePrev() = 0;




    virtual Status CommitText(std::string_view text) = 0;


    virtual std::string_view GetCommittedText() const = 0;




    virtual Status MoveCursor(size_t pos) = 0;


    virtual size_t GetCursorPos() const = 0;
};


IContext* CreateContext();
void DestroyContext(IContext* context);

} // namespace nian::input

#endif // NIAN_INPUT_CONTEXT_H_
