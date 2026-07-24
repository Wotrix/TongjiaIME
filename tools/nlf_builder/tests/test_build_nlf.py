from __future__ import annotations

from pathlib import Path

from build_nlf import (
    NlfEntry,
    _parse_args,
    build_dictionaries,
    merge_entries,
    read_core_seed,
    read_thuocl,
    write_nlf,
)
from exporter import is_runtime_line_compatible


def test_cli_default_uses_official_thuocl_data_subdirectory() -> None:
    args = _parse_args([])
    assert args.sources == ("thuocl",)
    assert args.thuocl_source.parts[-4:] == (
        "third_party",
        "THUOCL",
        "source",
        "data",
    )


def test_cli_accepts_multiple_sources_repeatable_paths_and_output_alias(
    tmp_path: Path,
) -> None:
    args = _parse_args(
        [
            "--sources",
            "rime",
            "jieba",
            "thuocl",
            "--rime-source",
            "one.dict.yaml",
            "--rime-source",
            "two.dict.yaml",
            "--jieba-source",
            "jieba.txt",
            "--output",
            str(tmp_path),
        ]
    )

    assert args.sources == ("rime", "jieba", "thuocl")
    assert args.rime_sources == (Path("one.dict.yaml"), Path("two.dict.yaml"))
    assert args.jieba_sources == (Path("jieba.txt"),)
    assert args.output_dir == tmp_path


def test_reads_existing_runtime_dictionary_as_common_seed(tmp_path: Path) -> None:
    source = tmp_path / "core.dict"
    source.write_text(
        "# comment\n中国 zhong guo 100\n错误 cuo 0\nAI ai 5\n",
        encoding="utf-8",
    )
    skipped = []

    entries = read_core_seed(source, skipped)

    assert entries == [NlfEntry("中国", ("zhong", "guo"), 100, "common")]
    assert [record.reason for record in skipped] == [
        "frequency must be a positive integer",
        "word must contain only Chinese characters",
    ]


def test_reads_thuocl_tab_format_and_adds_tag(tmp_path: Path) -> None:
    source = tmp_path / "THUOCL_IT.txt"
    source.write_text("人工智能\t123456\n坏数据\tabc\n", encoding="utf-8")
    skipped = []

    entries = read_thuocl(
        source,
        "tech",
        skipped,
        pinyin_fn=lambda word: ("ren", "gong", "zhi", "neng"),
    )

    assert entries == [
        NlfEntry("人工智能", ("ren", "gong", "zhi", "neng"), 123456, "tech")
    ]
    assert len(skipped) == 1
    assert skipped[0].reason == "frequency must be a positive integer"


def test_merge_keeps_highest_frequency_and_stable_tag_priority() -> None:
    entries = [
        NlfEntry("中国", ("zhong", "guo"), 10, "place"),
        NlfEntry("中国", ("zhong", "guo"), 20, "history"),
        NlfEntry("同频", ("tong", "pin"), 5, "idiom"),
        NlfEntry("同频", ("tong", "pin"), 5, "common"),
    ]

    assert merge_entries(entries) == [
        NlfEntry("中国", ("zhong", "guo"), 20, "history"),
        NlfEntry("同频", ("tong", "pin"), 5, "common"),
    ]


def test_write_nlf_uses_four_tab_columns_and_deterministic_order(tmp_path: Path) -> None:
    output = tmp_path / "out.nlf"
    write_nlf(
        output,
        [
            NlfEntry("乙", ("yi",), 10, "common"),
            NlfEntry("甲", ("jia",), 20, "place"),
            NlfEntry("丙", ("bing",), 10, "history"),
        ],
    )

    assert output.read_bytes() == (
        "甲\tjia\t20\tplace\n"
        "丙\tbing\t10\thistory\n"
        "乙\tyi\t10\tcommon\n"
    ).encode("utf-8")


