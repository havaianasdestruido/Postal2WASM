#!/usr/bin/env python3
"""Valida o artefato estatico gerado em `dist/` antes do deploy no GitHub Pages."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from html.parser import HTMLParser
from pathlib import Path


FORBIDDEN_UI_TAGS = {"h1", "h2", "h3", "h4", "h5", "h6", "header", "footer", "nav", "a", "p", "button"}


class MinimalCanvasParser(HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self.in_body = False
        self.ignore_depth = 0
        self.has_canvas = False
        self.canvas_id: str | None = None
        self.script_srcs: list[str] = []
        self.meta_tags: dict[str, str] = {}
        self.style_text: list[str] = []
        self.in_style = False
        self.forbidden_tags_found: list[str] = []
        self.visible_text: list[str] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        attr_map = dict(attrs)
        if tag == "body":
            self.in_body = True
        elif tag == "style":
            self.in_style = True
            self.ignore_depth += 1
        elif tag == "script":
            self.ignore_depth += 1
            if "src" in attr_map and attr_map["src"]:
                self.script_srcs.append(attr_map["src"])
        elif tag == "meta" and attr_map.get("name") and attr_map.get("content"):
            self.meta_tags[attr_map["name"]] = attr_map["content"]

        if self.in_body:
            if tag == "canvas":
                self.has_canvas = True
                self.canvas_id = attr_map.get("id")
            elif tag in FORBIDDEN_UI_TAGS:
                self.forbidden_tags_found.append(tag)

    def handle_endtag(self, tag: str) -> None:
        if tag == "body":
            self.in_body = False
        elif tag == "style":
            self.in_style = False
            self.ignore_depth = max(0, self.ignore_depth - 1)
        elif tag == "script":
            self.ignore_depth = max(0, self.ignore_depth - 1)

    def handle_data(self, data: str) -> None:
        if self.in_style:
            self.style_text.append(data)
        elif self.in_body and self.ignore_depth == 0:
            stripped = data.strip()
            if stripped:
                self.visible_text.append(stripped)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def check_hashed_asset(dist_dir: Path, rel_path: str) -> None:
    clean = rel_path.removeprefix("./")
    file_path = dist_dir / clean
    if not file_path.is_file():
        raise AssertionError(f"Asset nao encontrado em dist/: {clean}")
    m = re.search(r"\.([0-9a-f]{12})\.[^.]+$", file_path.name)
    if not m:
        raise AssertionError(f"Asset sem hash de 12 hex chars no nome: {clean}")
    expected_prefix = m.group(1)
    actual_prefix = sha256_file(file_path)[:12]
    if expected_prefix != actual_prefix:
        raise AssertionError(f"Hash divergente para {clean}: nome={expected_prefix}, sha256={actual_prefix}")


def main() -> int:
    parser = argparse.ArgumentParser(description="Verifica integridade do bundle dist/.")
    parser.add_argument("dist_dir", nargs="?", default="dist", help="Caminho de dist/")
    parser.add_argument("--require-fork-sha", action="store_true", help="Exige forkSha de 40 hex chars")
    parser.add_argument("--expected-fork-sha", default=None, help="SHA esperado do fork")
    parser.add_argument("--require-wasm", action="store_true", help="Exige artefato .wasm no bundle")
    parser.add_argument(
        "--require-wasm-glue",
        action="store_true",
        help="Exige glue ESM do wasm-bindgen no bundle (Fase 03)",
    )
    args = parser.parse_args()

    dist_dir = Path(args.dist_dir).resolve()
    if not dist_dir.is_dir():
        print(f"Erro: pasta dist nao encontrada: {dist_dir}", file=sys.stderr)
        return 1

    # 1. .nojekyll
    if not (dist_dir / ".nojekyll").is_file():
        print("Erro: dist/.nojekyll ausente", file=sys.stderr)
        return 1

    # 2. index.html
    index_path = dist_dir / "index.html"
    if not index_path.is_file():
        print("Erro: dist/index.html ausente", file=sys.stderr)
        return 1
    html_parser = MinimalCanvasParser()
    html_parser.feed(index_path.read_text(encoding="utf-8"))

    if not html_parser.has_canvas or html_parser.canvas_id != "canvas":
        print("Erro: index.html precisa conter <canvas id=\"canvas\">", file=sys.stderr)
        return 1
    if html_parser.forbidden_tags_found:
        print(f"Erro: tags de UI nao permitidas em index.html: {html_parser.forbidden_tags_found}", file=sys.stderr)
        return 1
    if html_parser.visible_text:
        print(f"Erro: texto visivel nao permitido em index.html: {html_parser.visible_text}", file=sys.stderr)
        return 1

    styles = "\n".join(html_parser.style_text)
    for required_css in ("100vw", "100vh", "margin: 0", "overflow: hidden"):
        if required_css.replace(" ", "") not in styles.replace(" ", ""):
            print(f"Erro: CSS minimo ausente em index.html: {required_css}", file=sys.stderr)
            return 1

    if not html_parser.script_srcs:
        print("Erro: nenhum <script src=...> encontrado em index.html", file=sys.stderr)
        return 1
    for src in html_parser.script_srcs:
        check_hashed_asset(dist_dir, src)

    # 3. build-info.json
    build_info_path = dist_dir / "build-info.json"
    if not build_info_path.is_file():
        print("Erro: dist/build-info.json ausente", file=sys.stderr)
        return 1
    build_info = json.loads(build_info_path.read_text(encoding="utf-8"))
    if args.require_fork_sha:
        fork_sha = build_info.get("forkSha")
        if not isinstance(fork_sha, str) or not re.fullmatch(r"[0-9a-f]{40}", fork_sha):
            print(f"Erro: forkSha invalido em build-info.json: {fork_sha!r}", file=sys.stderr)
            return 1
    if args.expected_fork_sha and build_info.get("forkSha") != args.expected_fork_sha:
        print(
            f"Erro: forkSha divergente: esperado={args.expected_fork_sha}, obtido={build_info.get('forkSha')}",
            file=sys.stderr,
        )
        return 1

    assets = build_info.get("assets", {})
    check_hashed_asset(dist_dir, assets["loader"])
    if args.require_wasm or "wasm" in assets:
        if "wasm" not in assets:
            print("Erro: assets.wasm ausente em build-info.json", file=sys.stderr)
            return 1
        check_hashed_asset(dist_dir, assets["wasm"])
        if html_parser.meta_tags.get("p2-wasm") != f"./{assets['wasm']}":
            print("Erro: meta[name='p2-wasm'] em index.html nao corresponde a build-info.json", file=sys.stderr)
            return 1
    if args.require_wasm_glue or "wasmGlue" in assets:
        if "wasmGlue" not in assets:
            print("Erro: assets.wasmGlue ausente em build-info.json", file=sys.stderr)
            return 1
        check_hashed_asset(dist_dir, assets["wasmGlue"])
        if html_parser.meta_tags.get("p2-wasm-glue") != f"./{assets['wasmGlue']}":
            print(
                "Erro: meta[name='p2-wasm-glue'] em index.html nao corresponde a build-info.json",
                file=sys.stderr,
            )
            return 1
        glue_path = dist_dir / assets["wasmGlue"]
        if "postal2_start" not in glue_path.read_text(encoding="utf-8"):
            print("Erro: glue wasm-bindgen sem export postal2_start", file=sys.stderr)
            return 1
    for script_asset in assets.get("scripts", []):
        check_hashed_asset(dist_dir, script_asset)
    # Fase 07: AudioWorklet (o runtime o carrega por `audioWorklet.addModule`).
    if "audioWorklet" in assets:
        check_hashed_asset(dist_dir, assets["audioWorklet"])
        if html_parser.meta_tags.get("p2-audio-worklet") != f"./{assets['audioWorklet']}":
            print(
                "Erro: meta[name='p2-audio-worklet'] em index.html nao corresponde a build-info.json",
                file=sys.stderr,
            )
            return 1
        worklet_text = (dist_dir / assets["audioWorklet"]).read_text(encoding="utf-8")
        for required in ("registerProcessor", "p2-limiter", "process("):
            if required not in worklet_text:
                print(
                    f"Erro: AudioWorklet sem '{required}' ({assets['audioWorklet']})",
                    file=sys.stderr,
                )
                return 1

    # 4. sw.js
    sw_path = dist_dir / "sw.js"
    if not sw_path.is_file():
        print("Erro: dist/sw.js ausente", file=sys.stderr)
        return 1
    sw_text = sw_path.read_text(encoding="utf-8")
    if "__BUILD_HASH__" in sw_text or "__PRECACHE_URLS__" in sw_text:
        print("Erro: placeholders nao substituidos em dist/sw.js", file=sys.stderr)
        return 1
    for required_sw in ("caches.open", "cache.match", "cache.put", "skipWaiting", "clients.claim"):
        if required_sw not in sw_text:
            print(f"Erro: logica esperada ausente em dist/sw.js: {required_sw}", file=sys.stderr)
            return 1

    m = re.search(r"const PRECACHE_URLS = (\[.*?\]);", sw_text)
    if not m:
        print("Erro: PRECACHE_URLS nao encontrado em dist/sw.js", file=sys.stderr)
        return 1
    precache_urls = json.loads(m.group(1))
    for url in precache_urls:
        if url == "./":
            continue
        target = dist_dir / url.removeprefix("./")
        if not target.is_file():
            print(f"Erro: URL de PRECACHE_URLS ausente em dist/: {url}", file=sys.stderr)
            return 1

    print(f"Verificacao OK: {dist_dir} ({len(precache_urls)} entradas no precache)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
