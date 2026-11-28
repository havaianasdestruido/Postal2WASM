# scripts/

Helpers de CI e empacotamento estático (Phase 01+):

- `build_site.py`: gera `dist/` a partir de `web/`, do `.wasm` otimizado e dos artefatos de scripts em `.build/scripts/`, aplicando hash SHA-256 nos nomes dos arquivos, gravando `build-info.json` (incluindo o SHA do fork `p2unrealscript`) e gerando `sw.js` com estratégia *stale-while-revalidate*.
- `verify_dist.py`: valida `dist/` antes do upload/deploy no GitHub Pages (canvas mínimo sem texto visível, hashes dos assets, `build-info.json` e `PRECACHE_URLS` do Service Worker).
- `test_pipeline.py`: testes unitários para `build_site.py` e `verify_dist.py`.
