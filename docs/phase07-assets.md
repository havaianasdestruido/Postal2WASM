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
manifest path, byte count, and SHA-256 digest. The curated source files live
in `game-assets/` and CI packages them directly; save files, user settings,
movies, and dialog libraries are excluded.

The selected source install is the machine's Steam `POSTAL2Complete`
directory. The repository asset set is limited to the runtime script packages,
Entry and Startup maps, the first Monday map, non-dialogue gameplay sound
packages, and OGG music. The full install scan is about 4.6 GB; the selected
set is about 145 MB so the Pages artifact remains below its documented cap.

The integration test parses the installed map and audio packages, extracts
the actual `WeaponSounds.pistol_fire` RIFF payload, compiles the full script
fork, and boots Entry through the VM. The Monday map currently gets parsed by
the package test; its full headless boot is not yet fast enough to use as the
Phase 07 smoke map.
