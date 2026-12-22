"""Offline negative tests for staged inputs. All sample data is synthetic."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import package


class PayloadTests(unittest.TestCase):
    def test_path_leaks(self):
        with TemporaryDirectory() as scratch:
            binary = Path(scratch) / "app.exe"
            for encoding in ("utf8", "utf-16-le"):
                for sep in ("\\", "/"):
                    with self.subTest(encoding=encoding, sep=sep):
                        fake = sep.join(("C:", "Users", "builder", "project", "entry.rs"))
                        binary.write_bytes(b"abc" + fake.encode(encoding))
                        with self.assertRaisesRegex(ValueError, "Local build path"):
                            package.check_paths(binary)
            binary.write_bytes(b"/tongjia/src/entry.rs")
            package.check_paths(binary)

    def test_rejects_personal_data(self):
        with TemporaryDirectory() as scratch:
            folder = Path(scratch)
            (folder / "manifest.json").write_text("{}", encoding="utf8")
            (folder / "userdb.json").write_text("{}", encoding="utf8")
            with self.assertRaisesRegex(ValueError, "userdb.json"):
                package.audit(folder)

    def test_keyboard_keeps_all_typing_assets(self):
        full = package.inputs("full")
        keyboard = package.inputs("keyboard")
        self.assertEqual(package.inputs(), full)
        self.assertEqual(set(full) - set(keyboard), {
            "data/asr/x-asr/encoder.int8.onnx", "data/asr/x-asr/decoder.onnx",
            "data/asr/x-asr/joiner.int8.onnx", "data/asr/x-asr/tokens.txt",
            "data/neural/tons/nnlm_step.ort", "data/neural/tons/nnlm.json",
            "data/neural/tons/nnlm_tokenizer.bin",
        })
        for name, path in keyboard.items():
            self.assertEqual(full[name], path)
        for name in ["data/tongjia.tjdict", "data/wanxiang-lts-zh-hans.gram",
                     "data/neural/lm_step_v2.ort", "data/neural/initials/lm_step.ort",
                     "data/neural/disc_step.ort", "data/asr/vad/silero_vad.onnx"]:
            self.assertIn(name, keyboard)
        with self.assertRaises(ValueError):
            package.inputs("unknown")

    def test_manifest_edition_must_match_release(self):
        with TemporaryDirectory() as scratch:
            folder = Path(scratch)
            manifest = folder / "manifest.json"
            manifest.write_text('{"edition":"keyboard"}', encoding="utf8")
            with self.assertRaisesRegex(ValueError, "Unexpected installer edition"):
                package.audit(folder, "full")
            manifest.write_text('{}', encoding="utf8")
            with self.assertRaisesRegex(ValueError, "Unexpected installer edition"):
                package.audit(folder, "keyboard")

    def test_version_order(self):
        def numeric(v):
            with patch.object(package.tomllib, "loads", return_value={"workspace": {"package": {"version": v}}}):
                return tuple(map(int, package.version()[1].split(".")))

        versions = ["1.0.0", "1.0.1-beta.1", "1.0.1-beta.29999", "1.0.1-rc.1",
                    "1.0.1-rc.29999", "1.0.1", "1.0.2-beta.1"]
        numbers = list(map(numeric, versions))
        self.assertEqual(numbers, sorted(set(numbers)))
        for invalid in ("1.0.1-beta.0", "1.0.1-rc.30000", "1.0.1-preview"):
            with self.assertRaises(ValueError):
                numeric(invalid)


if __name__ == "__main__":
    unittest.main()
