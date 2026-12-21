#!/usr/bin/env python3
"""Testes unitarios para o pipeline estatico (build_site.py e verify_dist.py)."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parent.parent


class PipelineTests(unittest.TestCase):
    def _run(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, *args],
            cwd=str(REPO_ROOT),
            capture_output=True,
            text=True,
        )

    def test_uscc_verifier_checks_source_coverage(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source_root = root / "fork"
            output = root / "scripts"
            source = source_root / "Core" / "Classes" / "Object.uc"
            source.parent.mkdir(parents=True)
            output.mkdir()
            source.write_text("class Object native;\\n", encoding="utf-8")
            (output / "Core.usir.json").write_text(json.dumps({
                "format": "postal2-uscc-ir", "package": "Core", "classCount": 1,
                "classes": [{"name": "Object", "sourcePath": "Core/Classes/Object.uc", "source": "class Object native;\\n", "tokens": []}],
            }), encoding="utf-8")
            package = {"name": "Core", "irFile": "Core.usir.json", "classCount": 1}
            report = {"outputFormat": "postal2-uscc-ir", "classCount": 1, "ucFileCount": 1,
                      "packageCount": 1, "sourceDiagnosticCount": 0, "sourceDiagnostics": [],
                      "classes": [{"name": "Object", "package": "Core", "source": "Core/Classes/Object.uc"}],
                      "packages": [package]}
            index = {"outputFormat": "postal2-uscc-ir", "classCount": 1, "ucFileCount": 1,
                     "packageCount": 1, "sourceDiagnosticCount": 0, "packages": [package]}
            (output / "compile-report.json").write_text(json.dumps(report), encoding="utf-8")
            (output / "scripts-index.json").write_text(json.dumps(index), encoding="utf-8")
            result = self._run("scripts/verify_uscc.py", str(source_root), str(output))
            self.assertEqual(result.returncode, 0, result.stderr)
            report["classes"] = []
            (output / "compile-report.json").write_text(json.dumps(report), encoding="utf-8")
            result = self._run("scripts/verify_uscc.py", str(source_root), str(output))
            self.assertNotEqual(result.returncode, 0)

    def test_build_and_verify_with_hash_rotation(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_fork = tmp_path / "fork"
            fake_fork.mkdir()
            subprocess.run(["git", "init", "-q"], cwd=str(fake_fork), check=True)
            subprocess.run(["git", "config", "user.email", "ci@example.com"], cwd=str(fake_fork), check=True)
            subprocess.run(["git", "config", "user.name", "CI"], cwd=str(fake_fork), check=True)
            (fake_fork / "Test.uc").write_text("class Test extends Object;\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=str(fake_fork), check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=str(fake_fork), check=True)
            fork_sha_1 = subprocess.run(
                ["git", "-C", str(fake_fork), "rev-parse", "HEAD"],
                capture_output=True,
                text=True,
                check=True,
            ).stdout.strip()

            wasm_file = tmp_path / "postal2_runtime.wasm"
            wasm_file.write_bytes(b"\x00asm\x01\x00\x00\x00")
            scripts_dir = tmp_path / "scripts"
            scripts_dir.mkdir()
            (scripts_dir / "scripts-index.json").write_text(
                '{"usccVersion":"0.1.0","packageCount":1,"ucFileCount":1,"packages":["Core"]}\n',
                encoding="utf-8",
            )
            assets_dir = tmp_path / "game-assets"
            (assets_dir / "Maps").mkdir(parents=True)
            (assets_dir / "Sounds").mkdir()
            (assets_dir / "Maps" / "Entry.unr").write_bytes(b"test-map-package")
            (assets_dir / "Sounds" / "Weapons.uax").write_bytes(b"test-audio-package")

            dist_1 = tmp_path / "dist1"
            res = self._run(
                "scripts/build_site.py",
                "--repo-root", ".",
                "--web-dir", "web",
                "--out-dir", str(dist_1),
                "--wasm-file", str(wasm_file),
                "--scripts-dir", str(scripts_dir),
                "--assets-dir", str(assets_dir),
                "--asset-paths", "Maps/Entry.unr;Sounds/Weapons.uax",
                "--fork-dir", str(fake_fork),
            )
            self.assertEqual(res.returncode, 0, res.stderr)

            verify_res = self._run(
                "scripts/verify_dist.py",
                str(dist_1),
                "--require-fork-sha",
                "--expected-fork-sha", fork_sha_1,
                "--require-wasm",
                "--require-game-assets",
            )
            self.assertEqual(verify_res.returncode, 0, verify_res.stderr)

            info_1 = json.loads((dist_1 / "build-info.json").read_text(encoding="utf-8"))
            self.assertEqual(info_1["assets"]["gameAssets"], {"count": 2, "hasMap": True, "hasAudio": True})
            manifest = json.loads((dist_1 / "assets-manifest.json").read_text(encoding="utf-8"))
            self.assertEqual(
                {entry["path"] for entry in manifest["assets"] if not entry["path"].startswith("scripts/")},
                {"Maps/Entry.unr", "Sounds/Weapons.uax"},
            )
            self.assertTrue(any(entry["path"].startswith("scripts/") for entry in manifest["assets"]))
            first_asset = dist_1 / manifest["assets"][0]["url"].removeprefix("./")
            original_bytes = first_asset.read_bytes()
            first_asset.write_bytes(original_bytes + b"corrupt")
            corrupted_bundle = self._run(
                "scripts/verify_dist.py", str(dist_1), "--require-game-assets"
            )
            self.assertNotEqual(corrupted_bundle.returncode, 0)
            first_asset.write_bytes(original_bytes)
            for module in ("audio.mjs", "pcm-worklet.js", "keyboard_lock.mjs", "vfs_assets.mjs"):
                self.assertEqual((dist_1 / module).read_bytes(), (REPO_ROOT / "web" / module).read_bytes())
                self.assertIn(f"./{module}", (dist_1 / "sw.js").read_text(encoding="utf-8"))
                self.assertIn(module, info_1["assets"]["browserModules"])
            self.assertEqual(info_1["forkSha"], fork_sha_1)
            sw_1 = (dist_1 / "sw.js").read_text(encoding="utf-8")

            # Novo commit no fork + mudanca no wasm -> novo SHA e novo BUILD_HASH no sw.js
            (fake_fork / "Test.uc").write_text("class Test extends Object; // v2\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=str(fake_fork), check=True)
            subprocess.run(["git", "commit", "-q", "-m", "v2"], cwd=str(fake_fork), check=True)
            fork_sha_2 = subprocess.run(
                ["git", "-C", str(fake_fork), "rev-parse", "HEAD"],
                capture_output=True,
                text=True,
                check=True,
            ).stdout.strip()
            wasm_file.write_bytes(b"\x00asm\x01\x00\x00\x00\x00")

            dist_2 = tmp_path / "dist2"
            res2 = self._run(
                "scripts/build_site.py",
                "--repo-root", ".",
                "--web-dir", "web",
                "--out-dir", str(dist_2),
                "--wasm-file", str(wasm_file),
                "--scripts-dir", str(scripts_dir),
                "--assets-dir", str(assets_dir),
                "--asset-paths", "Maps/Entry.unr;Sounds/Weapons.uax",
                "--fork-dir", str(fake_fork),
            )
            self.assertEqual(res2.returncode, 0, res2.stderr)
            info_2 = json.loads((dist_2 / "build-info.json").read_text(encoding="utf-8"))
            sw_2 = (dist_2 / "sw.js").read_text(encoding="utf-8")

            self.assertEqual(info_2["forkSha"], fork_sha_2)
            self.assertNotEqual(info_1["assets"]["wasm"], info_2["assets"]["wasm"])
            self.assertNotEqual(sw_1, sw_2)

            empty_assets = tmp_path / "empty-assets"
            empty_assets.mkdir()
            missing_game_assets = self._run(
                "scripts/build_site.py",
                "--repo-root", ".",
                "--web-dir", "web",
                "--out-dir", str(tmp_path / "missing-assets-dist"),
                "--assets-dir", str(empty_assets),
                "--require-game-assets",
            )
            self.assertNotEqual(missing_game_assets.returncode, 0)

            # Verifica que verify_dist rejeita HTML com texto visivel
            (dist_2 / "index.html").write_text(
                (dist_2 / "index.html").read_text(encoding="utf-8").replace(
                    "<body>", "<body><h1>Titulo proibido</h1>"
                ),
                encoding="utf-8",
            )
            bad_verify = self._run("scripts/verify_dist.py", str(dist_2))
            self.assertNotEqual(bad_verify.returncode, 0)

    def test_wasm_glue_pipeline(self) -> None:
        """Fase 03: build_site + verify_dist com glue wasm-bindgen (ESM)."""
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)

            wasm_file = tmp_path / "postal2_runtime_bg.wasm"
            wasm_file.write_bytes(b"\x00asm\x01\x00\x00\x00")
            glue_file = tmp_path / "postal2_runtime.js"
            glue_file.write_text(
                "export function postal2_start(debug) { void debug; }\n"
                "export default async function init(opts) { void opts; }\n"
                "export { initSync };\n"
                "function initSync() {}\n",
                encoding="utf-8",
            )

            scripts_dir = tmp_path / "scripts"
            scripts_dir.mkdir()
            (scripts_dir / "scripts-index.json").write_text(
                '{"usccVersion":"0.1.0","packageCount":1,"ucFileCount":1,"packages":["Core"]}\n',
                encoding="utf-8",
            )

            fake_fork = tmp_path / "fork"
            fake_fork.mkdir()
            subprocess.run(["git", "init", "-q"], cwd=str(fake_fork), check=True)
            subprocess.run(
                ["git", "config", "user.email", "ci@example.com"], cwd=str(fake_fork), check=True
            )
            subprocess.run(["git", "config", "user.name", "CI"], cwd=str(fake_fork), check=True)
            (fake_fork / "Test.uc").write_text("class Test extends Object;\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=str(fake_fork), check=True)
            subprocess.run(
                ["git", "commit", "-q", "-m", "init"], cwd=str(fake_fork), check=True
            )

            dist = tmp_path / "dist"
            res = self._run(
                "scripts/build_site.py",
                "--repo-root", ".",
                "--web-dir", "web",
                "--out-dir", str(dist),
                "--wasm-file", str(wasm_file),
                "--wasm-glue-file", str(glue_file),
                "--scripts-dir", str(scripts_dir),
                "--fork-dir", str(fake_fork),
            )
            self.assertEqual(res.returncode, 0, res.stderr)

            info = json.loads((dist / "build-info.json").read_text(encoding="utf-8"))
            glue_name = info["assets"]["wasmGlue"]
            self.assertRegex(glue_name, r"^postal2_runtime\.[0-9a-f]{12}\.js$")
            self.assertTrue((dist / glue_name).is_file())

            index_text = (dist / "index.html").read_text(encoding="utf-8")
            self.assertIn(f'<meta name="p2-wasm-glue" content="./{glue_name}">', index_text)

            sw_text = (dist / "sw.js").read_text(encoding="utf-8")
            self.assertIn(glue_name, sw_text, "glue precisa entrar no precache do SW")

            verify_ok = self._run(
                "scripts/verify_dist.py",
                str(dist),
                "--require-wasm",
                "--require-wasm-glue",
            )
            self.assertEqual(verify_ok.returncode, 0, verify_ok.stderr)

            # Glue apontado mas apagado do bundle -> verificacao falha.
            (dist / glue_name).unlink()
            verify_bad = self._run(
                "scripts/verify_dist.py",
                str(dist),
                "--require-wasm",
                "--require-wasm-glue",
            )
            self.assertNotEqual(verify_bad.returncode, 0)

    def test_verify_requires_glue_when_asked(self) -> None:
        """`--require-wasm-glue` falha num bundle construido SEM glue."""
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            wasm_file = tmp_path / "postal2_runtime.wasm"
            wasm_file.write_bytes(b"\x00asm\x01\x00\x00\x00")
            dist = tmp_path / "dist"
            res = self._run(
                "scripts/build_site.py",
                "--repo-root", ".",
                "--web-dir", "web",
                "--out-dir", str(dist),
                "--wasm-file", str(wasm_file),
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            verify_bad = self._run(
                "scripts/verify_dist.py", str(dist), "--require-wasm-glue"
            )
            self.assertNotEqual(verify_bad.returncode, 0)


if __name__ == "__main__":
    unittest.main()
