# scripts/

Helpers de CI e empacotamento estático (Phase 01+):

- `build_site.py`: gera `dist/` a partir de `web/`, do `.wasm` otimizado e dos artefatos de scripts em `.build/scripts/`, aplicando hash SHA-256 nos nomes, gravando `build-info.json` com SHA do fork e metadados compactos do compilador, e gerando `sw.js` com estratégia *stale-while-revalidate*.
- `verify_dist.py`: valida `dist/` antes do upload/deploy no GitHub Pages (canvas mínimo sem texto visível, hashes dos assets, `build-info.json` e `PRECACHE_URLS` do Service Worker).
- `test_pipeline.py`: testes unitários para `build_site.py` e `verify_dist.py`.

No CI, `tools/uscc` testa e compila o checkout do fork para IR `.usir.json` antes do bundle. Confira `tools/uscc/README.md` para os limites de compatibilidade e o gate de Phase 02 ainda pendente. O artefato inclui o `compile-report.json`, que deixa explícito quando não há exports originais para comparação.
