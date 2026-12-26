"""Offline tests for the download and extraction path."""
import hashlib
import io
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch
import zipfile

import fetch_models as models


class Reply(io.BytesIO):
    status = 200


class TestModels(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.name = 'data/neural/test.ort'
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, 'w') as z:
            z.writestr(self.name, b'model')
        self.data = buf.getvalue()
        digest = hashlib.sha256(self.data).hexdigest()
        self.pack = dict(name='test', file='test.zip', size=len(self.data),
                         sha256=digest, sample_sha256=digest,
                         files={self.name: hashlib.sha256(b'model').hexdigest()})

    def test_fast_source_then_fallback_on_bad_hash(self):
        downloads = []

        def server(url, headers, timeout):
            if 'Range' in headers:
                if 'github.com' in url:
                    time.sleep(0.1)
                return Reply(self.data)
            downloads.append(url)
            if 'cnb.cool' in url:
                return Reply(b'?' * len(self.data))
            return Reply(self.data)

        with patch.object(models, 'request', server):
            self.assertTrue(models.install(self.root, 'v1', self.pack))
            self.assertIn('cnb.cool', downloads[0])
            self.assertIn('github.com', downloads[-1])
            self.assertEqual((self.root / self.name).read_bytes(), b'model')
        with patch.object(models, 'request', side_effect=AssertionError):
            self.assertTrue(models.install(self.root, 'v1', self.pack))

    def test_connections_fail_and_incomplete_files_never_land(self):
        def server(url, headers, timeout):
            if 'github.com' in url:
                raise TimeoutError()
            return Reply(b'incomplete')

        with patch.object(models, 'request', server), self.assertRaises(ValueError):
            models.install(self.root, 'v1', self.pack)
        self.assertEqual(list(self.root.iterdir()), [])

    def test_check_and_local_changes(self):
        model = self.root / self.name
        model.parent.mkdir(parents=True)
        model.write_bytes(b'custom')
        with patch.object(models, 'request', side_effect=AssertionError):
            self.assertFalse(models.install(self.root, 'v1', self.pack, check=True))
            with self.assertRaises(ValueError):
                models.install(self.root, 'v1', self.pack)
        self.assertEqual(model.read_bytes(), b'custom')

    def test_retired_files_are_verified_but_never_installed(self):
        name = "data/neural/retired.ort"
        archive = self.root / "sample.zip"
        with zipfile.ZipFile(archive, 'w') as z:
            z.writestr(self.name, b'model')
            z.writestr(name, b'old')
        self.pack['archive_only'] = {name: hashlib.sha256(b'old').hexdigest()}
        folder = self.root / 'extracted'
        models.unpack(archive, self.pack, folder)
        self.assertFalse((folder / name).exists())
        self.assertTrue(models.install(folder, 'v1', self.pack, check=True))
        self.pack['archive_only'][name] = '0' * 64
        with self.assertRaisesRegex(ValueError, 'bad file'):
            models.unpack(archive, self.pack, self.root / 'bad')

    def test_manifest_and_paths(self):
        archive = self.root / 'test.zip'
        archive.write_bytes(self.data)
        self.pack['files'][self.name] = '0' * 64
        with self.assertRaises(ValueError):
            models.unpack(archive, self.pack, self.root / 'tmp')
        self.pack['files']['data/neural/extra'] = '0' * 64
        with self.assertRaises(ValueError):
            models.unpack(archive, self.pack, self.root)
        for name in ('data/neural/../../escape', 'data/neural/C:stream',
                     'data/neural/..\\a', 'data/elsewhere/test', '/abs'):
            with self.assertRaises(ValueError):
                models.target(self.root, name)

    def test_pinned_mirrors_and_manifest(self):
        meta = models.load('models.json')
        self.assertEqual(meta['schema'], 1)
        names = [p['name'] for p in meta['packages']]
        for required in ('keyboard', 'tons', 'voice'):
            self.assertIn(required, names)
        for pack in meta['packages']:
            for key in ('sha256', 'sample_sha256'):
                self.assertRegex(pack[key], '^[a-f0-9]{64}$')
            for path in pack['files']:
                models.target(self.root, path)
            urls = models.mirrors(meta['tag'], pack['file'])
            self.assertTrue(urls['cnb'].startswith(
                'https://cnb.cool/NTZ-333/TongjiaIME-Models/-/releases/download/'))
            self.assertTrue(urls['github'].startswith(
                'https://github.com/3threes/TongjiaIME-Models/releases/download/'))
            self.assertTrue(urls['cnb-legacy'].startswith(
                'https://cnb.cool/NTZ-333/TongjiaIME/-/releases/download/'))
            self.assertTrue(urls['github-legacy'].startswith(
                'https://github.com/3threes/TongjiaIME/releases/download/'))


if __name__ == '__main__':
    unittest.main()
