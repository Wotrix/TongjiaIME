"""Offline negative tests for staged inputs. All sample data is synthetic."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import json
import re
from unittest.mock import patch

import package
import online
import hashlib


class PayloadTests(unittest.TestCase):
    def test_online_data_integrity(self):
        with TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "payload").mkdir()
            (base / "payload" / "sample").write_bytes(b"data")
            meta = {"files": {"sample": hashlib.sha256(b"data").hexdigest()}}
            item = online.data_archive(base, meta, "sample", ["sample"])
            path = base / "publish" / item["file"]
            self.assertEqual(item, online.data_archive(base, meta, "sample", ["sample"]))
            with self.assertRaisesRegex(ValueError, "member path"):
                online.verify_entry(dict(item, files={"../sample": "x"}))
            with self.assertRaisesRegex(ValueError, "contents mismatch"):
                online.check_archive(path, dict(item, files={"sample": "0" * 64}))
            path.write_bytes(b"x" * item["size"])
            with self.assertRaisesRegex(ValueError, "archive checksum"):
                online.check_archive(path, item)

    def test_update_notice_without_republishing_data(self):
        pinned = json.loads(Path(online.__file__).with_name("online-data.json").read_bytes())
        files = {k: v for p in pinned["packages"] for k, v in p["files"].items()}
        meta = {"files": files, "version": "1.0.2"}
        before = online.data_inventory(None, meta)
        files["NOTICE.md"] = "a" * 64
        after = online.data_inventory(None, meta)
        self.assertEqual(before[1], after[1])
        self.assertEqual(before[0]["sha256"], after[0]["sha256"])
        self.assertEqual(after[0]["tag"], pinned["tag"])
        self.assertNotIn("NOTICE.md", after[0]["files"])
        self.assertEqual(after[0]["archive_only"]["NOTICE.md"], before[0]["files"]["NOTICE.md"])
        files["data/tongjia.tjdict"] = "b" * 64
        with patch.object(online, "data_archive", side_effect=RuntimeError("rebuild")):
            with self.assertRaisesRegex(RuntimeError, "rebuild"):
                online.data_inventory(None, meta)

    def test_development_stage_keeps_only_programs_and_manifest(self):
        with TemporaryDirectory() as tmp:
            base = Path(tmp)
            meta = dict(version="1.0.1-beta.5", numeric="1.0.1.5",
                        files={name: "a"*64 for name in package.inputs("full")})
            for name in meta["files"]:
                p = base / "payload" / name
                p.parent.mkdir(parents=True, exist_ok=True)
                p.touch()
            (base / "payload" / "manifest.json").write_text(
                json.dumps(meta, indent=2, sort_keys=True), encoding="utf8")
            package.layout(base, meta)
            rows = (base / "files.iss").read_text("utf-8-sig").splitlines()
            dev = [line for line in rows if "not DevelopmentUpdate" not in line]
            self.assertEqual(len(dev), len(package.BINS) + 2)
            self.assertTrue(all(any(name in line for line in dev)
                                for name in [*package.BINS, "manage.ps1", "manifest-keyboard.json"]))
            self.assertTrue(any("AfterInstall: ActivatePackage" in line for line in dev))

    def test_online_models(self):
        keyboard = online.licenses("keyboard")
        voice = online.licenses("voice")
        context = online.licenses("context")
        self.assertTrue(keyboard and set(keyboard) < set(voice))
        self.assertTrue(set(keyboard) < set(context))
        self.assertEqual(online.licenses("full"), {**voice, **context})
        with self.assertRaisesRegex(ValueError, "full stage"):
            online.inventory(None, {"edition": "keyboard"})

    def test_online_legacy_archive_stays_in_tmp(self):
        meta = online.catalog()
        keyboard = next(p for p in meta["packages"] if p["name"] == "keyboard")
        item = dict(keyboard, tag=meta["tag"], group="base")
        online.verify_entry(item)
        self.assertTrue(item["archive_only"])
        self.assertFalse(set(item["archive_only"]) & set(online.licenses("keyboard")))
        with TemporaryDirectory() as scratch, patch.object(online, "inventory", return_value=[item]):
            rows = []
            base = Path(scratch)
            keys = online.setup(base, {"files": {}}, rows, [], r"{app}\version")
            self.assertEqual(keys, set(item["files"]))
            self.assertIn(r'DestDir: "{tmp}\archive-0"', rows[0])
            self.assertEqual(len(rows), 1 + 2 * len(keys))
            self.assertIn("extractarchive", rows[0])
            for name in item["archive_only"]:
                self.assertNotIn(Path(name).name, "\n".join(rows))
                self.assertNotIn(Path(name).name, (base / "downloads.iss").read_text("utf-8-sig"))
            for name, sha in item["files"].items():
                matches = [r for r in rows[1:] if name.replace("/", "\\") in r]
                self.assertEqual(len(matches), 2, name)
                self.assertTrue(all(sha in r for r in matches))
                self.assertIn("not UseExisting(0)", matches[0])
                self.assertIn("Check: UseExisting(0)", matches[1])

    def test_wizard_inputs(self):
        from xml.etree import ElementTree

        root = Path(__file__).parent
        xml = ElementTree.parse(root / "wizard" / "Window.xaml")
        names = [e.get("{http://schemas.microsoft.com/winfx/2006/xaml}Name") for e in xml.iter()]
        for name in ("Install", "Consent", "DefaultIme", "Desktop", "Scheme", "Voice",
                     "Context", "Heading", "Edition", "Progress", "OpenSettings",
                     "ReadTerms", "ReadPrivacy", "BackReader", "Article", "Stay", "Quit"):
            self.assertEqual(names.count(name), 1, name)
        script = (root / "tongjia.iss").read_text("utf-8-sig")
        self.assertIn(r'Source: "{#Stage}\TongjiaWizard.exe"; Flags: dontcopy', script)
        self.assertNotIn("TongjiaWizard.exe", package.inputs("full"))
        self.assertNotIn("TongjiaWizard.exe", package.inputs("keyboard"))

    def test_webview2_staging_rejects_untrusted_cache(self):
        with TemporaryDirectory() as tmp, patch.object(package, "OUT", Path(tmp)):
            cache = Path(tmp) / "webview2"
            cache.mkdir()
            for offline, filename in ((False, "MicrosoftEdgeWebview2Setup.exe"),
                                      (True, "MicrosoftEdgeWebView2RuntimeInstallerX64.exe")):
                (cache / filename).write_bytes(b"not the pinned installer")
                with self.assertRaisesRegex(ValueError, "WebView2 installer changed"):
                    package.stage_webview2(Path(tmp), offline)
                self.assertNotIn(filename, package.inputs("full"))
                self.assertNotIn(filename, package.inputs("keyboard"))

    def test_shortcut_defaults(self):
        from xml.etree import ElementTree

        root = Path(__file__).parent
        xml = ElementTree.parse(root / "wizard" / "Window.xaml")
        defaults = {e.get("{http://schemas.microsoft.com/winfx/2006/xaml}Name"): e.get("IsChecked")
                    for e in xml.iter() if e.tag.endswith("}CheckBox")}
        self.assertEqual(defaults["Desktop"], "True")
        self.assertNotEqual(defaults["Consent"], "True")
        script = (root / "tongjia.iss").read_text("utf-8-sig")
        task = next(line for line in script.splitlines() if line.startswith('Name: "desktop";'))
        self.assertNotIn("unchecked", task)
        self.assertIn("UsePreviousTasks=yes", script)

    def test_scheme_keys_match_installer(self):
        script = Path(__file__).with_name("manage.ps1").read_text("utf-8-sig")
        valid = re.search(r"\[ValidateSet\(([^)]+)\)\]\[string\]\$Scheme", script)
        self.assertIsNotNone(valid)
        keys = re.findall("'([^']+)'", valid[1])
        self.assertEqual(set(keys), {"keep", *package.SCHEMES})
        self.assertEqual(next(iter(package.SCHEMES)), "full")
        self.assertLessEqual(len(package.SCHEMES), 100)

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
        self.assertFalse(any(name.startswith("data/neural/disc_") for name in full))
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
                     "data/asr/vad/silero_vad.onnx"]:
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

    def test_model_choices_and_update_channels(self):
        keyboard = set(package.inputs("keyboard"))
        voice = set(package.inputs("full", "voice"))
        context = set(package.inputs("full", "context"))
        self.assertEqual(voice & context, keyboard)
        self.assertEqual(voice | context, set(package.inputs("full")))
        self.assertEqual(len(voice - keyboard), 4)
        self.assertEqual(len(context - keyboard), 3)
        for edition, profile in (("full", "keyboard"), ("keyboard", "voice"), ("full", "bad")):
            with self.assertRaises(ValueError):
                package.inputs(edition, profile)

    def test_setup_and_settings_use_canonical_schemes(self):
        root = package.ROOT
        engine = (root / "crates/tj-core/src/config.rs").read_text("utf8").split("pub fn as_key", 1)[1].split("}", 1)[0]
        keys = set(re.findall(r' => "([a-z_0-9]+)"', engine))
        self.assertEqual(set(package.SCHEMES), keys)
        settings = (root / "crates/tj-settings/ui/index.html").read_text("utf8")
        for key in keys - {"full"}:
            self.assertIn(f"key: '{key}'", settings)

    def test_profile_manifests(self):
        with TemporaryDirectory() as scratch:
            base = Path(scratch)
            payload = base / "payload"
            for name in package.inputs("full"):
                path = payload / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(name.encode())
            version, number = package.version()
            meta = dict(version=version, numeric=number,
                        files={n: package.digest(payload / n) for n in package.inputs("full")})
            (payload / "manifest.json").write_text(json.dumps(meta, indent=2, sort_keys=True), "utf8")
            profiles = package.layout(base, meta)
            macros = (base / "profiles.iss").read_text("utf-8-sig")
            self.assertIn('#define SchemeKeys "' + ','.join(package.SCHEMES) + '"', macros)
            self.assertEqual(set(profiles), set(package.PROFILES))
            self.assertEqual(len({v["build"] for v in profiles.values()}), 4)
            for profile, info in profiles.items():
                manifest = base / f"manifest-{profile}.json"
                self.assertEqual(info["manifest_sha256"], package.digest(manifest))
                body = json.loads(manifest.read_bytes())
                self.assertEqual(package.profile_of(body), profile)
                self.assertEqual(set(body["files"]), set(package.inputs(info["edition"], profile)))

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
