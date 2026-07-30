# NianIME Kaomoji Dictionary

## Overview

Kaomoji (face marks) dictionary for NianIME v0.3.3, providing emoticon candidates
triggered by emotion/mood keywords.

## Data Source

Curated from multiple public kaomoji collections including the
[Rime Kaomoji Dictionary](https://github.com/aoguai/rime_kaomoji_dict).

## Format

Standard `.dict` format compatible with the ndict builder:

```
kaomoji<TAB>pinyin<TAB>frequency
```

Where `pinyin` is an ASCII-English keyword (e.g., `kaixin`, `nanguo`, `shengqi`).

## Dictionary Stats

| Metric | Value |
|--------|-------|
| Categories | 23 |
| Total entries | 145 |
| ndict size | 16 KB |

## Categories

| Keyword | Entries | Trigger Words |
|---------|---------|--------------|
| kaixin | 18 | happy, smile |
| happy | 6 | happy (English) |
| nanguo | 8 | sad, cry |
| sad | 5 | sad (English) |
| shengqi | 8 | angry, mad |
| angry | 3 | angry (English) |
| zhenjing | 8 | shocked |
| maimeng | 9 | cute, moe |
| cute | 3 | cute (English) |
| wanan | 7 | goodnight |
| ganxie | 6 | thanks |
| thanks | 2 | thanks (English) |
| jiayou | 8 | cheer up |
| wunai | 8 | helpless |
| haixiu | 6 | shy |
| qidai | 6 | expect |
| kunhuo | 6 | confused |
| xihuan | 6 | love, like |
| love | 3 | love (English) |
| sikao | 4 | thinking |
| haipa | 6 | scared |
| gaoxing | 6 | delighted |
| tiaowu | 4 | dance |

## Usage

In the IME pipeline, kaomoji candidates appear when users type emotion keywords:

```
Input: kaixin
Candidates: 开心 | 高兴 | (^_^) | (●'◡'●) | (＾▽＾)
```

## Priority

Kaomoji candidates have lower frequency weights than regular Chinese words,
ensuring they appear after primary text candidates in the ranked list.
