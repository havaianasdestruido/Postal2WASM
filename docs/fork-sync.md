# Sync automático com o fork `havaianasdestruido/p2unrealscript`

Conforme a [ADR-004](adr/ADR-004.md), o código UnrealScript (`.uc`) permanece exclusivamente no fork `havaianasdestruido/p2unrealscript` (branch `master`).

## Como o sync funciona

1. **Disparo imediato (`repository_dispatch`):** todo `push` em `master` no fork envia o evento `p2script-updated` para `havaianasdestruido/Postal2WASM`, acionando `.github/workflows/build-deploy.yml`.
2. **Rede de segurança (`schedule`):** o workflow `build-deploy.yml` roda a cada 6 horas (`0 */6 * * *`) caso algum dispatch falhe.
3. **Manual / PR:** `workflow_dispatch` e `push` em `main` também acionam build + deploy (`pull_request` executa apenas o job `build` para validação).

## Configuração no fork (`havaianasdestruido/p2unrealscript`)

1. Crie um **Fine-grained Personal Access Token** em GitHub (`Settings → Developer settings → Personal access tokens → Fine-grained tokens`):
   - **Repository access:** `Only select repositories` → `havaianasdestruido/Postal2WASM`
   - **Permissions (Repository):** `Contents: Read and write` (necessário para o endpoint `/repos/.../dispatches`)
2. No repositório `havaianasdestruido/p2unrealscript`, acesse `Settings → Secrets and variables → Actions` e crie o secret `WASM_DISPATCH_TOKEN` com o valor do PAT.
3. Copie [`docs/fork/notify-wasm.yml`](fork/notify-wasm.yml) para `.github/workflows/notify-wasm.yml` na branch `master` do fork `havaianasdestruido/p2unrealscript`.

## Verificação após deploy

- O arquivo `build-info.json` publicado no Pages registra `forkSha`, `wasmSha`, `builtAt` e o inventário de scripts/assets.
- No navegador, o `loader.<hash>.js` registra essas informações apenas no console (`[Postal2WASM] build-info`), mantendo a página 100% canvas sem texto visível.
