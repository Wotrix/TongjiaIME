from __future__ import annotations

import json
from pathlib import Path

from tools.expression_builder.import_expression_sources import build_audit, main


def write(path: Path, content: str) -> None:
    path.write_text(content, encoding="utf-8")


def test_build_audit_parses_all_source_families_and_deduplicates(tmp_path: Path):
    source = tmp_path / "sources"
    source.mkdir()
    write(source / "custom_phrase_dict_data.txt", "hao ye    ヽ(✿ﾟ▽ﾟ)ノ\n")
    write(source / "Temreg_dict_data.txt", "(๑•̀ㅂ•́)و✧\tbang\t0\n")
    write(source / "lmeee_dict_data.txt", '<li><p>(。・∀・)ノ</p><span data-desc="同意" data-clipboard-text="(。・∀・)ノ">同意</span></li>\n')
    write(source / "sougou_dict_data.txt", '<div class="ywz_content">ヽ(✿ﾟ▽ﾟ)ノ</div>\t<div class="ywz_cont_name">输入文字：好耶</div>\n')
    write(source / "A_kaomoji_dict_data.txt", "(=ﾟωﾟ)=\n")
    existing = tmp_path / "kaomoji.dict"
    write(existing, "trigger\texpression\tscore\temotion\nold\t(=ﾟωﾟ)=\t1\tkaomoji\n")

    report, review = build_audit(source, existing)

    assert report["totals"]["raw_records"] == 5
    assert report["totals"]["parseable_records"] == 5
    assert report["totals"]["unique_expressions"] == 4
    assert report["totals"]["new_expressions"] == 3
    assert report["totals"]["conflicts"] == 1
    assert report["totals"]["missing_trigger"] == 1
    assert any(item["reason"] == "missing_trigger" for item in review)
    assert all(item["need_review"] is True for item in review)


def test_cli_writes_only_json_audit_outputs_and_never_changes_dictionary(tmp_path: Path, monkeypatch):
    source = tmp_path / "sources"
    source.mkdir()
    for name in ["A_kaomoji_dict_data.txt", "custom_phrase_dict_data.txt", "lmeee_dict_data.txt", "sougou_dict_data.txt", "Temreg_dict_data.txt"]:
        write(source / name, "")
    existing = tmp_path / "kaomoji.dict"
    original = "trigger\texpression\tscore\temotion\n"
    write(existing, original)
    output = tmp_path / "audit"
    monkeypatch.setattr("sys.argv", ["import_expression_sources.py", "--input-dir", str(source), "--existing-kaomoji", str(existing), "--output-dir", str(output)])

    assert main() == 0
    assert existing.read_text(encoding="utf-8") == original
    assert sorted(path.name for path in output.iterdir()) == ["expression_import_report.json", "expression_review.json"]
    assert json.loads((output / "expression_import_report.json").read_text(encoding="utf-8"))["schema_version"] == 1
