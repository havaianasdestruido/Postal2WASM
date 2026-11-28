# Cobertura de Funcoes `native` / `intrinsic` (Phase 05)

> Gerado automaticamente por `python3 scripts/scan_natives.py <p2script> --write docs/natives.md`
> e verificado em CI com `python3 scripts/scan_natives.py p2script --check`.

## Resumo Executivo

- **Pacotes `.uc` varridos no fork:** 42 (`2325` arquivos `.uc`)
- **Classes declaradas com modificador `native`/`nativereplication`/`noexport`:** 215
- **Callables `native` / `intrinsic` declarados no fork:** **467**
- **Callables registrados em `runtime/src/vm/natives.rs`:** **467 / 467 (100.0%)**
- **Pacotes nativos externos sintetizados pela VM (stubs single-player/headless):** `IpDrv` (`InternetInfo`, `InternetLink`, `TcpLink`, `UdpLink` — 18 metodos) e `Window` (`WindowManager` — 2 metodos)
- **Pacotes de UI/Gameplay 100% em UnrealScript (0 metodos `native` proprios, executam sobre `Core`/`Engine`):** `UWindow`, `Postal2Menus`, `Postal2Game` (`GameState`, `P2GameInfoSingle`, `P2Player`), `Inventory`, `BasePeople`, `P2Base` e demais 32 pacotes

## Distribuicao por Pacote

| Pacote | Classes `native` | Callables `native` | Registrados na VM | Cobertura |
| :--- | ---: | ---: | ---: | ---: |
| `BaseFX` | 4 | 12 | 12 | 100.0% |
| `Core` | 3 | 180 | 180 | 100.0% |
| `Editor` | 4 | 14 | 14 | 100.0% |
| `Engine` | 166 | 244 | 244 | 100.0% |
| `Fire` | 7 | 0 | 0 | 100.0% |
| `FPSGame` | 13 | 6 | 6 | 100.0% |
| `Setup` | 5 | 0 | 0 | 100.0% |
| `Shell` | 4 | 0 | 0 | 100.0% |
| `UnrealEd` | 7 | 0 | 0 | 100.0% |
| `UWeb` | 2 | 11 | 11 | 100.0% |
| `UWindow` | 0 | 0 | 0 | 100.0% |
| `IpDrv` *(stub externo)* | 4 | 18 | 18 | 100.0% |
| `Window` *(stub externo)* | 1 | 2 | 2 | 100.0% |

## Pacotes Sinteticos Externos (`IpDrv` e `Window`)

| Pacote | Classe | Superclasse | Escopo na VM |
| :--- | :--- | :--- | :--- |
| `IpDrv` | `InternetInfo` | `Info` | stub single-player (ADR-005) |
| `IpDrv` | `InternetLink` | `InternetInfo` | stub single-player (ADR-005): IsDataPending, ParseURL, Resolve, GetLastError, IpAddrToString, StringToIpAddr, Validate, GetLocalIP |
| `IpDrv` | `TcpLink` | `InternetLink` | stub single-player (ADR-005): BindPort, Listen, Open, Close, IsConnected, SendText, SendBinary, ReadText, ReadBinary |
| `IpDrv` | `UdpLink` | `InternetLink` | stub single-player (ADR-005): BindPort, SendText, SendBinary, ReadText, ReadBinary |
| `Window` | `WindowManager` | `Subsystem` | stub headless WASM: IsHeadless, GetDesktopSize |

## Classes `native` sem Metodos `native` Proprios (ex.: `Fire`, `ALAudio`, `D3DDrv`)

Estas classes possuem layout/subsistema C++ no motor original (texturas procedurais de fogo/agua em `Fire`, drivers de audio/video e classes de dados em `Postal2Game`), mas **0 funcoes `native` chamadas por UnrealScript** — todas as suas propriedades e `defaultproperties` sao instanciadas normalmente no `ObjectHeap` da VM:

