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
| `opend3-formats` | Read-only pure-Rust parsers for CASC (`.build.info`, `.idx`, BLTE `N`/`Z`, `encoding`, `root`, `CoreTOC.dat`), `Textures` / `Material`, and **39 `full`-audited SNO groups** (`Act`, `Actor`, `Adventure`, `Anim`, `Anim2D`, `AnimSet`, `AnimTree`, `Appearance`, `BossEncounter`, `Cloth`, `Condition`, `Conversation`, `EffectGroup`, `Encounter`, `Explosion`, `GameBalance`, `Globals`, `LevelArea`, `Light`, `Lore`, `MarkerSet`, `Monster`, `Particle`, `Power` with rune `TagMap`s & inline formulas, `Quest`, `QuestRange`, `Recipe`, `Rope`, `Scene`, `SceneGroup`, `Shakes`, `SkillKit`, `Sound`, `SoundBank`, `StringList`, `Trail`, `UI`, `Weather`, `Worlds`), plus pure-Rust FSB5 v1 FADPCM decoding and `opend3 audit` |
| `opend3-pack` | Offline handheld asset optimizer (`opend3 pack`, pack v4 with per-entry zlib compression: `world.od3pak`, `textures.od3tex`, `catalog.od3cat`, `audio.od3aud`, optional `video.od3vid`) built on `game-kit-pack` (Console/Switch `1024×1024` 2DUI HUD atlas `ui/atlas` + dedicated `1024×1024` gothic menu/character-select atlas `ui/menu_atlas` from `Texture` v47 `TexFrame` tables, DXT → ETC2 `texpack` up to `512px` textures / `1024px` 5-layer floors / `512px` lightmaps on `rk3326`, bone-group-preserving QEM decimation, static scene re-batching, mono BGM downmix, 7 hero classes + full `SkillKit` skill/rune/passive catalog `SCAT`, 16 Act I monster archetypes + `MMET` behavior tags, 3 Act I bosses, destructible/chest/shrine 3D templates `IPRP`, Act I DRLG tile pools & world graph, `Shakes` records, `--with-videos` offline `ffmpeg` cutscene transcoder, and `--split-gzla` Gizlet `.gzla` Schema 1 split staging with SHA-256 `CHECKSUMS`) |
| `opend3-render` | Thin isometric renderer over `game-kit-gfx` (GL 3.3 Core / GLES 3.0 / Vulkan 1.3) and offline-compiled single-source `.wgsl` shaders (`game-kit-shader`): native `640×480`+ offscreen 3D target, hybrid per-pixel directional/hemisphere/Blinn-Phong metallic specular + Fresnel rim + up to 8 dynamic point lights, single-pass CAS-lite contrast-adaptive sharpening + ACES filmic gothic color grade + vignette in `blit.wgsl`, white-hot hit-flash, elongated directional ground shadows, ground decals (up to 28 visible), single-draw batched oriented particles (`Billboard`/`Vertical`/`Ground`, 256 handheld / 512 desktop cap) & weather, skeletal animation cross-fade blending, per-submesh paperdoll dye, unused texture VRAM eviction on area switch, painter's-order multi-batch CJK + HUD/Menu 2DUI atlas + circle/radial-cooldown HUD (`HudRenderer`), and offscreen screenshot export |
| `opend3-sim` | Headless, graphics-free authoritative simulation (shared by offline single-player and `opend3-server`): world state, NavMesh collision/pathfinding, seeded BFS-verified DRLG dungeon generator (`drlg.rs`), safe `Power` formula evaluator (`formula.rs`), 7 hero classes & 6-slot data-driven `SkillKit` active/passive/5-rune skill engine with kill-streak/massacre tracking & skill-not-ready prompts, 8 elite affixes, 8 generalized monster behavior tags (`Melee`, `Ranged` with enemy projectiles, `Summoner`, `Charger`, `Exploder`, `Resurrector`, `Burrower`, `Shielded`), interactive destructibles/chests/shrines, hitstop/camera-shake/decals, loot/inventory/Blacksmith/Merchant, declarative Act I quest log & multi-phase boss AI (Skeleton King, Butcher, Captain Daltyn), and atomic backward-compatible JSON saves |
| `opend3-net` | Compact binary client-server protocol, snapshot/interpolation helpers, and UDP LAN discovery |
| `opend3-server` | Standalone headless LAN authoritative server binary (zero GPU/SDL2 deps, zero external database, up to 4 players) |
| `opend3-app` | `opend3` CLI & interactive client binary (`inspect`, `audit`, `pack`, model/scene viewers, Switch/Console 6-slot HUD with real Blizzard icons & swirling resource orbs, low-RAM CG-first pure-Rust `video.od3vid` opening cinematic player via `zune-jpeg` + `lewton`, on-screen missing-data setup guide, Switch/Console gothic 3D Title/Class Select with official logo, sculpted 7-class crests & carved stone-crimson modals, World Map waypoints, quest/dialogue/lore UI, periodic `[perf]` FPS telemetry, `--screenshot`, and headless smoke tests) |

