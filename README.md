# OpenD3

OpenD3 is an independent Rust ARPG engine for desktop and Gizlet ARM64 handhelds. Its offline packer reads a user-supplied, unencrypted PC or Mac installation. The game client loads local packs. You can inspect the source data, build one or several acts and run diagnostics without connecting to an online game service.

## Clean-Room & IP Policy

- **100% pure-Rust clean-room implementation**: No proprietary source code, binaries, disassembled/decompiled code, compiled shaders, or reverse-engineered third-party private server code is included or derived from.
- **Zero copyrighted assets in this repository**: No CASC archives, `.build.info`, SNO files, models, textures, animations, audio, videos, localization strings, fonts, or in-game screenshots are stored or distributed here (enforced by `.gitignore` and `cargo test`).
- **Legally purchased copy required**: Users must supply their own legally purchased, unencrypted PC/Mac installation directory at runtime via `--data` (or a locally generated offline `pack` directory). Do not use this project to distribute game assets or bypass trial/license restrictions.
- **No DRM/encryption circumvention & offline/LAN only**: `opend3` does not modify or load proprietary executables, does not decrypt encrypted console packages or use console keys, does not connect to or emulate online game services, and is provided strictly as a free, non-commercial, open-source engine for offline solo play and private local-network (LAN) play.
- **Trademarks & non-affiliation**: `opend3` is an independent, unofficial open-source project and is not affiliated with, endorsed by, or sponsored by Blizzard Entertainment or Microsoft. All trademarks, game titles, and user-supplied game assets belong to their respective owners.

## Build and inspect