- **`Core` (1):** `Subsystem`
- **`Editor` (2):** `AnimNotifyProps`, `EditorEngine`
- **`Engine` (140):** `ActionMoveCamera`, `ActionPause`, `AdminBase`, `AIMarker`, `AIScript`, `Ammo`, `Ammunition`, `AnimNotify`, `AnimNotify_DestroyEffect`, `AnimNotify_Effect`, `AnimNotify_MatSubAction`, `AnimNotify_Script`, `AnimNotify_Scripted`, `AnimNotify_Sound`, `AntiPortalActor`, `AutoDoor`, `AutoLadder`, `BeamEmitter`, `BitmapMaterial`, `BlockingVolume`, `Brush`, `Camera`, `CameraEffect`, `CameraOverlay`, `CheatManager`, `ClipMarker`, `ColorModifier`, `Combiner`, `ConstantColor`, `ConstantMaterial`, `Cubemap`, `DamageType`, `Decoration`, `DecorationList`, `DecoVolumeObject`, `DefaultPhysicsVolume`, `Door`, `Engine`, `FadeColor`, `FinalBlend`, `FluidSurfaceOscillator`, `GameEngine`, `GameReplicationInfo`, `I3DL2Listener`, `Info`, `Interactions`, `InternetInfo`, `InterpolationPoint`, `Inventory`, `InventoryAttachment`, `InventorySpot`, `JumpDest`, `JumpPad`, `KActor`, `KarmaParams`, `KarmaParamsCollision`, `KarmaParamsRBFull`, `KarmaParamsSkel`, `KBSJoint`, `KCarWheelJoint`, `KConeLimit`, `Keypoint`, `KHinge`, `KTire`, `Ladder`, `LadderVolume`, `LevelLoadingView`, `LevelSummary`, `LiftCenter`, `LiftExit`, `Light`, `LineOfSightTrigger`, `LookTarget`, `MapPreviewPoint`, `MatAction`, `Material`, `MaterialSwitch`, `MatObject`, `MatSubAction`, `MeshEmitter`, `Modifier`, `MotionBlur`, `Mover`, `Mutator`, `NavigationPoint`, `Note`, `OpacityModifier`, `Palette`, `ParticleMaterial`, `PathNode`, `PhysicsVolume`, `Pickup`, `Player`, `PlayerInput`, `PlayerReplicationInfo`, `PlayerStart`, `PolyMarker`, `PotentialClimbWatcher`, `Powerups`, `Projectile`, `ReachSpec`, `RenderedMaterial`, `ReplicationInfo`, `Scout`, `Shader`, `ShadowBitmapMaterial`, `SkyZoneInfo`, `SmallNavigationPoint`, `SparkEmitter`, `SpriteEmitter`, `StaticMeshActor`, `StationaryWeapons`, `SubActionCameraEffect`, `SubActionCameraShake`, `SubActionFade`, `SubActionFOV`, `SubActionGameSpeed`, `SubActionOrientation`, `SubActionSceneSpeed`, `SubActionTrigger`, `TeamInfo`, `Teleporter`, `TerrainInfo`, `TerrainMaterial`, `TexCoordSource`, `TexEnvMap`, `TexMatrix`, `TexModifier`, `TexOscillator`, `TexPanner`, `TexRotator`, `TexScaler`, `Texture`, `Trigger`, `Triggers`, `Vehicle`, `VehiclePart`, `VertexColor`, `WarpZoneMarker`, `WeaponAttachment`
- **`Fire` (7):** `FireTexture`, `FluidTexture`, `FractalTexture`, `IceTexture`, `WaterTexture`, `WaveTexture`, `WetTexture`
- **`FPSGame` (11):** `ACTION_WaitForEvent`, `DemoContentCommandlet`, `FPSPawn`, `FPSPlayer`, `HomeNode`, `LatentScriptedAction`, `ScriptedAction`, `ScriptedController`, `ScriptedSequence`, `SongThing`, `SunCorona`
- **`Setup` (5):** `SetupDefinition`, `SetupGroup`, `SetupLink`, `SetupObject`, `SetupProduct`
- **`Shell` (4):** `CameraText`, `CameraTitle`, `SubActionSceneProps`, `SubActionTitle`
- **`UnrealEd` (7):** `AnimBrowserMesh`, `AnimEditProps`, `MeshEditProps`, `NotifyProperties`, `SequEditProps`, `SkelPrefsEditProps`, `UnrealEdEngine`

## Catalogo Completo de Callables `native` / `intrinsic` (467)

### `BaseFX` (12 callables)

