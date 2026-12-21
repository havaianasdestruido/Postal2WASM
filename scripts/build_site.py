#!/usr/bin/env python3
"""Monta o bundle estatico em `dist/` com nomes com hash, build-info.json e Service Worker."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def hashed_filename(path: Path, digest: str, length: int = 12) -> str:
    return f"{path.stem}.{digest[:length]}{path.suffix}"


def git_output(repo_dir: Path, *args: str) -> str | None:
    if not repo_dir.exists():
        return None
    try:
        res = subprocess.run(
            ["git", "-C", str(repo_dir), *args],
            check=True,
            capture_output=True,
            text=True,
        )
        out = res.stdout.strip()
        return out if out else None
    except (subprocess.CalledProcessError, FileNotFoundError):
        return None


def main() -> int:
    parser = argparse.ArgumentParser(description="Build Postal2WASM static Pages bundle.")
    parser.add_argument("--repo-root", default=".", help="Raiz do repositorio Postal2WASM")
    parser.add_argument("--web-dir", default="web", help="Pasta fonte web/")
    parser.add_argument("--out-dir", default="dist", help="Pasta de saida dist/")
    parser.add_argument("--wasm-file", default=None, help="Arquivo .wasm compilado (opcional)")
    parser.add_argument(
        "--wasm-glue-file",
        default=None,
        help="Glue ESM gerado por wasm-bindgen (postal2_runtime.js) para a Fase 03 (opcional)",
    )
    parser.add_argument("--scripts-dir", default=None, help="Pasta com artefatos de scripts")
    parser.add_argument("--assets-dir", default=os.environ.get("P2_ASSET_DIR"), help="Raiz dos pacotes UE2 de Postal 2 (ou P2_ASSET_DIR)")
    parser.add_argument("--asset-roots", default="System,Maps,Sounds,Music", help="Top-level asset folders under --assets-dir (comma-separated)")
    parser.add_argument(
        "--asset-paths",
        default="System/*.u;Maps/Entry.fuk;Maps/Startup.fuk;Maps/suburbs-1.fuk;Sounds/*Sounds.uax;Sounds/LevelSounds*.uax;Sounds/WeaponSounds.uax;Sounds/AmbientSounds.uax;Sounds/AnimalSounds.uax;Music/*.ogg",
        help="Semicolon-separated package glob allowlist relative to --assets-dir",
    )
    parser.add_argument("--require-game-assets", action="store_true", help="Falha se mapas ou audio UE2 nao forem fornecidos")
    parser.add_argument("--fork-dir", default="p2script", help="Checkout do fork p2unrealscript")
    parser.add_argument("--wasm-repo", default=os.environ.get("GITHUB_REPOSITORY", "havaianasdestruido/Postal2WASM"))
    parser.add_argument("--fork-repo", default="havaianasdestruido/p2unrealscript")
    parser.add_argument("--fork-ref", default="master")
    parser.add_argument("--trigger", default=os.environ.get("GITHUB_EVENT_NAME", "local"))
    parser.add_argument("--run-id", default=os.environ.get("GITHUB_RUN_ID"))
    args = parser.parse_args()

    repo_root = Path(args.repo_root).resolve()
    web_dir = (repo_root / args.web_dir).resolve() if not Path(args.web_dir).is_absolute() else Path(args.web_dir)
    out_dir = (repo_root / args.out_dir).resolve() if not Path(args.out_dir).is_absolute() else Path(args.out_dir)
    fork_dir = (repo_root / args.fork_dir).resolve() if not Path(args.fork_dir).is_absolute() else Path(args.fork_dir)

    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    precache_urls: list[str] = ["./", "./index.html", "./build-info.json"]
    assets: dict[str, object] = {}

    # 1. Runtime WASM com hash no nome
    wasm_meta_tag = ""
    if args.wasm_file:
        wasm_src = Path(args.wasm_file)
        if not wasm_src.is_absolute():
            wasm_src = repo_root / wasm_src
        if not wasm_src.is_file():
            print(f"Erro: arquivo WASM nao encontrado: {wasm_src}", file=sys.stderr)
            return 1
        wasm_digest = sha256_file(wasm_src)
        wasm_name = hashed_filename(Path("postal2_runtime.wasm"), wasm_digest)
        shutil.copy2(wasm_src, out_dir / wasm_name)
        assets["wasm"] = wasm_name
        precache_urls.append(f"./{wasm_name}")
        wasm_meta_tag = f'<meta name="p2-wasm" content="./{wasm_name}">\n'

    # 1b. Glue wasm-bindgen (ESM) com hash no nome — Fase 03
    wasm_glue_meta_tag = ""
    if args.wasm_glue_file:
        glue_src = Path(args.wasm_glue_file)
        if not glue_src.is_absolute():
            glue_src = repo_root / glue_src
        if not glue_src.is_file():
            print(f"Erro: glue wasm-bindgen nao encontrado: {glue_src}", file=sys.stderr)
            return 1
        glue_digest = sha256_file(glue_src)
        glue_name = hashed_filename(Path("postal2_runtime.js"), glue_digest)
        shutil.copy2(glue_src, out_dir / glue_name)
        assets["wasmGlue"] = glue_name
        precache_urls.append(f"./{glue_name}")
        wasm_glue_meta_tag = f'<meta name="p2-wasm-glue" content="./{glue_name}">\n'

    # 2. Artefatos de scripts compilados/indexados com hash no nome
    script_stats = None
    script_assets: list[str] = []
    script_manifest_entries: list[dict[str, object]] = []
    if args.scripts_dir:
        scripts_src = Path(args.scripts_dir)
        if not scripts_src.is_absolute():
            scripts_src = repo_root / scripts_src
        if scripts_src.is_dir():
            scripts_out = out_dir / "scripts"
            scripts_out.mkdir(parents=True, exist_ok=True)
            for item in sorted(scripts_src.iterdir()):
                if not item.is_file():
                    continue
                if item.name == "scripts-index.json":
                    try:
                        script_stats = json.loads(item.read_text(encoding="utf-8"))
                    except json.JSONDecodeError:
                        pass
                digest = sha256_file(item)
                hashed_name = hashed_filename(item, digest)
                shutil.copy2(item, scripts_out / hashed_name)
                rel = f"scripts/{hashed_name}"
                script_assets.append(rel)
                script_manifest_entries.append({
                    "path": rel,
                    "url": f"./{rel}",
                    "size": item.stat().st_size,
                    "sha256": sha256_file(item),
                })
                precache_urls.append(f"./{rel}")
    assets["scripts"] = script_assets

    # 2b. Pacotes UE2 sao mantidos fora do Git; o build os empacota a partir
    # de uma instalacao de jogo autorizada. O caminho VFS original fica no
    # manifesto, enquanto a URL distribuida inclui SHA para cache imutavel.
    game_asset_entries: list[dict[str, object]] = []
    if args.assets_dir:
        asset_root = Path(args.assets_dir)
        if not asset_root.is_absolute():
            asset_root = repo_root / asset_root
        if asset_root.is_dir():
            asset_extensions = {".u", ".utx", ".usx", ".uax", ".ukx", ".unr", ".fuk", ".umx", ".ogg", ".int", ".ini"}
            content_out = out_dir / "content"
            roots = [asset_root / name.strip() for name in args.asset_roots.split(",") if name.strip()]
            allow_patterns = [pattern.strip().replace("\\", "/") for pattern in (args.asset_paths or "").split(";") if pattern.strip()]
            for base in roots:
                if not base.is_dir():
                    continue
                for item in sorted(base.rglob("*")):
                    if not item.is_file() or item.suffix.lower() not in asset_extensions:
                        continue
                    rel = item.relative_to(asset_root).as_posix()
                    if allow_patterns and not any(Path(rel).match(pattern) for pattern in allow_patterns):
                        continue
                    payload = item.read_bytes()
                    digest = sha256_bytes(payload)
                    safe_name = Path(rel).name
                    url_path = f"content/{digest[:16]}-{safe_name}"
                    content_out.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(item, out_dir / url_path)
                    game_asset_entries.append({"path": rel, "url": f"./{url_path}", "size": len(payload), "sha256": digest})
    has_map = any(str(e["path"]).lower().endswith((".unr", ".fuk")) for e in game_asset_entries)
    has_audio = any(str(e["path"]).lower().endswith((".uax", ".umx", ".ogg")) for e in game_asset_entries)
    if args.require_game_assets and not (has_map and has_audio):
        print("Erro: assets UE2 incompletos; sao necessarios ao menos um mapa (.unr/.fuk) e audio (.uax/.umx/.ogg).", file=sys.stderr)
        return 1
    manifest = {"version": 1, "assets": script_manifest_entries + game_asset_entries}
    (out_dir / "assets-manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    assets["assetsManifest"] = "./assets-manifest.json"
    assets["gameAssets"] = {"count": len(game_asset_entries), "hasMap": has_map, "hasAudio": has_audio}
    precache_urls.append("./assets-manifest.json")

    # 3. loader.js com hash no nome
    loader_src = web_dir / "loader.js"
    if not loader_src.is_file():
        print(f"Erro: {loader_src} nao encontrado", file=sys.stderr)
        return 1
    loader_bytes = loader_src.read_bytes()
    loader_digest = sha256_bytes(loader_bytes)
    loader_name = hashed_filename(Path("loader.js"), loader_digest)
    (out_dir / loader_name).write_bytes(loader_bytes)
    assets["loader"] = loader_name
    precache_urls.append(f"./{loader_name}")

    # Browser modules are imported by stable relative URLs from the loader.
    # Include them in the offline cache alongside the hashed loader.
    browser_modules = {}
    for module_name in ("audio.mjs", "pcm-worklet.js", "keyboard_lock.mjs", "vfs_assets.mjs"):
        module_src = web_dir / module_name
        if not module_src.is_file():
            print(f"Erro: {module_src} nao encontrado", file=sys.stderr)
            return 1
        shutil.copy2(module_src, out_dir / module_name)
        browser_modules[module_name] = sha256_file(module_src)
        precache_urls.append(f"./{module_name}")
    assets["browserModules"] = browser_modules

    # 3b. AudioWorklet do Web Audio (Fase 07) com hash no nome. O runtime
    #     descobre a URL pelo `<meta name="p2-audio-worklet">`, porque
    #     `audioWorklet.addModule()` precisa de uma URL estavel e o arquivo
    #     muda de nome a cada mudanca de conteudo.
    worklet_meta_tag = ""
    worklet_src = web_dir / "audio_worklet.js"
    if worklet_src.is_file():
        worklet_bytes = worklet_src.read_bytes()
        worklet_digest = sha256_bytes(worklet_bytes)
        worklet_name = hashed_filename(Path("audio_worklet.js"), worklet_digest)
        (out_dir / worklet_name).write_bytes(worklet_bytes)
        assets["audioWorklet"] = worklet_name
        precache_urls.append(f"./{worklet_name}")
        worklet_meta_tag = f'<meta name="p2-audio-worklet" content="./{worklet_name}">\n'

    # 4. index.html minimo apontando para loader.<hash>.js e meta p2-wasm
    index_src = web_dir / "index.html"
    if not index_src.is_file():
        print(f"Erro: {index_src} nao encontrado", file=sys.stderr)
        return 1
    index_html = index_src.read_text(encoding="utf-8")
    if wasm_meta_tag or wasm_glue_meta_tag or worklet_meta_tag:
        index_html = index_html.replace(
            "</head>",
            f"{wasm_meta_tag}{wasm_glue_meta_tag}{worklet_meta_tag}</head>",
            1,
        )
    index_html, sub_count = re.subn(
        r'src=(["\'])(?:\./)?loader\.js\1',
        f'src="./{loader_name}"',
        index_html,
    )
    if sub_count != 1:
        print("Erro: nao foi possivel reescrever src do loader.js em web/index.html", file=sys.stderr)
        return 1
    (out_dir / "index.html").write_text(index_html, encoding="utf-8")

    # 5. build-info.json (SHA do fork + repo WASM)
    wasm_sha = git_output(repo_root, "rev-parse", "HEAD") or os.environ.get("GITHUB_SHA")
    wasm_ref = os.environ.get("GITHUB_REF_NAME") or git_output(repo_root, "rev-parse", "--abbrev-ref", "HEAD")
    fork_sha = git_output(fork_dir, "rev-parse", "HEAD")
    fork_commit_date = git_output(fork_dir, "show", "-s", "--format=%cI", "HEAD")

    build_info: dict[str, object] = {
        "wasmRepo": args.wasm_repo,
        "wasmSha": wasm_sha,
        "wasmShortSha": wasm_sha[:7] if wasm_sha else None,
        "wasmRef": wasm_ref,
        "forkRepo": args.fork_repo,
        "forkSha": fork_sha,
        "forkShortSha": fork_sha[:7] if fork_sha else None,
        "forkRef": args.fork_ref,
        "forkCommitDate": fork_commit_date,
        "builtAt": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "trigger": args.trigger,
        "runId": args.run_id,
        "assets": assets,
    }
    if script_stats is not None:
        build_info["scriptStats"] = script_stats

    build_info_text = json.dumps(build_info, indent=2, ensure_ascii=False) + "\n"
    (out_dir / "build-info.json").write_text(build_info_text, encoding="utf-8")

    # 6. Service Worker (stale-while-revalidate) com hash do build e manifest
    sw_src = web_dir / "sw.js"
    if not sw_src.is_file():
        print(f"Erro: {sw_src} nao encontrado", file=sys.stderr)
        return 1
    build_digest = sha256_bytes((build_info_text + index_html).encode("utf-8"))[:12]
    sw_text = sw_src.read_text(encoding="utf-8")
    sw_text, hash_subs = re.subn(
        r'/\*\s*__BUILD_HASH__\s*\*/\s*"[^"]*"',
        json.dumps(build_digest),
        sw_text,
    )
    sw_text, list_subs = re.subn(
        r'/\*\s*__PRECACHE_URLS__\s*\*/\s*\[[^\]]*\]',
        json.dumps(precache_urls),
        sw_text,
    )
    if hash_subs != 1 or list_subs != 1:
        print("Erro: placeholders __BUILD_HASH__ / __PRECACHE_URLS__ nao encontrados em web/sw.js", file=sys.stderr)
        return 1
    (out_dir / "sw.js").write_text(sw_text, encoding="utf-8")

    # 7. .nojekyll para GitHub Pages
    (out_dir / ".nojekyll").write_text("", encoding="utf-8")

    print(f"Bundle gerado em {out_dir} (buildHash={build_digest}, forkSha={fork_sha})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