Use Rust 1.88 or newer and SDL2 development files. On macOS, install SDL2 with `brew install sdl2`. The workspace pins [game-kit](https://github.com/gizlet/game-kit) in the lockfile.

```sh
cargo test --locked --workspace
cargo build --locked --release -p opend3-app
engine=target/release/opend3
install="/path/to/local/installation"
output="/path/to/opend3-data"
"$engine" inspect --data "$install"
"$engine" coverage --data "$install" --act 2 --verbose
"$engine" coverage --data "$install" --json
"$engine" coverage --data "$install" --json --verbose > coverage-details.json
```

`coverage` scans the full client inventory even when `--act` restricts the campaign graph. Decode counts measure whether the engine can read each record. Separate columns measure linked playable monsters, executable monster power components, reachable quest chains, localized conversations and emitted items. `loot_sources` reports TreasureClass entries, empty Inventory tables, level-table rows, salvage references and GameBalance tables without a typed decoder. `item_material_links` counts identified references in the two material lists. Their presence does not tell us whether the materials are received or consumed. `item_intrinsic_rows` counts complete supported attribute blocks among emitted equipment templates that declare one.

`--json` includes up to 12 gap examples per category. Add `--verbose` for every gap in the selected acts, campaign graph and economy, plus a `records` array for each client counter. Each array has `total` entries ordered by numeric `sno`. An entry carries `supported` and a `reason` on failure. Match item rows by the GameBalance source `sno` and zero-based physical `slot`. Decoded rows also carry a signed `gbid`, which can repeat. Unnamed slots, partial tails, duplicate IDs, exclusions and known slots in failed tables stay in the denominator. The records contain no asset payloads or localized text.

The combat subset excludes civilians, navigation and presentation actions. `combat_monsters` checks the actor's stats, appearance and idle, move, attack and death references. A stationary melee actor needs its own monster record, a stationary role and distinct idle, strike and death clips. Its attack uses the source reach and cannot chase. It stays out of random waves. `combat_powers` covers generic components, including all linked combat slots. `rk3326_selected` covers the normal pools, explicit quest kill targets and bosses. `rk3326_catalog` adds placed variants available by explicit actor ID. Their event activation may still need a script. Per-act sums can count the same actor in several acts.

For each compiled objective the scanner distinguishes a direct source reference, an inferred target or substitute action, and an unresolved branch. A fixed group with several enemy types has one counter per type. A named death condition can resolve to one enemy at the end of a matching quest range. The compiler marks that association as inferred. A playable route can coexist with unresolved alternatives. Use `--verbose` for examples of each gap.

On fixed maps, paired return portals and distinct arrival IDs can identify a single room within a shared tileset. Named sphere and box triggers with explicit dimensions activate on movement. The offline geometry model uses the navigation plane, a radius for circles and rotated half-extents for boxes. Procedural markers activate only when their own tile is present and the bounds contain a reachable point. Missing geometry and older packs retain the interaction prompt. `--test-world-graph` reports reachable trigger targets over targets with bounds. `--test-quest` counts movement activations as `entered_trigger`.

The packer stores single-border quest exits under the owning area and scene ID in the world index. A matching name, typed bounds, theme, dimensions and a walkable cell inside the connected exit region are required. The shared pool keeps its original cap and order. The generator tries up to 32 seeded layouts and replaces the farthest room only when the measured border cells still line up with every connected neighbour. Failure keeps the ordinary layout. `--test-drlg` checks these exits separately with the default seed and ten other seeds.

Some encounters occupy a separate grid of several scenes. The packer looks for the exact trigger together with a subsequent named kill on a single quest path. The first level-area hint on that step identifies a possible parent. The grid needs a unique entrance portal and a start marker on the same tile. All walkable tiles, including narrow connecting strips, must be reachable from that start. The new map uses the original grid coordinates and a separate streamed area. The link from the parent is inferred and uses a reachable room in its generated layout. These connections remain in `inferred_bindings`. A grid adds a map node while retaining its parent's world and level-area references.

A named floor between two numbered dungeon levels can use a fixed encounter layout. The compiler checks the flanking worlds, weather, level hints and matching quest intervals on three distinct rooms. It verifies each action against the following step, including the case where a kill flag is attached to an earlier container step. It connects compatible exits, caps unused branches and checks navigation to each landing and actor. Tile order, stairs and the set of guards that gate rescue are inferred. An ambiguous follow-up conversation retains its prompt.

`coverage --verbose --json` adds `area_sources` to each act. Each candidate keeps the original world and level-area IDs, the source used to select it, the owning node or alias, the count of explicit portal markers and any inferred stairs or extra encounter grids. `excluded` and `unresolved` stay visible in the same candidate list. A portal placement alone does not establish a unique map.

## Build local packs

This example builds only Act II using a compact texture budget for RK3326 devices.

```sh
"$engine" pack --data "$install" --out "$output" --profile rk3326 \
  --max-tex 512 --floor-tex 512 --lightmap-tex 256 --split-acts --act 2
"$engine" inspect --data "$output" --act 2
"$engine" world --data "$output" --act 2 --title --save-dir "$HOME/opend3-saves"
```

| Selection | Output |
| --- | --- |
| `--split-acts` | Five independent `actN/.opend3` directories |
| `--split-acts --acts 1,3,4,5` | Only the requested act directories, leaving other acts in place |
| `--acts 1,2` | A single combined `.opend3` directory |
| No selection | A single `.opend3` directory for Act I |

Use separate destinations for combined and split sets. When both are present the split set takes precedence. `--mode subset` packs the selected campaign graph. `--mode full` also processes extra scenes. `--with-videos` requires host `ffmpeg` and transcodes the optional opening video. `--locale` selects an installed language package.

Each v5 world archive stores a compressed index and independently compressed area data. Areas release their navigation and props on travel. Stitched dungeons read tile boundaries and load the selected tiles. Transitions discard inactive graphics resources. The reader accepts v3 and v4 world indexes, which keep the full map data in memory. Rebuild for current content and streaming.

Area catalogs keep positive placement weights. At area entry the client draws up to five distinct ambient types using the destination seed, then approximates their relative weights with a small table of draw slots. A map without its own pool may borrow from the nearest connected map in the same act. Towns have no ambient wave. Explicit quest requests can load additional types. Older catalogs without weights use equal weights.

For a single, unambiguous fixed scene with a reachable navigation cell, an enter-scene objective tracks that exact tile. Entering a different tile of the same map cannot satisfy it. The compiler retains the inferred area fallback for ambiguous or unavailable tiles. The reader accepts `STRY` versions 1 through 6. Version 3 adds exact scenes, version 4 adds entry gates, version 5 adds damageable quest props and version 6 adds fixed enemy positions. Only stories with fixed combat sites need version 6.

Fixed encounters spawn the outstanding actors at their checked navigation cells. Defeats carry a quest, step, area, actor and site identity through combat and save restoration. Ambient kills, early interaction and a second death at the same site give no credit. Old aggregate counts without site identities restart the affected objective. `--test-quest` checks actual combat and reports `site_kills`. `--test-world-graph` walks the links to and from the floor and checks the portal selected at each destination.

Dialogue inferred from script flags requires independent evidence. A revised conversation name must match the full condition key and a fixed speaker whose quest range ends at the next step. A one-line battle callout also requires a unique speaker, the precise encounter range on the fixed marker, an explicit world entry and a separate kill of the same actor. A terminal talk condition can share a single conversation with the next quest's normal entry if the internal step name, speaker, location and every incoming branch agree. The normal entry remains available for older checkpoints and a different follow-up conversation must still play. All such links remain marked as inferred.

A terminal return flag after a pickup can require actual travel back to the act hub. The compiler checks the named actor's quest interval, the next quest's first step and a separate entry conversation in the same fixed scene. A terminal act transition can use a step-only speaker when the transition point and nearby actor share a marker set, their ranges match consecutive steps and a unique act-specific conversation identifies that speaker. Both bindings remain inferred. The speaker becomes visible and interactive for that objective only. Refreshing a catalog that lacks the new speaker mesh or audio requires a full pack for the affected act.

A named discovery can use an inferred room arrival when an actor's one-step interval and every member of the following encounter groups agree on one fixed room and marker set. Entry never grants credit for a subsequent kill. A separate signed item reference at objective offset `0x50` can identify a quest pickup if it resolves uniquely in the quest item table and has a matching container or named marker at the end of the quest range. These are quest events. They do not add equipment to the drop pool.

A fixed encounter can identify breakable scenery through the next step's sole auxiliary actor, the main objective's count, distinct reachable coordinates and the same quest range as the entrance trigger. The offline model uses one damaging impact per static object. It grants no monster kill, XP, gold or loot. The hero must damage distinct instances. A checkpoint restores which instances were destroyed. Older anonymous wave counts for such an objective restart at zero within the same step. The `destroyed_props` count in `--test-quest` reports actual damage events separately. The model does not reproduce an original destruction animation or imply that the actor can act as a normal combatant.

Each quest starts from its unassigned objective sets. The compiler uses verifiable single-action alternatives pointing to the original first regular step. Eligible actions include talking to a referenced actor, entering a referenced world and completing the immediately preceding quest. If a closing conversation also opens the next quest, the actor, area and conversation ID must all match to avoid replaying it. Start gates add no reward step. A zero-count entry used for progression is flagged as inferred. Script branches and alternate destinations that could skip regular objectives remain in the source coverage counters.

`quest_starts`, `entry_conditions` and `entry_dialogues` distinguish quests with a start gate, matched source alternatives and matched dialogue references. `quest_ranges_decoded` verifies all v22 interval tables. A fixed kill group uses exact actor counters only when every member resolves and is available. Spawner counts require matching positive placement limits or matching actor defaults, and are labeled inferred because activation timing is unknown. Unresolved counts retain the area-wave fallback. The extra encounter variants stay out of random pools. When a legacy checkpoint contains the exact earlier sequence of group IDs and one group now has multiple actor counters, the reader keeps the current step and verified interactions while clearing the affected set's unidentified kills. New checkpoints retain per-actor counts.

For both speakers, the dialogue box selects a localized subtitle for the current class and rig, class, rig or shared line, in that order. It skips a line when none applies. NPC recordings must match the conversation's speaker slot and the selected subtitle variant. The current rigs are male. The compiler still takes the first child of a random group and does not interpret arbitrary conditional scripts.

Use `--story-only` with the original source, locale, act selection and output to update the story, area pools, monster roles and economy in the catalog. It cannot supply missing models, change the world graph or add voices. The refresh also checks required quest exits and fixed encounter grids against the stored scene appearances and navigation cells before writing the catalog. If the inputs are incompatible, rebuild without that flag. `--split-gzla` creates optional staging directories with `asset.json` and `CHECKSUMS` under each output's `gzla` directory. Repeat the flag when refreshing staged content. These directories are for local verification and are separate from the launcher's local data slot.

### Active skill costs and cooldowns

The optional `ELMS` catalog section maps each active Power ID to six elemental codes, for the unmodified skill and runes A through E. The packer requires all six integer tags `0xb0170` through `0xb0175`, each exactly once and in range 0 through 6. Combat, skill details and rune tints use the selected element. The element is a damage classification and does not imply that an action deals damage. Old catalogs and incomplete rows retain the previous rune behavior. `active_element_rows` counts complete records. `active_rune_names` checks each of the five `NameRune` keys in `AttributeDescriptions` independently. Missing or ambiguous names use the existing labels. The element mapping is inferred from the numeric fields and localized skill descriptions. Actual damage formulas, secondary effects, radius and timing still include offline approximations.

`single_hit_coefficients` counts six independent variants per active skill. The optional `WHIT` section stores a formula index and weapon coefficient for an inferred single contact. A Simplified Chinese base or combined rune tooltip must explicitly attach a single `{Script Formula N} * 100` percentage to weapon damage. The packer follows the numbered `Power` reference and requires a static result in the supported 0.25–12 range. It excludes channeled and periodic components, summons, multi-projectile attacks, repeat or time qualifiers it recognizes, and ambiguous percentages. This is a conservative interpretation of tooltips. It does not establish all hit counts or script timing, and a different locale can leave these coefficients unresolved. The simulator uses a confirmed coefficient once, then applies the selected element and equipment. Missing variants keep the offline estimate. The skill panel distinguishes source percentages from estimates.

The packer reads each active `SkillKit` reference and evaluates the matching `Power` tag by its numeric ID. `CAST` stores separate values for the base ability and runes A through E. A field is emitted only when all six cases resolve. Numeric expressions can refer to numbered script formulas and rune flags. Unresolved state, unsupported math, cycles, missing references and contradictory tags leave the field absent. The previous offline settings remain available to older packs and to skills with missing inputs.

`PGEN` records primary resource gains in addition to `CAST`. In the supported client, SkillKit v26 active rows have a group at +8 distinct from the category at +4. For Demon Hunter and Crusader, the compiler infers the primary group from the sole level-one skill. Every member needs a matching class resource header, a zero cost in every variant, no conflicting secondary pool, and consistent first-contact values where present. Only one formula or an explicit sum of two terms is accepted. When a combined tooltip key is absent, the compiler may inherit the base formula if the rune has independent notes without a resource change. Duplicate or empty tooltip keys cannot trigger inheritance.

`primary_generation_headers` counts explicit base and rune headers in those two candidate groups. `primary_generation_kits` counts complete playable groups including flagged inferences. Granting the primary skill passive requires the whole class group. In the offline timing model a matching first-hit tag awards the resource on the first enemy contact, including a delayed projectile hit. Without that tag the action awards its amount once on execution. Timing and group semantics remain inferences. Existing packs without `PGEN` retain their earlier behavior.

`active_cast_inputs` counts distinct active power references with at least one compiled field. The overlapping `active_cost_inputs`, `active_first_hit_inputs` and `active_cooldown_inputs` counters use the same denominator. A zero cost can clear an earlier inferred charge. A zero in every cooldown variant leaves the previous action cadence intact. Channeled costs and ambiguous secondary resource pools remain outside these counts. The sections do not establish complete damage, animation, passive or rune behavior.

In `CAST` version 2, a hero with primary resource 5 and secondary resource 6 uses separate Hatred and Discipline pools. The version 1712 Power header selector at body offset `0x32c` distinguishes their utility costs. This mapping is inferred from the active skills and their localized resource descriptions. Combat uses the hero table's recovery fields as points per second. Discipline starts full, its maximum includes flat `(152, 6)` affixes and it never substitutes for Hatred. Resource balances follow the existing transient combat state across map changes. The skill panel marks fallback Discipline costs with `≈` when a formula depends on unavailable data. This does not model scripted refunds or buffs. The reader still accepts version 1 and packs without `CAST`.

In current packs the hero uses the primary resource maximum from the hero table. Both primary and instant casts check funds, apply flat skill discounts and percentage reductions and start their cooldown once. A primary swing remembers the skill and rune it paid for. Named first-hit gains require an actual contact, including a deferred dash impact. Instant actions retain a 0.28 s minimum interval. The skill panel reports base values for the selected rune before equipment bonuses. The packer uses the same resolved values to reject flat cost reductions that would never apply. `--test-skills-all` reports how many active skills installed each input.

## Run on a handheld

```sh
cargo zigbuild --locked --release --bin opend3 \
  --target aarch64-unknown-linux-gnu.2.31 --no-default-features --features gl,sdl
```

Stage the resulting `target/aarch64-unknown-linux-gnu/release/opend3` beside `bin/run.sh` in the app's `bin` directory. The [Gizlet manifest](gizlet.toml) targets OS Runtime 1 and declares a local `gamedata` directory mounted at `Data`. Provide the pack root, including the hidden `.opend3` directories. For a split installation you can copy just `act2/.opend3` into `Data`. Keep the installation data and all derived files private.

The launcher uses KMSDRM and ALSA, a 640×480 window and a 448×336 internal render target by default. `OPEND3_DATA`, `OPEND3_ACT`, `OPEND3_AREA`, `OPEND3_RENDER_WIDTH` and `OPEND3_RENDER_HEIGHT` override discovery or display settings. Set `GIZLET_SAVE_DIR` for persistence outside the launcher. The engine resumes a saved area or starts at the selected act's hub. If two acts share an area, a valid active quest checkpoint takes priority over the completed quest list. `--area` takes an actual packed ID shown by `inspect`. At the end of a split act, the hero carries over to the next consecutive installed act. A missing intermediate act stops automatic travel.

Move with the D-pad or WASD. Use A to attack or interact, X for the secondary skill, B for movement or cancel and Y for a potion. Select opens inventory, L opens the quest journal and Start opens the map. Keyboard shortcuts include I for inventory, P for skills, L for the journal, M for the map, F5 to save and H for telemetry.

## What the engine can verify

The installation contains client data for worlds, scene markers, actors, powers, quests, conversations and GameBalance tables. Some world joins, generated layouts, server events and combat timings require local approximations. A manually activated trigger, a wave used in place of a named group or an inferred encounter location is reported as such. Unresolved alternatives stay unresolved. The public engine does not contain original server scripts or a verified official drop table.

A boss arena can reference a different actor from the quest target. The compiler follows the shared Monster record back to the named target and verifies both directions of the reference. When an actor has no linked powers, the compiler can infer a power family from its arena role and require a matching animation tag on the target. The boss check reports empty loadouts separately as `fallback`. Both inferred skills and generic fallback actions can differ from the original encounter script.

The packer preserves supported item and affix ranges, equipment levels, recipe ingredients, gem effects and random affix counts. Required equipment levels are inferred from the client table layout. Unsupported effects, including unimplemented power-specific procs, remain gaps. A usable base template alone does not establish complete legendary behavior. The editable [offline policy](crates/opend3-sim/rules/loot.policy) supplies equipment rates, relative rarity and slot weights, bonus equipment, quest payouts and merchant stock. `gold`, `globe`, `deaths_breath` and `gems` configure normal and elite loot bursts. `salvage` rows define the five material yields per rarity for single and bulk dismantling. Socketed gems return to inventory. Legacy policies inherit omitted rows from the built-in defaults. Gem rolls respect the highest unlocked tier. Use `pack --loot-policy <file>` to embed a custom policy. Magic find grants a chance to take the better of two rolls from the same weights. These tuning choices have no claim to official server probabilities.

`passive_rule_inputs` tracks complete passive templates in the hero kits. On zhCN the packer matches the entire `Powers` stat template (`_var_stats`), resolves the numbered script tags without live state and stores typed class rules in `PSKL`. These include mitigation, cooldowns, thorns and armor, resource generation and maximum, distance, health thresholds and isolated-target critical chance. A passive can use a literal enabled value guarded by `sLevel` with zero in the inactive branch. Expressions requiring an actual rank stay unresolved. The offline simulation measures horizontal distance at impact and applies reductions to the remaining fraction. A bleed retains its weapon and distance snapshot, checking control conditions again on each tick. Skill details label remaining estimates. Original server timing and stacking are unverified.

Shield mitigation and fury discounts require a complete shield on an eligible offhand. Chilled or disabled target bonuses count a matching condition once, even if several statuses overlap. Nearby living enemies affect periodic regeneration only. Socket-based strength is computed before armor and weapon damage using occupied sockets on active gear. All effects use the same equipment and passive checks when comparing, equipping and restoring saves.

`item_grant_links` counts exact grant descriptions among single-attribute 1293 rows with a unit range. It checks the passive name, class, skill kit and granting Power. A link alone does not establish an executable effect. Only compiled passives enter the corresponding declared legendary group. Grants cannot enter general random rolls. They retain the source Power ID on the item, require the owning hero class, cost no passive slot and never stack with a manually selected copy. Other effects and procs remain gaps. Older catalogs have no compiled rules. The optional `passive_snos` field in version 1 saves preserves up to four distinct manual selections including an intentionally empty list. Older saves and unavailable selections retain the kit default. Item grants are recomputed after loading the equipment.

For set and legendary loot, version 2469 item rows contain six signed selectors at `0x3e8` and six parallel levels at `0x400`. The optional `GRPS` section preserves populated slots and the secondary affix family (`0x170`). A selector may match the primary group (`0x16c`) or the secondary family. It can also be the GBID of the first member, so it cannot be interpreted as a fixed affix ID. The offline roll uses the slot level when positive and infers the template level when zero. It requires matching type and level, reserves explicit primary groups, avoids intrinsic duplicates and leaves unsupported declared slots vacant. Open positions in the existing rarity budget still use the ordinary pool. Recipes retain their own explicit fixed and random counts. Selection within a group is uniform offline. The source does not establish the official probabilities.

`item_affix_slot_links` counts resolvable selectors on emitted equipment. `item_affix_slot_candidates` checks whether each has a supported candidate before random selection. `item_affix_slot_inferred_level` measures the zero-level subset. Compatible choices for individual slots need not be jointly available.

Item templates can supply intrinsic attributes. The compiler requires the entire numeric block to be valid, including skill targets. A single scalar flag for a bow, crossbow, hand crossbow or quiver is treated as equipment identity only if it is exactly one, unparameterized, and agrees with the concrete item type and slot. The inventory displays the class from the packed primary type. The flag consumes no roll, socket or stat. Any unsupported companion effect still blocks the entire numerical row. `item_type_markers` counts templates carrying these flags. `item_intrinsic_rows` retains all original rows, including identity-only entries with no numerical effects. `item_stat_blocks` excludes verified identity-only entries from its denominator. The simulator rolls intrinsic stats before recipe and random affixes and excludes matching attributes with the same parameter from the random pool. In v35 recipes the fixed slot count determines the active prefix. A valid ID beyond that prefix cannot grant an extra affix. Random rolls still use the separately declared count.

Primary attacks now snapshot the equipped attacks-per-second value when a swing starts. Hit timing, recovery and animation playback scale together relative to the unarmed sheet rate of 1.3. This retains the local animation cadence. Cooldowns, channel drains, damage over time and other timers use elapsed seconds.

Random equipment rolls require a matching unlocked template for set and legendary rarity. The drop policy weights eligible slots only. When a requested slot has no matching template the simulator skips that roll. Ordinary templates can yield common, magic and rare gear. These offline choices do not establish the original drop distribution.

Set membership uses the signed set header reference in each item and the type 33 table. `set_item_links` counts member links on usable templates. `set_bonus_tiers` counts nonzero tier declarations including unsupported and duplicate thresholds. Zero-piece child slots are inactive. The optional `SETS` catalog section associates exact template IDs with their equipment slots and ordered, constant bonus rows. A legacy pack without `SETS` grants no set bonuses.

`set_base_stat_tiers` counts tiers containing two older scalar codes. Under the type 33 table only, the compiler interprets unparameterized constants 12 and 13 as intelligence and vitality. Matching thresholds, companion modifiers and values in parallel versions of the same sets support this inference. The original IDs remain in `SETS`. Ordinary affix and intrinsic rows do not accept these aliases.

The hero counts distinct, equipped, level-eligible templates from the current catalog. Two different rings can count together. A second main-hand weapon cannot be equipped. The simulator applies each supported threshold once and stacks reached tiers. These bonuses update with equipment and are recomputed after loading a save. No derived bonuses are written onto the items. An unknown effect prevents its entire tier from running.

The simulator applies flat Fury regeneration to the corresponding resource pool outside town. Fixed fire and holy thorns retain their element. In the offline combat model, a melee strike or a group of simultaneous missiles that reduces health triggers retaliation against each distinct surviving attacker with a positive damage contribution. A fully absorbed hit, an unowned projectile or a missing attacker supplies no target. The hero's matching elemental bonuses apply once. Retaliation cannot start another on-hit chain.

The v2469 importer binds named `PowerFormulaTables` after reading the item tables. It recognizes complete pairs of indexed lookups for offhand damage, shield absorption, thorns and flat bleed. Literal indices take precedence. For the dynamic input numbered 2, the offline compiler uses the template item level. This interpretation is inferred from corresponding literal formulas. `item_curve_literal` and `item_curve_inferred_level` report these separately. `item_formula_bounds` counts individual numerical ranges even when another effect prevents the whole block from running.

An offhand shield rolls a base chance, a minimum amount and a delta once. Each successful block absorbs a uniform amount between the minimum and the minimum plus delta, capped at the incoming damage after resistance and armor, before temporary barriers. The sheet estimates the expected blocked fraction for a post-mitigation hit the size of the hero's health pool. The hit distribution and ordering are offline choices. Chance-only legacy rolls retain their previous half-damage behavior.

When the client identifies a playable target, a skill affix stores that skill's numeric ID in the rolled item and in the save. Damage, resource costs, critical chance, cooldowns and duration apply only to that skill. A projectile, ground effect, dash or summon keeps the critical chance bonus from its cast. Older unqualified save entries cannot supply a skill ID. Monster-type bonuses use the target record, with no type bonus when an older pack omits that record.

Bleed effects require the full ordered triplet of chance, base damage and delta, or chance, weapon damage percentage and seconds. The simulator rolls each source independently and applies damage at one-second intervals. The client tables also supply life steal, control resistances and on-hit probabilities. The offline simulator chooses effect duration, boss resistance and displacement. It distinguishes fear, blinding, chilling, immobilization, knockback, slow, freeze and stun. Equipment upgrades require the exact input template and never consume equipped or socketed items. A recipe with more eligible copies than required is rejected to avoid silently choosing a favorite item.

```sh
for check in walk world-graph drlg combat roster boss skills skills-all props loot economy story quest audio; do
  "$engine" world --data "$output" --act 2 --no-audio "--test-$check" || exit 1
done
```

* Omit `--act` to check all installed split acts. `--test-world-graph` walks every node, checks portals and interactions for reachability, and spawns the same ambient waves as the game. It reports how many areas borrowed a pool. `--test-drlg` checks connectivity across seeds.
* `--test-roster` fights each packed non-boss type separately on the selected map and checks for a matching death event and readable appearance and animation data. Destructible targets require idle and destruction clips. Each trial starts at level 1. `--test-boss` is a separate assisted smoke test.
* `--test-story` starts a level-1 hero, selects destinations through the map menu and follows walkable routes with movement inputs. It verifies entry dialogue, in-range interactions, subtitles, item pickups and quest deaths. Individual target requests are fought sequentially. The interactive game can present multiple requested enemies at once. Before combat it uses the inventory menu to equip eligible upgrades that improve the comparison score without reducing displayed damage, toughness or recovery. Quest fights use the normal spawner and combat inputs without staging enemies or injecting healing. The driver isolates quest encounters from ambient waves. It does not test every branch, physical controller input or campaign balance.
* `--test-quest` also checks payouts and checkpoint round trips, and requires each selected voice clip to decode to non-silent samples. `--no-audio` disables playback during these tests. `--test-audio` checks the full audio archive. To carry the same hero across consecutive acts, run `"$engine" world --data "$output" --no-audio --test-quest` without `--act` or `--area`.
* `--test-economy` samples equipment and vendor rolls at levels 1–70, equips each emitted shield with a complete block row, exercises every emitted recipe, gem combination and socket category, and tests set thresholds before and after saving and removing a piece. Coverage against the original source is reported separately by `coverage`.
* Run `world --data "$output" --act 2 --test-stream --no-intro` on a graphical device. It renders 100 frames in each of three visits, from hub to dungeon and back. It reports frame rate after ten warm-up frames per visit and times the transitions separately. The Linux check fails at a process high-water RSS of 1 GB. It samples a route, and excludes driver allocations outside process RSS. Headless checks, screenshots and the stream test leave user saves alone.

## Workspace

| Crate | Role |
| --- | --- |
| `opend3-formats` | Offline archive and typed source record readers |
| `opend3-pack` | Campaign compiler, content selection, optimization and indexed archives |
| `opend3-sim` | Graphics-independent navigation, combat, economy, quests and saves |
| `opend3-render` and `opend3-app` | Renderer, interactive client and diagnostic commands |
| `opend3-net` and `opend3-server` | Private LAN protocol and headless simulation server |

## License

MIT. See [LICENSE](LICENSE).
