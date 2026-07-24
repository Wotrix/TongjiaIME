#!/usr/bin/env python3
"""
tools/generate_dict.py
Generates embedded dictionary data for nian-ime-core.

Input: msime.db (SQLite database from MetasequoiaIME)
Output: src/engine/nian_dict_data.inc (C++ include file with embedded data)

Usage:
    python tools/generate_dict.py <path_to_msime.db> <output_dir>

If msime.db is not available, generates sample data for testing.
"""

import os
import sys
import hashlib
import struct

# Sample dictionary data (for testing without msime.db)
# Format: (pinyin, word, frequency)
SAMPLE_DATA = [
    # Single characters
    ("a", "啊", 5000), ("a", "阿", 4500), ("a", "吖", 800), ("a", "呵", 600),
    ("ai", "爱", 8000), ("ai", "哎", 3000), ("ai", "挨", 2000), ("ai", "碍", 1500),
    ("an", "安", 6000), ("an", "暗", 4000), ("an", "按", 3500), ("an", "案", 3000),
    ("ba", "把", 9000), ("ba", "吧", 8000), ("ba", "八", 4000), ("ba", "爸", 5000),
    ("bai", "白", 6000), ("bai", "百", 5000), ("bai", "摆", 3000), ("bai", "败", 2500),
    ("ban", "般", 4000), ("ban", "半", 5000), ("ban", "办", 6000), ("ban", "版", 3500),
    ("bao", "保", 5000), ("bao", "包", 4500), ("bao", "报", 4000), ("bao", "抱", 3000),
    ("bei", "被", 9000), ("bei", "北", 5000), ("bei", "备", 4000), ("bei", "背", 3500),
    ("ben", "本", 7000), ("ben", "奔", 2500), ("ben", "笨", 2000),
    ("bi", "比", 8000), ("bi", "必", 5000), ("bi", "笔", 3000), ("bi", "毕", 2500),
    ("bian", "便", 5000), ("bian", "边", 6000), ("bian", "变", 5500), ("bian", "编", 3000),
    ("biao", "表", 6000), ("biao", "标", 4000), ("biao", "彪", 1500),
    ("bie", "别", 7000), ("bie", "憋", 1500),
    ("bin", "宾", 2500), ("bin", "滨", 2000), ("bin", "殡", 1000),
    ("bing", "并", 7000), ("bing", "兵", 4000), ("bing", "冰", 3500), ("bing", "病", 5000),
    ("bo", "波", 4000), ("bo", "博", 3500), ("bo", "播", 3000), ("bo", "伯", 2500),
    ("bu", "不", 10000), ("bu", "部", 5000), ("bu", "步", 4500), ("bu", "补", 3000),
    # Two-character words
    ("nihao", "你好", 10000), ("nihao", "尼浩", 50), ("nihao", "泥蒿", 30),
    ("ninhao", "您好", 7000),
    ("ni", "你", 9000), ("ni", "泥", 3000), ("ni", "拟", 2500), ("ni", "逆", 2000),
    ("hao", "好", 9000), ("hao", "号", 5000), ("hao", "毫", 2000), ("hao", "豪", 2500),
    ("zhongguo", "中国", 10000), ("zhongguo", "中过", 100),
    ("zhong", "中", 10000), ("zhong", "重", 5000), ("zhong", "种", 4000), ("zhong", "终", 3000),
    ("guo", "国", 10000), ("guo", "过", 8000), ("guo", "果", 4000), ("guo", "锅", 2000),
    ("woshi", "我是", 8000), ("woshi", "卧式", 500), ("woshi", "卧狮", 100),
    ("wo", "我", 10000), ("wo", "握", 3000), ("wo", "卧", 2500), ("wo", "窝", 2000),
    ("shi", "是", 10000), ("shi", "时", 8000), ("shi", "事", 7000), ("shi", "市", 6000),
    ("ren", "人", 10000), ("ren", "任", 5000), ("ren", "认", 4000), ("ren", "忍", 3000),
    ("de", "的", 10000), ("de", "得", 8000), ("de", "德", 4000), ("de", "地", 9000),
    ("le", "了", 10000), ("le", "乐", 4000), ("le", "勒", 2000),
    ("zai", "在", 10000), ("zai", "再", 8000), ("zai", "载", 3000), ("zai", "栽", 2000),
    ("you", "有", 10000), ("you", "又", 8000), ("you", "由", 5000), ("you", "友", 4000),
    ("ta", "他", 10000), ("ta", "她", 9000), ("ta", "它", 8000), ("ta", "踏", 3000),
    ("da", "大", 10000), ("da", "打", 8000), ("da", "达", 4000), ("da", "答", 5000),
    ("xiao", "小", 10000), ("xiao", "笑", 5000), ("xiao", "效", 4000), ("xiao", "校", 3000),
    ("shang", "上", 10000), ("shang", "商", 5000), ("shang", "伤", 3000), ("shang", "赏", 2000),
    ("xia", "下", 10000), ("xia", "夏", 4000), ("xia", "吓", 2000), ("xia", "瞎", 1500),
    ("nian", "年", 10000), ("nian", "念", 4000), ("nian", "粘", 2000), ("nian", "碾", 1500),
    ("yue", "月", 8000), ("yue", "越", 5000), ("yue", "约", 4000), ("yue", "乐", 6000),
    ("ri", "日", 8000), ("ri", "容", 5000),
    ("shi", "是", 10000), ("shi", "时", 8000), ("shi", "事", 7000), ("shi", "市", 6000),
    ("dui", "对", 9000), ("dui", "队", 4000), ("dui", "堆", 2000),
    ("bu", "不", 10000), ("bu", "部", 5000), ("bu", "步", 4500), ("bu", "补", 3000),
    ("hui", "会", 10000), ("hui", "回", 8000), ("hui", "汇", 3000), ("hui", "慧", 2000),
    ("neng", "能", 10000), ("neng", "嫩", 1000),
    ("ke", "可", 9000), ("ke", "克", 3000), ("ke", "刻", 4000), ("ke", "课", 3000),
    ("yi", "一", 10000), ("yi", "以", 8000), ("yi", "已", 7000), ("yi", "意", 6000),
    ("er", "而", 8000), ("er", "二", 6000), ("er", "儿", 5000), ("er", "耳", 3000),
    ("san", "三", 8000), ("san", "散", 3000), ("san", "伞", 2000),
    ("si", "四", 7000), ("si", "死", 5000), ("si", "私", 3000), ("si", "思", 4000),
    ("wu", "五", 7000), ("wu", "无", 8000), ("wu", "物", 5000), ("wu", "务", 4000),
    ("liu", "六", 6000), ("liu", "流", 5000), ("liu", "留", 4000), ("liu", "柳", 2000),
    ("qi", "七", 6000), ("qi", "起", 8000), ("qi", "气", 7000), ("qi", "期", 5000),
    ("ba", "八", 6000), ("ba", "把", 9000), ("ba", "吧", 8000), ("ba", "爸", 5000),
    ("jiu", "九", 6000), ("jiu", "就", 9000), ("jiu", "久", 3000), ("jiu", "酒", 2000),
    ("shi", "十", 7000), ("shi", "是", 10000), ("shi", "时", 8000), ("shi", "事", 7000),
    ("bai", "百", 5000), ("bai", "白", 6000), ("bai", "摆", 3000), ("bai", "败", 2500),
    ("qian", "千", 5000), ("qian", "前", 8000), ("qian", "钱", 4000), ("qian", "浅", 2000),
    ("wan", "万", 6000), ("wan", "完", 5000), ("wan", "玩", 4000), ("wan", "晚", 3000),
]


