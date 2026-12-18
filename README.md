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
| `opend3-formats` | Read-only pure-Rust parsers for CASC (`.build.info`, `.idx`, BLTE `N`/`Z`, `encoding`, `root`, `CoreTOC.dat`) and SNO records (`Textures`, `Material`, `Appearance`, `Scene`, `MarkerSet`, `Actor`, `World`, `StringList`, etc.) |
| `opend3-pack` | Offline handheld asset optimizer (`opend3 pack`) built on `game-kit-pack` (stripping cutscenes/unused locales, DXT → ETC2 `texpack`, bone-group-preserving QEM decimation, static scene re-batching, compact binary index) |
| `opend3-render` | Thin isometric renderer over `game-kit-gfx` (GL 3.3 Core / GLES 3.0 / Vulkan 1.3) and offline-compiled single-source `.wgsl` shaders (`game-kit-shader`), 448×336 offscreen 3D target + native-resolution CJK HUD (`game-kit-host::font`), and offscreen screenshot export |
| `opend3-sim` | Headless, graphics-free authoritative simulation (shared by offline single-player and `opend3-server`): world state, NavMesh collision/pathfinding, entities, combat, loot, rifts, saves |
| `opend3-net` | Compact binary client-server protocol, snapshot/interpolation helpers, and UDP LAN discovery |
| `opend3-server` | Standalone headless LAN authoritative server binary (zero GPU/SDL2 deps, zero external database, up to 4 players) |
| `opend3-app` | `opend3` CLI & interactive client binary (`inspect`, `pack`, model viewer, walkable world, `--screenshot`, `--test-walk`) |

## Building & Testing

```bash
# macOS (requires `brew install sdl2`)
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# Inspect a local PC/Mac installation (read-only)
cargo run --release -p opend3-app -- inspect --data "/path/to/install"

# Build a compact handheld pack (strips .ogv/unused locales, bakes 5-layer floors, ETC2 + QEM + batching)
cargo run --release -p opend3-app -- pack --data "/path/to/install" --out "/path/to/pack" --profile rk3326

# Walkable New Tristram / Cain's House / Cathedral / Inn (auto-detects `.opend3/pack.json` or raw CASC)
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area tristram

# Audit all SNO records in a local installation (0-panic parser sweep)
cargo run --release -p opend3-app -- audit --data "/path/to/install"

# Headless NavMesh walk, combat, loot/save, and audio decode smoke tests
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area tristram --test-walk
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-combat
cargo run --release -p opend3-app -- world --data "/path/to/pack" --area cathedral --test-loot
cargo run --release -p opend3-app -- world --data "/path/to/pack" --test-audio

# Linux AArch64 (Gizlet OS Runtime 1, zero Linux SDL2 sysroot required)
cargo zigbuild --target aarch64-unknown-linux-gnu.2.38 --release --workspace --features opend3-app/evdev
```

## License

MIT — see [LICENSE](LICENSE).
