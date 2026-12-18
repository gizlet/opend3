# opend3

Clean-room, pure-Rust isometric ARPG engine for reading CASC/SNO data packages, built on [`gizlet/game-kit`](https://github.com/gizlet/game-kit) (`v0.2.1`), targeting Gizlet ARM64 handhelds (RK3326 / H700 / A133P with OpenGL ES 3.0 / Vulkan 1.3 + KMSDRM via Gizlet OS Runtime 1) and desktop platforms (macOS, Linux, Windows). Includes a headless, database-free LAN authoritative server (`opend3-server`) sharing the same simulation crate (`opend3-sim`) for offline solo play and up to 4-player local network sessions.

## Clean-Room & IP Policy

- **100% pure-Rust clean-room implementation**: No proprietary source code, binaries, disassembled/decompiled code, compiled shaders, or reverse-engineered third-party private server code is included or derived from.
- **Zero copyrighted assets in this repository**: No CASC archives, `.build.info`, SNO files, models, textures, animations, audio, videos, localization strings, fonts, or in-game screenshots are stored or distributed here (enforced by `.gitignore` and `cargo test`).
- **Legally purchased copy required**: Users must supply their own legally purchased, unencrypted PC/Mac installation directory at runtime via `--data` (or a locally generated offline `pack` directory). Do not use this project to distribute game assets or bypass trial/license restrictions.
- **No DRM/encryption circumvention & offline/LAN only**: `opend3` does not modify or load proprietary executables, does not decrypt encrypted console packages or use console keys, does not connect to or emulate online game services, and is provided strictly as a free, non-commercial, open-source engine for offline solo play and private local-network (LAN) play.
- **Trademarks & non-affiliation**: `opend3` is an independent, unofficial open-source project and is not affiliated with, endorsed by, or sponsored by Blizzard Entertainment or Microsoft. All trademarks, game titles, and user-supplied game assets belong to their respective owners.

## Architecture

| Crate | Responsibility |
| --- | --- |
| `opend3-formats` | Read-only pure-Rust parsers for CASC (`.build.info`, `.idx`, BLTE `N`/`Z`, `encoding`, `root`, `CoreTOC.dat`), `Textures` / `Material` / `World`, and 30 `full`-audited SNO groups (`Actor`, `Anim`, `Anim2D`, `AnimSet`, `Appearance`, `BossEncounter`, `Cloth`, `Conversation`, `EffectGroup`, `Explosion`, `GameBalance`, `Globals`, `Light`, `Lore`, `MarkerSet`, `Monster`, `Particle`, `Power`, `Quest`, `QuestRange`, `Rope`, `Scene`, `SkillKit`, `Sound`, `SoundBank`, `StringList`, `Trail`, `UI`, `Weather`, `AnimTree`), plus pure-Rust FSB5 v1 FADPCM decoding and `opend3 audit` |
| `opend3-pack` | Offline handheld asset optimizer (`opend3 pack`, pack v3: `world.od3pak`, `textures.od3tex`, `catalog.od3cat`, `audio.od3aud`) built on `game-kit-pack` (stripping cutscenes/unused locales, DXT → ETC2 `texpack`, 5-layer floor baking, bone-group-preserving QEM decimation, static scene re-batching, 7 hero classes + offhands, Act I voices/SFX, area lights & weather presets) |
| `opend3-render` | Thin isometric renderer over `game-kit-gfx` (GL 3.3 Core / GLES 3.0 / Vulkan 1.3) and offline-compiled single-source `.wgsl` shaders (`game-kit-shader`): 448×336 offscreen 3D target, up to 8 vertex-lit dynamic point lights, single-draw batched additive particles & weather (192 handheld / 512 desktop cap), skeletal animation cross-fade blending, per-submesh paperdoll dye, native-resolution CJK HUD (`game-kit-host::font`), and offscreen screenshot export |
| `opend3-sim` | Headless, graphics-free authoritative simulation (shared by offline single-player and `opend3-server`): world state, NavMesh collision/pathfinding, 7 hero classes & generic `Power`-SNO skill engine, 8 elite affixes, loot/inventory/Blacksmith/Merchant, declarative Act I quest log & 3-phase Skeleton King boss AI, and atomic JSON saves |
| `opend3-net` | Compact binary client-server protocol, snapshot/interpolation helpers, and UDP LAN discovery |
| `opend3-server` | Standalone headless LAN authoritative server binary (zero GPU/SDL2 deps, zero external database, up to 4 players) |
| `opend3-app` | `opend3` CLI & interactive client binary (`inspect`, `audit`, `pack`, model/scene viewers, walkable world, live 3D Title/Class Select, World Map waypoints, quest/dialogue/lore UI, `--screenshot`, and headless smoke tests) |

## Building & Testing

```bash
# macOS (requires `brew install sdl2`)
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# Inspect a local PC/Mac installation (read-only)
cargo run --release -p opend3-app -- inspect --data "/path/to/install"

# Build a compact handheld pack (strips .ogv/unused locales, bakes 5-layer floors, ETC2 + QEM + batching)
cargo run --release -p opend3-app -- pack --data "/path/to/install" --out "/path/to/pack" --profile rk3326

# Start on the live 3D Title / 7-class selector (or jump straight into an area/class)
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area tristram --title
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --class wizard --spawn-boss --demo-gear

# Audit all SNO records in a local installation (0-panic parser sweep across 30 full-parsed groups)
cargo run --release -p opend3-app -- audit --data "/path/to/install"

# Headless smoke tests (NavMesh walk, combat, loot/save, 7-class skills, Act I quest/boss, audio decode)
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area tristram --test-walk
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-combat
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-loot
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-skills
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area tristram --test-quest
cargo run --release -p opend3-app -- world --data "/path/to/pack" --test-audio

# Linux AArch64 (Gizlet OS Runtime 1, zero Linux SDL2 sysroot required)
cargo zigbuild --target aarch64-unknown-linux-gnu.2.38 --release --workspace --features opend3-app/evdev
```

## Key Controls & CLI Options

- **Movement & combat**: `WASD` move, `J` / `K` / `Space` / `U` skills (`A` / `X` / `B` / `R1` on gamepad), `F` potion (`Y`), `G` interact/loot (`A`).
- **Panels & shortcuts**: `I` inventory/paperdoll, `P` skills, `C` switch class, `L` quest & lore journal, `M` Act I world map / waypoints, `1`–`4` jump between areas (`tristram`, `cathedral`, `cain`, `inn`), `F5` save, `O` mute audio, `Esc` close panel / skip dialogue (on Title with an existing save: `A`/`Enter` resume, `X`/`N` twice for a new game). On gamepad: `L1` quests (or sub-tab inside a menu), `Select` inventory, `Start` world map (or manual save inside a menu; respawn when dead/wave cleared), `R1` cycle menus (`Inventory → Skills → Quests → WorldMap`), `B` close / skip dialogue, `Select+Start` save & quit.
- **Useful `world` flags**: `--class barbarian|demonhunter|wizard|witchdoctor|monk|crusader|necromancer`, `--title`, `--demo-gear`, `--demo-loot`, `--spawn-boss`, `--ui-panel inv|blacksmith|merchant|skills|quests|dialogue|title|map`, `--sim-ticks <n>`, `--screenshot <ppm>`, `--no-audio`, `--save-dir <dir>`, `--width` / `--height` / `--render-width` / `--render-height`.

## License

MIT — see [LICENSE](LICENSE).