| Classe | Nome | Tipo | `native(#)` | Flags | Modo | Status |
| :--- | :--- | :--- | ---: | :--- | :--- | :---: |
| `Fluid` | `PointToLineDist` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Fluid` | `VectorsInFuzz` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `P2Emitter` | `FireHurtRadius` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `P2Emitter` | `ThickLineCylinderCollide` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `StripEmitter` | `ForceInit` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `StripEmitter` | `ForceSpawn` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `StripEmitter` | `SetMaxParticles` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `StripEmitter` | `SetProjectionNormal` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `SuperSpriteEmitter` | `SetLiveParticleTimes` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `SuperSpriteEmitter` | `SetMaxParticles` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `SuperSpriteEmitter` | `SetProjectionNormal` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `SuperSpriteEmitter` | `SpawnParticleLength` | `function` | — | — | Headless / Stub Fase 06-08 | OK |

### `Core` (180 callables)

| Classe | Nome | Tipo | `native(#)` | Flags | Modo | Status |
| :--- | :--- | :--- | ---: | :--- | :--- | :---: |
| `Commandlet` | `Main` | `event` | — | — | Implementado (VM Fase 05) | OK |
| `Object` | `Abs` | `function` | 186 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Acos` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Asc` | `function` | 237 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Asin` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Atan` | `function` | 190 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Atan2` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Caps` | `function` | 235 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Ceil` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Chr` | `function` | 236 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Clamp` | `function` | 251 | static | Implementado (VM Fase 05) | OK |
| `Object` | `ClassIsChildOf` | `function` | 258 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Cos` | `function` | 188 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Disable` | `function` | 118 | — | Implementado (VM Fase 05) | OK |
| `Object` | `DynamicLoadObject` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Enable` | `function` | 117 | — | Implementado (VM Fase 05) | OK |
| `Object` | `Exp` | `function` | 191 | static | Implementado (VM Fase 05) | OK |
| `Object` | `FClamp` | `function` | 246 | static | Implementado (VM Fase 05) | OK |
| `Object` | `FileSize` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `FindFiles` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `FindObject` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `FloatSpringInterp` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Floor` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `FMax` | `function` | 245 | static | Implementado (VM Fase 05) | OK |
| `Object` | `FMin` | `function` | 244 | static | Implementado (VM Fase 05) | OK |
| `Object` | `FRand` | `function` | 195 | static | Implementado (VM Fase 05) | OK |
| `Object` | `GetAxes` | `function` | 229 | static | Implementado (VM Fase 05) | OK |
| `Object` | `GetBuildDate` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Object` | `GetCountryCode` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Object` | `GetEnum` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `GetPropertyText` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Object` | `GetStateName` | `function` | 284 | — | Implementado (VM Fase 05) | OK |
| `Object` | `GetUnAxes` | `function` | 230 | static | Implementado (VM Fase 05) | OK |
| `Object` | `GotoState` | `function` | 113 | — | Implementado (VM Fase 05) | OK |
| `Object` | `InStr` | `function` | 126 | static | Implementado (VM Fase 05) | OK |
| `Object` | `InterpCurveEval` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Invert` | `function` | 227 | static | Implementado (VM Fase 05) | OK |
| `Object` | `IsA` | `function` | 303 | — | Implementado (VM Fase 05) | OK |
| `Object` | `IsInState` | `function` | 281 | — | Implementado (VM Fase 05) | OK |
| `Object` | `Left` | `function` | 128 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Len` | `function` | 125 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Lerp` | `function` | 247 | static | Implementado (VM Fase 05) | OK |
| `Object` | `LoadFileToString` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Localize` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Log` | `function` | 231 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Log10` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Loge` | `function` | 192 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Max` | `function` | 250 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Mid` | `function` | 127 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Min` | `function` | 249 | static | Implementado (VM Fase 05) | OK |
| `Object` | `MirrorVectorByNormal` | `function` | 300 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Normal` | `function` | 226 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Normalize` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `OrthoRotation` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `PlatformIsMacOS` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Object` | `PlatformIsSteamDeck` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Object` | `PlatformIsUnix` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Object` | `PlatformIsWindows` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Object` | `Rand` | `function` | 167 | static | Implementado (VM Fase 05) | OK |
| `Object` | `ResetConfig` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Right` | `function` | 234 | static | Implementado (VM Fase 05) | OK |
| `Object` | `RLerp` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `RotRand` | `function` | 320 | static | Implementado (VM Fase 05) | OK |
| `Object` | `SaveConfig` | `function` | 536 | — | Implementado (VM Fase 05) | OK |
| `Object` | `SaveStringToFile` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `SetPropertyText` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Object` | `Sin` | `function` | 187 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Smerp` | `function` | 248 | static | Implementado (VM Fase 05) | OK |
| `Object` | `SplitString` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `SplitStringSingle` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Sqrt` | `function` | 193 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Square` | `function` | 194 | static | Implementado (VM Fase 05) | OK |
| `Object` | `StaticSaveConfig` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Tan` | `function` | 189 | static | Implementado (VM Fase 05) | OK |
| `Object` | `VectorSpringInterp` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `VLerp` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `VRand` | `function` | 252 | static | Implementado (VM Fase 05) | OK |
| `Object` | `VSize` | `function` | 225 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Warn` | `function` | 232 | static | Implementado (VM Fase 05) | OK |
| `Object` | `!=` | `operator` | 119 | static | Implementado (VM Fase 05) | OK |
| `Object` | `!=` | `operator` | 123 | static | Implementado (VM Fase 05) | OK |
| `Object` | `!=` | `operator` | 155 | static | Implementado (VM Fase 05) | OK |
| `Object` | `!=` | `operator` | 181 | static | Implementado (VM Fase 05) | OK |
| `Object` | `!=` | `operator` | 203 | static | Implementado (VM Fase 05) | OK |
| `Object` | `!=` | `operator` | 218 | static | Implementado (VM Fase 05) | OK |
| `Object` | `!=` | `operator` | 243 | static | Implementado (VM Fase 05) | OK |
| `Object` | `!=` | `operator` | 255 | static | Implementado (VM Fase 05) | OK |
| `Object` | `$` | `operator` | 112 | static | Implementado (VM Fase 05) | OK |
| `Object` | `%` | `operator` | 173 | static | Implementado (VM Fase 05) | OK |
| `Object` | `&` | `operator` | 156 | static | Implementado (VM Fase 05) | OK |
| `Object` | `&&` | `operator` | 130 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*` | `operator` | 144 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*` | `operator` | 171 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*` | `operator` | 212 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*` | `operator` | 213 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*` | `operator` | 287 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*` | `operator` | 288 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*` | `operator` | 296 | static | Implementado (VM Fase 05) | OK |
| `Object` | `**` | `operator` | 170 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*=` | `operator` | 133 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*=` | `operator` | 159 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*=` | `operator` | 182 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*=` | `operator` | 221 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*=` | `operator` | 290 | static | Implementado (VM Fase 05) | OK |
| `Object` | `*=` | `operator` | 297 | static | Implementado (VM Fase 05) | OK |
| `Object` | `+` | `operator` | 146 | static | Implementado (VM Fase 05) | OK |
| `Object` | `+` | `operator` | 174 | static | Implementado (VM Fase 05) | OK |
| `Object` | `+` | `operator` | 215 | static | Implementado (VM Fase 05) | OK |
| `Object` | `+` | `operator` | 316 | static | Implementado (VM Fase 05) | OK |
| `Object` | `+=` | `operator` | 135 | static | Implementado (VM Fase 05) | OK |
| `Object` | `+=` | `operator` | 161 | static | Implementado (VM Fase 05) | OK |
| `Object` | `+=` | `operator` | 184 | static | Implementado (VM Fase 05) | OK |
| `Object` | `+=` | `operator` | 223 | static | Implementado (VM Fase 05) | OK |
| `Object` | `+=` | `operator` | 318 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-` | `operator` | 147 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-` | `operator` | 175 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-` | `operator` | 216 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-` | `operator` | 317 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-=` | `operator` | 136 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-=` | `operator` | 162 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-=` | `operator` | 185 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-=` | `operator` | 224 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-=` | `operator` | 319 | static | Implementado (VM Fase 05) | OK |
| `Object` | `/` | `operator` | 145 | static | Implementado (VM Fase 05) | OK |
| `Object` | `/` | `operator` | 172 | static | Implementado (VM Fase 05) | OK |
| `Object` | `/` | `operator` | 214 | static | Implementado (VM Fase 05) | OK |
| `Object` | `/` | `operator` | 289 | static | Implementado (VM Fase 05) | OK |
| `Object` | `/=` | `operator` | 134 | static | Implementado (VM Fase 05) | OK |
| `Object` | `/=` | `operator` | 160 | static | Implementado (VM Fase 05) | OK |
| `Object` | `/=` | `operator` | 183 | static | Implementado (VM Fase 05) | OK |
| `Object` | `/=` | `operator` | 222 | static | Implementado (VM Fase 05) | OK |
| `Object` | `/=` | `operator` | 291 | static | Implementado (VM Fase 05) | OK |
| `Object` | `<` | `operator` | 115 | static | Implementado (VM Fase 05) | OK |
| `Object` | `<` | `operator` | 150 | static | Implementado (VM Fase 05) | OK |
| `Object` | `<` | `operator` | 176 | static | Implementado (VM Fase 05) | OK |
| `Object` | `<<` | `operator` | 148 | static | Implementado (VM Fase 05) | OK |
| `Object` | `<<` | `operator` | 275 | static | Implementado (VM Fase 05) | OK |
| `Object` | `<=` | `operator` | 120 | static | Implementado (VM Fase 05) | OK |
| `Object` | `<=` | `operator` | 152 | static | Implementado (VM Fase 05) | OK |
| `Object` | `<=` | `operator` | 178 | static | Implementado (VM Fase 05) | OK |
| `Object` | `==` | `operator` | 114 | static | Implementado (VM Fase 05) | OK |
| `Object` | `==` | `operator` | 122 | static | Implementado (VM Fase 05) | OK |
| `Object` | `==` | `operator` | 142 | static | Implementado (VM Fase 05) | OK |
| `Object` | `==` | `operator` | 154 | static | Implementado (VM Fase 05) | OK |
| `Object` | `==` | `operator` | 180 | static | Implementado (VM Fase 05) | OK |
| `Object` | `==` | `operator` | 217 | static | Implementado (VM Fase 05) | OK |
| `Object` | `==` | `operator` | 242 | static | Implementado (VM Fase 05) | OK |
| `Object` | `==` | `operator` | 254 | static | Implementado (VM Fase 05) | OK |
| `Object` | `>` | `operator` | 116 | static | Implementado (VM Fase 05) | OK |
| `Object` | `>` | `operator` | 151 | static | Implementado (VM Fase 05) | OK |
| `Object` | `>` | `operator` | 177 | static | Implementado (VM Fase 05) | OK |
| `Object` | `>=` | `operator` | 121 | static | Implementado (VM Fase 05) | OK |
| `Object` | `>=` | `operator` | 153 | static | Implementado (VM Fase 05) | OK |
| `Object` | `>=` | `operator` | 179 | static | Implementado (VM Fase 05) | OK |
| `Object` | `>>` | `operator` | 149 | static | Implementado (VM Fase 05) | OK |
| `Object` | `>>` | `operator` | 276 | static | Implementado (VM Fase 05) | OK |
| `Object` | `>>>` | `operator` | 196 | static | Implementado (VM Fase 05) | OK |
| `Object` | `@` | `operator` | 168 | static | Implementado (VM Fase 05) | OK |
| `Object` | `^` | `operator` | 157 | static | Implementado (VM Fase 05) | OK |
| `Object` | `^^` | `operator` | 131 | static | Implementado (VM Fase 05) | OK |
| `Object` | `ClockwiseFrom` | `operator` | — | static | Implementado (VM Fase 05) | OK |
| `Object` | `Cross` | `operator` | 220 | static | Implementado (VM Fase 05) | OK |
| `Object` | `Dot` | `operator` | 219 | static | Implementado (VM Fase 05) | OK |
| `Object` | `\|` | `operator` | 158 | static | Implementado (VM Fase 05) | OK |
| `Object` | `\|\|` | `operator` | 132 | static | Implementado (VM Fase 05) | OK |
| `Object` | `~=` | `operator` | 124 | static | Implementado (VM Fase 05) | OK |
| `Object` | `~=` | `operator` | 210 | static | Implementado (VM Fase 05) | OK |
| `Object` | `++` | `postoperator` | 139 | static | Implementado (VM Fase 05) | OK |
| `Object` | `++` | `postoperator` | 165 | static | Implementado (VM Fase 05) | OK |
| `Object` | `--` | `postoperator` | 140 | static | Implementado (VM Fase 05) | OK |
| `Object` | `--` | `postoperator` | 166 | static | Implementado (VM Fase 05) | OK |
| `Object` | `!` | `preoperator` | 129 | static | Implementado (VM Fase 05) | OK |
| `Object` | `++` | `preoperator` | 137 | static | Implementado (VM Fase 05) | OK |
| `Object` | `++` | `preoperator` | 163 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-` | `preoperator` | 143 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-` | `preoperator` | 169 | static | Implementado (VM Fase 05) | OK |
| `Object` | `-` | `preoperator` | 211 | static | Implementado (VM Fase 05) | OK |
| `Object` | `--` | `preoperator` | 138 | static | Implementado (VM Fase 05) | OK |
| `Object` | `--` | `preoperator` | 164 | static | Implementado (VM Fase 05) | OK |
| `Object` | `~` | `preoperator` | 141 | static | Implementado (VM Fase 05) | OK |

### `Editor` (14 callables)

| Classe | Nome | Tipo | `native(#)` | Flags | Modo | Status |
| :--- | :--- | :--- | ---: | :--- | :--- | :---: |
| `BrushBuilder` | `BadParameters` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `BeginBrush` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `EndBrush` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `GetPolyCount` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `GetVertex` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `GetVertexCount` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `Poly3i` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `Poly4i` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `PolyBegin` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `PolyEnd` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `Polyi` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `Vertex3f` | `function` | — | — | Stub SP (ADR-005) | OK |
| `BrushBuilder` | `Vertexv` | `function` | — | — | Stub SP (ADR-005) | OK |
| `MaterialFactory` | `ConsoleCommand` | `function` | — | — | Stub SP (ADR-005) | OK |

### `Engine` (244 callables)

| Classe | Nome | Tipo | `native(#)` | Flags | Modo | Status |
| :--- | :--- | :--- | ---: | :--- | :--- | :---: |
| `Actor` | `DemoPlaySound` | `event` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `AddSpawnProperty` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `AnimBlendParams` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `AnimBlendToAlpha` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `AnimIsInGroup` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `AttachToBone` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `AutonomousPhysics` | `function` | 3971 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `ClearLodStaticMesh` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `ConsoleCommand` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `DeleteLodStaticMesh` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `Destroy` | `function` | 279 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `DetachFromBone` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `DoesMapExist` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `EnableChannelNotify` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `Error` | `function` | 233 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `FastTrace` | `function` | 548 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `FinishAnim` | `function` | 261 | latent | Implementado (VM Fase 05) | OK |
| `Actor` | `FinishInterpolation` | `function` | 301 | latent | Implementado (VM Fase 05) | OK |
| `Actor` | `FreezeAnimAt` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetAnimParams` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetBoneCoords` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetBoneRotation` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetCacheEntry` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetDefaultAnim` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetMapName` | `function` | 539 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetNextInt` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetNextIntDesc` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetNextSkin` | `function` | 545 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetNotifyChannel` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetRenderBoundingSphere` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetRootLocation` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetRootLocationDelta` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetRootRotation` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetRootRotationDelta` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetSoundDuration` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `GetURLMap` | `function` | 547 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `HasAnim` | `function` | 263 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `HurtRadius` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `HurtRadiusEX` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `IsAnimating` | `function` | 282 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `IsTweening` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KAddForce` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KAddImpulse` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KAddTorque` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KDisableCollision` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KDisableKarma` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KEnableCollision` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KFreezeRagdoll` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KGetCOMOffset` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KGetCOMPosition` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KGetDampingProps` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KGetFriction` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KGetImpactThreshold` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KGetInertiaTensor` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KGetMass` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KGetRestitution` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KSetBlockKarma` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KSetCOMOffset` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KSetDampingProps` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KSetFriction` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KSetImpactThreshold` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KSetInertiaTensor` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KSetMass` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KSetRestitution` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KSetSkelVel` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KSetStayUpright` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `KWake` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `LinkMesh` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `LinkSkelAnim` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `LockRootMotion` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `LoopAnim` | `function` | 260 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `MakeNoise` | `function` | 512 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `Move` | `function` | 266 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `MoveCacheEntry` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `MoveSmooth` | `function` | 3969 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `OnlyAffectPawns` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `PlayAnim` | `function` | 259 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `PlayAnimAt` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `PlayerCanSeeMe` | `function` | 532 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `PlayFlashbangSound` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `PlayMusic` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `PlayMusicAttenuate` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `PlayOwnedSound` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `PlaySound` | `function` | 264 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetBase` | `function` | 298 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetBoneDirection` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetBoneLocation` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetBoneRotation` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetBoneScale` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetCollision` | `function` | 262 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetCollisionSize` | `function` | 283 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetDrawScale` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetDrawScale3D` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetDrawType` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetLocation` | `function` | 267 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetLodStaticMesh` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetOwner` | `function` | 272 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetPhysics` | `function` | 3970 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetRelativeLocation` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetRelativeRotation` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetRotation` | `function` | 299 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetStaticMesh` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `SetTimer` | `function` | 280 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `Sleep` | `function` | 256 | latent | Implementado (VM Fase 05) | OK |
| `Actor` | `Spawn` | `function` | 278 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `StopAllMusic` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `StopAnimating` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `StopMusic` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Actor` | `Trace` | `function` | 277 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `TweenAnim` | `function` | 294 | — | Implementado (VM Fase 05) | OK |
| `Actor` | `AllActors` | `iterator` | 304 | iterator | Implementado (VM Fase 05) | OK |
| `Actor` | `BasedActors` | `iterator` | 306 | iterator | Implementado (VM Fase 05) | OK |
| `Actor` | `ChildActors` | `iterator` | 305 | iterator | Implementado (VM Fase 05) | OK |
| `Actor` | `CollidingActors` | `iterator` | 321 | iterator | Implementado (VM Fase 05) | OK |
| `Actor` | `DynamicActors` | `iterator` | 313 | iterator | Implementado (VM Fase 05) | OK |
| `Actor` | `RadiusActors` | `iterator` | 310 | iterator | Implementado (VM Fase 05) | OK |
| `Actor` | `TouchingActors` | `iterator` | 307 | iterator | Implementado (VM Fase 05) | OK |
| `Actor` | `TraceActors` | `iterator` | 309 | iterator | Implementado (VM Fase 05) | OK |
| `Actor` | `VisibleActors` | `iterator` | 311 | iterator | Implementado (VM Fase 05) | OK |
| `Actor` | `VisibleCollidingActors` | `iterator` | 312 | iterator | Implementado (VM Fase 05) | OK |
| `Actor` | `*` | `operator` | 550 | static | Implementado (VM Fase 05) | OK |
| `Actor` | `*` | `operator` | 552 | static | Implementado (VM Fase 05) | OK |
| `Actor` | `+` | `operator` | 551 | static | Implementado (VM Fase 05) | OK |
| `Actor` | `-` | `operator` | 549 | static | Implementado (VM Fase 05) | OK |
| `AIController` | `WaitToSeeEnemy` | `function` | 510 | latent | Implementado (VM Fase 05) | OK |
| `Canvas` | `Draw3DLine` | `function` | 483 | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `DrawActor` | `function` | 467 | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `DrawPortal` | `function` | 480 | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `DrawText` | `function` | 465 | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `DrawTextClipped` | `function` | 469 | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `DrawTile` | `function` | 466 | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `DrawTileClipped` | `function` | 468 | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `GetCameraLocation` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `ScreenToWorld` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `StrLen` | `function` | 464 | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `TextSize` | `function` | 470 | — | Headless / Stub Fase 06-08 | OK |
| `Canvas` | `WorldToScreen` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Controller` | `actorReachable` | `function` | 520 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `AddController` | `function` | 529 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `CanSee` | `function` | 533 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `ClearPaths` | `function` | 522 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `EAdjustJump` | `function` | 523 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `EndClimbLadder` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Controller` | `FindBestInventoryPath` | `function` | 540 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `FindPathTo` | `function` | 518 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `FindPathToward` | `function` | 517 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `FindPathTowardNearest` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Controller` | `FindRandomDest` | `function` | 525 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `FinishRotation` | `function` | 508 | latent | Implementado (VM Fase 05) | OK |
| `Controller` | `InLatentExecution` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Controller` | `LineOfSightTo` | `function` | 514 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `MoveTo` | `function` | 500 | latent | Implementado (VM Fase 05) | OK |
| `Controller` | `MoveToward` | `function` | 502 | latent | Implementado (VM Fase 05) | OK |
| `Controller` | `PickAnyTarget` | `function` | 534 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `PickTarget` | `function` | 531 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `PickWallAdjust` | `function` | 526 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `pointReachable` | `function` | 521 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `RemoveController` | `function` | 530 | — | Implementado (VM Fase 05) | OK |
| `Controller` | `StopWaiting` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Controller` | `WaitForLanding` | `function` | 527 | latent | Implementado (VM Fase 05) | OK |
| `Emitter` | `Kill` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `FileLog` | `CloseLog` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `FileLog` | `Logf` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `FileLog` | `OpenLog` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `FluidSurfaceInfo` | `Pling` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `GameInfo` | `DeleteSave` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `GameInfo` | `GetNetworkNumber` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `GameInfo` | `ParseKillMessage` | `function` | — | static | Implementado (VM Fase 05) | OK |
| `GameStats` | `GetMapFileName` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `HUD` | `Draw3DLine` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Interaction` | `ConsoleCommand` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Interaction` | `Initialize` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Interaction` | `ScreenToWorld` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Interaction` | `WorldToScreen` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `InteractionMaster` | `LaunchDLC` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `InteractionMaster` | `LaunchSocialNetwork` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `InteractionMaster` | `Travel` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `KConstraint` | `KGetConstraintForce` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `KConstraint` | `KGetConstraintTorque` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `KConstraint` | `KUpdateConstraintParams` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `KVehicle` | `GraphData` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `LevelInfo` | `GetAddressURL` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `GetLocalURL` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `GetMillisecondsFrom` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `IsDemoBuild` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `IsSteamBuild` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `IsSteamDeck` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `IsWorkshopBuild` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamGetAchievement` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamGetStatFloat` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamGetStatInt` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamGetWorkshopStatus` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamIndicateAchievementProgress` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamLockAchievement` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamOwnsDLC` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamOwnsGame` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamPurgeWorkshop` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamRequestStats` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamResetStats` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamSetStatFloat` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamSetStatInt` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamUnlockAchievement` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `LevelInfo` | `SteamViewStorePage` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Movie` | `GetHeight` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Movie` | `GetWidth` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Movie` | `IsPaused` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Movie` | `IsPlaying` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Movie` | `Pause` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Movie` | `Play` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Movie` | `StopAtEnd` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Movie` | `StopNow` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `MovieTexture` | `InitializeMovie` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `ParticleEmitter` | `SpawnParticle` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Pawn` | `ReachedDestination` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `Pawn` | `SetTwistLook` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `ClientHearSound` | `event` | — | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `ClientTravel` | `event` | — | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `ConsoleCommand` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `CopyToClipboard` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `FindStairRotation` | `function` | 524 | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `GetDefaultURL` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `GetEntryLevel` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `GetPlayerNetworkAddress` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `PasteFromClipboard` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `ResetKeyboard` | `function` | 544 | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `SetViewTarget` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `PlayerController` | `UpdateURL` | `function` | 546 | — | Implementado (VM Fase 05) | OK |
| `Projector` | `AbandonProjector` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Projector` | `AttachActor` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Projector` | `AttachProjector` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Projector` | `DetachActor` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Projector` | `DetachProjector` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `SceneManager` | `GetTotalSceneTime` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `ScriptedTexture` | `DrawColoredText` | `function` | 474 | — | Headless / Stub Fase 06-08 | OK |
| `ScriptedTexture` | `DrawText` | `function` | 472 | — | Headless / Stub Fase 06-08 | OK |
| `ScriptedTexture` | `DrawTile` | `function` | 473 | — | Headless / Stub Fase 06-08 | OK |
| `ScriptedTexture` | `ReplaceTexture` | `function` | 475 | — | Headless / Stub Fase 06-08 | OK |
| `ScriptedTexture` | `TextSize` | `function` | 476 | — | Headless / Stub Fase 06-08 | OK |
| `SubtitleManager` | `ShowSubtitle` | `function` | — | — | Headless / Stub Fase 06-08 | OK |
| `Volume` | `Encompasses` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `WarpZoneInfo` | `UnWarp` | `function` | 315 | — | Implementado (VM Fase 05) | OK |
| `WarpZoneInfo` | `Warp` | `function` | 314 | — | Implementado (VM Fase 05) | OK |
| `Weapon` | `GetAssistedAimTarget` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `ZoneInfo` | `ZoneActors` | `iterator` | 308 | iterator | Implementado (VM Fase 05) | OK |

### `FPSGame` (6 callables)

| Classe | Nome | Tipo | `native(#)` | Flags | Modo | Status |
| :--- | :--- | :--- | ---: | :--- | :--- | :---: |
| `FPSController` | `MoveTowardWithRadius` | `function` | 1277 | latent | Implementado (VM Fase 05) | OK |
| `FPSController` | `MoveToWithRadius` | `function` | 1275 | latent | Implementado (VM Fase 05) | OK |
| `FPSController` | `SafeToGoIntoStasis` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `FPSGameInfo` | `BuildHomeNodeLists` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `FPSGameInfo` | `BuildPathNodeLists` | `function` | — | — | Implementado (VM Fase 05) | OK |
| `FPSGameInfo` | `GetGameMap` | `function` | — | static | Implementado (VM Fase 05) | OK |

### `UWeb` (11 callables)

| Classe | Nome | Tipo | `native(#)` | Flags | Modo | Status |
| :--- | :--- | :--- | ---: | :--- | :--- | :---: |
| `WebRequest` | `AddVariable` | `function` | — | — | Stub SP (ADR-005) | OK |
| `WebRequest` | `DecodeBase64` | `function` | — | — | Stub SP (ADR-005) | OK |
| `WebRequest` | `GetVariable` | `function` | — | — | Stub SP (ADR-005) | OK |
| `WebRequest` | `GetVariableCount` | `function` | — | — | Stub SP (ADR-005) | OK |
| `WebRequest` | `GetVariableNumber` | `function` | — | — | Stub SP (ADR-005) | OK |
| `WebResponse` | `ClearSubst` | `function` | — | — | Stub SP (ADR-005) | OK |
| `WebResponse` | `GetHTTPExpiration` | `function` | — | — | Stub SP (ADR-005) | OK |
| `WebResponse` | `IncludeBinaryFile` | `function` | — | — | Stub SP (ADR-005) | OK |
| `WebResponse` | `IncludeUHTM` | `function` | — | — | Stub SP (ADR-005) | OK |
| `WebResponse` | `LoadParsedUHTM` | `function` | — | — | Stub SP (ADR-005) | OK |
| `WebResponse` | `Subst` | `function` | — | — | Stub SP (ADR-005) | OK |