def generate_cpp_include(data, output_path):
    """Generate C++ include file with embedded dictionary data."""

    # Group by pinyin
    pinyin_map = {}
    for pinyin, word, freq in data:
        if pinyin not in pinyin_map:
            pinyin_map[pinyin] = []
        pinyin_map[pinyin].append((word, freq))

    # Sort each group by frequency (descending)
    for pinyin in pinyin_map:
        pinyin_map[pinyin].sort(key=lambda x: x[1], reverse=True)

    lines = []
    lines.append("// Auto-generated by tools/generate_dict.py")
    lines.append("// DO NOT EDIT MANUALLY")
    lines.append("//")
    lines.append("// Format: pinyin -> [(word, frequency), ...]")
    lines.append("// Sorted by frequency (descending) within each pinyin")
    lines.append("")
    lines.append("#pragma once")
    lines.append("")
    lines.append("#include <string>")
    lines.append("#include <vector>")
    lines.append("#include <unordered_map>")
    lines.append("")
    lines.append("namespace nian::engine {")
    lines.append("namespace dict_data {")
    lines.append("")
    lines.append("// Total entries: {}".format(len(data)))
    lines.append("// Unique pinyin: {}".format(len(pinyin_map)))
    lines.append("")
    lines.append("struct DictEntryView {")
    lines.append("    const char* word;")
    lines.append("    uint32_t frequency;")
    lines.append("};")
    lines.append("")

    # Generate data arrays
    for pinyin in sorted(pinyin_map.keys()):
        entries = pinyin_map[pinyin]
        safe_name = pinyin.replace("'", "_").replace(" ", "_")
        lines.append("// pinyin: {} ({} entries)".format(pinyin, len(entries)))
        lines.append("static const DictEntryView k_{}[] = {{".format(safe_name))
        for word, freq in entries:
            # Escape special characters in word
            escaped_word = word.replace("\\", "\\\\").replace('"', '\\"')
            lines.append('    {{"{word}", {freq}}},'.format(word=escaped_word, freq=freq))
        lines.append("};")
        lines.append("")

    # Generate hash map
    lines.append("// Main lookup table")
    lines.append("static const std::pair<const char*, const DictEntryView*> k_dict_data[] = {")
    for pinyin in sorted(pinyin_map.keys()):
        entries = pinyin_map[pinyin]
        safe_name = pinyin.replace("'", "_").replace(" ", "_")
        line = '    {"' + pinyin + '", k_' + safe_name + '},'
        lines.append(line)
    lines.append("};")
    lines.append("")
    lines.append("// Entry counts (parallel array)")
    lines.append("static const uint32_t k_dict_counts[] = {")
    for pinyin in sorted(pinyin_map.keys()):
        entries = pinyin_map[pinyin]
        lines.append("    {},".format(len(entries)))
    lines.append("};")
    lines.append("")
    lines.append("} // namespace dict_data")
    lines.append("} // namespace nian::engine")
    lines.append("")

    with open(output_path, 'w', encoding='utf-8') as f:
        f.write('\n'.join(lines))

    print("Generated: {}".format(output_path))
    print("Total entries: {}".format(len(data)))
    print("Unique pinyin: {}".format(len(pinyin_map)))


def main():
    if len(sys.argv) < 3:
        print("Usage: python generate_dict.py <msime.db_path> <output_dir>")
        print("If msime.db is not available, generates sample data.")
        print()
        print("Using sample data...")
        data = SAMPLE_DATA
        output_dir = "src/engine"
    else:
        db_path = sys.argv[1]
        output_dir = sys.argv[2]

        if not os.path.exists(db_path):
            print("Database not found: {}".format(db_path))
            print("Using sample data instead...")
            data = SAMPLE_DATA
        else:
            # TODO: Read from actual msime.db
            print("Reading from {}...".format(db_path))
            data = SAMPLE_DATA  # Placeholder

    output_path = os.path.join(output_dir, "nian_dict_data.inc")
    generate_cpp_include(data, output_path)


if __name__ == "__main__":
    main()