def test_build_pipeline_generates_nlf_runtime_and_skipped_files(tmp_path: Path) -> None:
    seed = tmp_path / "data" / "core.dict"
    source_dir = tmp_path / "third_party" / "THUOCL" / "source"
    output_dir = tmp_path / "data" / "generated"
    seed.parent.mkdir(parents=True)
    source_dir.mkdir(parents=True)
    seed.write_text("中国 zhong guo 100\n", encoding="utf-8")
    (source_dir / "THUOCL_diming.txt").write_text("北京\t90\n共享\t50\n", encoding="utf-8")
    (source_dir / "THUOCL_lishimingren.txt").write_text("孔子\t80\n", encoding="utf-8")
    (source_dir / "THUOCL_chengyu.txt").write_text("一心一意\t70\n", encoding="utf-8")
    (source_dir / "THUOCL_IT.txt").write_text(
        "人工智能\t60\n共享\t500\nbad\t2\n", encoding="utf-8"
    )

    summary = build_dictionaries(
        seed_path=seed,
        thuocl_source_dir=source_dir,
        output_dir=output_dir,
    )

    assert summary.core_entries == 5
    assert summary.tech_entries == 2
    assert summary.skipped_entries == 1
    assert (output_dir / "core.nlf").exists()
    assert (output_dir / "tech.nlf").exists()
    assert (output_dir / "core.dict").read_text(encoding="utf-8").splitlines()[0] == (
        "中国 zhong guo 100"
    )
    assert (output_dir / "tech.dict").read_text(encoding="utf-8") == (
        "共享 gong xiang 500\n人工智能 ren gong zhi neng 60\n"
    )
    assert "共享 gong xiang 50" in (output_dir / "core.dict").read_text(encoding="utf-8")
    skipped_text = (output_dir / "skipped.tsv").read_text(encoding="utf-8")
    assert skipped_text.startswith("dataset\tsource\tline\traw\treason\n")
    assert "tech\tTHUOCL_IT.txt" in skipped_text
    assert "tech\tTHUOCL_IT.txt\t3\tbad 2\t" in skipped_text
    assert "word must contain only Chinese characters" in skipped_text

    first_build = {
        path.name: path.read_bytes() for path in output_dir.iterdir() if path.is_file()
    }
    assert set(first_build) == {
        "core.nlf",
        "tech.nlf",
        "core.dict",
        "tech.dict",
        "skipped.tsv",
    }
    build_dictionaries(seed, source_dir, output_dir)
    second_build = {
        path.name: path.read_bytes() for path in output_dir.iterdir() if path.is_file()
    }
    assert second_build == first_build


def test_multi_source_pipeline_combines_frequencies_and_preserves_runtime_format(
    tmp_path: Path,
) -> None:
    seed = tmp_path / "data" / "core.dict"
    thuocl_dir = tmp_path / "third_party" / "THUOCL" / "source"
    rime = tmp_path / "rime.dict.yaml"
    jieba = tmp_path / "jieba.txt"
    output_dir = tmp_path / "generated"
    seed.parent.mkdir(parents=True)
    thuocl_dir.mkdir(parents=True)
    seed.write_text("中国 zhong guo 100\n北京 bei jing 100\n", encoding="utf-8")
    (thuocl_dir / "THUOCL_diming.txt").write_text("北京\t90\n", encoding="utf-8")
    (thuocl_dir / "THUOCL_lishimingren.txt").write_text("孔子\t80\n", encoding="utf-8")
    (thuocl_dir / "THUOCL_chengyu.txt").write_text("一心一意\t70\n", encoding="utf-8")
    (thuocl_dir / "THUOCL_IT.txt").write_text("人工智能\t60\n", encoding="utf-8")
    rime.write_text(
        "---\nname: test\n...\n北京\tbei jing\t10\n北京\tbei jing\t30\n自然语言\tzi ran yu yan\t40\n",
        encoding="utf-8",
    )
    jieba.write_text("北京 5 ns\n自然语言 7 n\n", encoding="utf-8")

    summary = build_dictionaries(
        seed_path=seed,
        thuocl_source_dir=thuocl_dir,
        output_dir=output_dir,
        sources=("thuocl", "rime", "jieba"),
        rime_sources=(rime,),
        jieba_sources=(jieba,),
    )

    core_lines = (output_dir / "core.dict").read_text(encoding="utf-8").splitlines()
    core_nlf_lines = (output_dir / "core.nlf").read_text(encoding="utf-8").splitlines()
    tech_lines = (output_dir / "tech.dict").read_text(encoding="utf-8").splitlines()
    assert "北京 bei jing 225" in core_lines
    assert "北京\tbei jing\t225\tplace" in core_nlf_lines
    assert "自然语言 zi ran yu yan 47" in core_lines
    assert "人工智能 ren gong zhi neng 60" in tech_lines
    assert all(is_runtime_line_compatible(line) for line in core_lines + tech_lines)
    assert dict(summary.source_counts) == {
        "jieba": 2,
        "rime": 3,
        "seed": 2,
        "thuocl": 4,
    }


def test_selected_source_requires_at_least_one_input_path(tmp_path: Path) -> None:
    seed = tmp_path / "core.dict"
    seed.write_text("中国 zhong guo 100\n", encoding="utf-8")

    try:
        build_dictionaries(
            seed,
            tmp_path / "unused-thuocl",
            tmp_path / "generated",
            sources=("rime",),
        )
    except ValueError as error:
        assert "rime" in str(error)
        assert "--rime-source" in str(error)
    else:
        raise AssertionError("missing Rime paths must fail")
