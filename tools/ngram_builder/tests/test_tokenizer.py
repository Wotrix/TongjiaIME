from tools.ngram_builder.tokenizer import PretokenizedTokenizer, SimpleChineseTokenizer


def test_pretokenized_tokenizer_uses_whitespace_boundaries():
    assert PretokenizedTokenizer().tokenize("人工  智能") == ["人工", "智能"]


def test_pretokenized_tokenizer_does_not_guess_chinese_boundaries():
    assert PretokenizedTokenizer().tokenize("人工智能") == ["人工智能"]


def test_simple_tokenizer_splits_han_latin_and_digit_runs():
    assert SimpleChineseTokenizer().tokenize("NianIME是AI输入法2026") == [
        "NianIME",
        "是",
        "AI",
        "输入法",
        "2026",
    ]


def test_simple_tokenizer_preserves_programming_and_hyphenated_tokens():
    assert SimpleChineseTokenizer().tokenize("C++和C# Nian-IME") == [
        "C++",
        "和",
        "C#",
        "Nian-IME",
    ]


def test_tokenizers_ignore_empty_text():
    assert PretokenizedTokenizer().tokenize("  ") == []
    assert SimpleChineseTokenizer().tokenize("  ") == []
