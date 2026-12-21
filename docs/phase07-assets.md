# Phase 07 game asset input

The WASM runtime needs actual Unreal package bytes in its VFS before it can
boot a map or decode the map's sound references. `assets-manifest.json` is the
bridge between the static build and that runtime: the build hashes package
files, the browser verifies each downloaded or OPFS-cached file, and
`postal2_mount_asset` mounts it before `postal2_start` boots the VM.

Build with an authorized Postal 2 installation (or an equivalent private
asset checkout):

```powershell
$env:P2_ASSET_DIR = 'C:\Games\Postal2'
python scripts/build_site.py --assets-dir $env:P2_ASSET_DIR --require-game-assets ...
```

The source tree must contain at least one `.unr`/`.fuk` map and one `.uax`,
`.umx`, or `.ogg` audio package. The strict build verifier checks every
manifest path, byte count, and SHA-256 digest. Assets remain outside Git by
default; CI must provide the source directory through its protected build
environment before it can produce a playable Phase 07 deployment.

The repository currently has no such asset directory. The Rust gameplay
tests use generated package fixtures and prove the parser/decoder contract,
but do not prove compatibility with Postal 2's shipped packages.