## Building & Testing

```bash
# macOS (requires `brew install sdl2`)
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# Inspect a local PC/Mac installation (read-only)
cargo run --release -p opend3-app -- inspect --data "/path/to/install"

# Build a compact handheld pack + optional intro cutscene + `.gzla` Schema 1 split staging dirs
cargo run --release -p opend3-app -- pack --data "/path/to/install" --out "/path/to/pack" --profile rk3326 --with-videos --split-gzla

# Start on the live 3D Title / 7-class selector (or jump straight into an area/class/DRLG seed)
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area tristram --title
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --class wizard --spawn-boss --demo-gear
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cath_l1 --seed 101

# Audit all SNO records in a local installation (0-panic parser sweep across 39 full-parsed groups)
cargo run --release -p opend3-app -- audit --data "/path/to/install"

# Headless smoke tests (walk, combat, loot/save, skills, all-skills/runes, props/behaviors, quest/boss, audio, DRLG, world graph)
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area tristram --test-walk
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-combat
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-loot
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-skills
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-skills-all
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-props
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area tristram --test-quest
cargo run --release -p opend3-app -- world --data "/path/to/pack" --test-audio
cargo run --release -p opend3-app -- world --data "/path/to/pack" --test-video
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-drlg
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area tristram --test-world-graph

# Linux AArch64 (Gizlet OS Runtime 1, zero Linux SDL2 sysroot required)
cargo zigbuild --target aarch64-unknown-linux-gnu.2.38 --release --workspace --features opend3-app/evdev
```

## Key Controls & CLI Options

- **Movement & combat**: `WASD` move, `J` / `K` / `Space` / `U` / `5` / `6` skills (`A` / `X` / `B` / `R1` / `L2` / `R2` on gamepad), `F` potion (`Y`), `G` interact/loot (`A`), `H` toggle FPS/VRAM telemetry.
- **Panels & shortcuts**: `I` inventory/paperdoll, `P` skills / runes / passives (3 sub-tabs: `Up/Down` scroll, `Left/Right` pick slot `1`–`6`, `A`/`Enter` equip skill or toggle passive, `Y` cycle rune `无 / A–E`), `C` switch class, `L` quest & lore journal, `M` Act I world map / portals (`Y` re-rolls DRLG dungeon seed), `1`–`4` jump between core areas, `F5` save (persists equipped 6 skills & runes), `O` mute audio, `Esc` close panel / skip cutscene or dialogue (on Title with an existing save: `A`/`Enter` resume, `X`/`N` twice for a new game). On gamepad: `L1` quests (or sub-tab inside a menu), `Select` inventory, `Start` world map (or manual save inside a menu; respawn when dead/wave cleared), `R1` cycle menus (`Inventory → Skills → Quests → WorldMap`), `B` close / skip cutscene or dialogue, `Select+Start` save & quit.
- **Useful `world` & `pack` flags**: `--area tristram|cain|inn|old_ruins|cathedral|cath_l1|cath_l2|crypt`, `--seed <u64>`, `--class barbarian|demonhunter|wizard|witchdoctor|monk|crusader|necromancer`, `--title`, `--play-intro`, `--no-intro`, `--demo-gear`, `--demo-loot`, `--demo-hud`, `--telemetry`, `--spawn-boss`, `--ui-panel inv|blacksmith|merchant|skills|passives|class|quests|dialogue|title|map`, `--sim-ticks <n>`, `--screenshot <ppm>`, `--no-audio`, `--save-dir <dir>`, `--width` / `--height` / `--render-width` / `--render-height`, `--with-videos`, `--split-gzla`, `--test-video`, `--test-drlg`, `--test-world-graph`, `--test-skills-all`, `--test-props`.
- **Gizlet OS Schema 5 `port`**: [`gizlet.toml`](gizlet.toml) declares `platform = "port"` with a `download = false` local `gamedata` slot (`mount = "Data"`). Launching without local `.opend3/` data displays a built-in Chinese handheld setup guide instead of exiting silently.

## License

MIT — see [LICENSE](LICENSE).
