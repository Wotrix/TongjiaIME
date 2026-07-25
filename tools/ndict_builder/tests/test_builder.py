import importlib.util
import tempfile
import unittest
from pathlib import Path


def load_builder_module():
    builder_path = Path(__file__).parents[1] / "build_ndict.py"
    specification = importlib.util.spec_from_file_location("build_ndict", builder_path)
    module = importlib.util.module_from_spec(specification)
    specification.loader.exec_module(module)
    return module


class NdictBuilderTest(unittest.TestCase):
    def test_builds_deterministic_ndict_with_sorted_payloads(self):
        builder = load_builder_module()
        with tempfile.TemporaryDirectory() as temporary_directory:
            root = Path(temporary_directory)
            source = root / "fixture.dict"
            first = root / "first.ndict"
            second = root / "second.ndict"
            source.write_text(
                "你号 ni hao 50\n"
                "中国 zhong guo 90\n"
                "你好 ni hao 100\n",
                encoding="utf-8",
            )

            builder.build_ndict(source, first, dictionary_type="core")
            builder.build_ndict(source, second, dictionary_type="core")

            self.assertEqual(first.read_bytes(), second.read_bytes())
            parsed = builder.read_ndict(first)
            self.assertEqual(parsed["entry_count"], 3)
            self.assertEqual(parsed["lookup"]("nihao")[0]["word"], "你好")
            self.assertEqual(
                [entry["word"] for entry in parsed["jianpin_lookup"]("nh")],
                ["你好", "你号"],
            )
            self.assertEqual(parsed["jianpin_lookup"]("zg")[0]["pinyin"], "zhongguo")

    def test_builds_per_node_prefix_top_k(self):
        builder = load_builder_module()
        with tempfile.TemporaryDirectory() as temporary_directory:
            root = Path(temporary_directory)
            source = root / "fixture.dict"
            output = root / "fixture.ndict"
            source.write_text(
                "你号 ni hao 50\n"
                "你低 ni di 120\n"
                "你呢 ni ne 110\n"
                "你好 ni hao 100\n"
                "中国 zhong guo 90\n",
                encoding="utf-8",
            )

            builder.build_ndict(source, output, dictionary_type="core")
            parsed = builder.read_ndict(output)

            self.assertEqual(
                [entry["word"] for entry in parsed["prefix_lookup"]("ni", 3)],
                ["你低", "你呢", "你好"],
            )
            self.assertEqual(
                [entry["word"] for entry in parsed["prefix_lookup"]("ni", 1)],
                ["你低"],
            )


if __name__ == "__main__":
    unittest.main()
