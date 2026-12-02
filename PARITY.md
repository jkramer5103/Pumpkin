# Vanilla Java parity

The branch starts from Pumpkin upstream `ffd5fbe54`. Tests use the official Minecraft Java 26.3 server bundle with SHA-1 `33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c`.

## Fixed differences

| Vanilla vs. previous Pumpkin behavior | Commit |
| --- | --- |
| `execute positioned` resets the entity anchor to feet. Pumpkin retained the previous eyes anchor. | `3eb93d904` |
| An empty selector NBT list only matches an empty list. A longer expected list fails before unordered matching. Pumpkin accepted both invalid matches. | `221b867f7` |
| Entity score selectors use existing score holders, including nonplayer UUIDs, and distinguish missing scores from zero. Pumpkin used entity names and defaulted missing scores to zero. | `bb5f52938` |
| Scheduled ticks run on their due step and zero-delay entries run on the next step. Pumpkin ran a five-tick water update on step six. | `8cffbe675` |
| `x_rotation` means pitch and `y_rotation` means yaw. Decreasing angle bounds wrap across the boundary. Pumpkin swapped the axes and rejected decreasing bounds. | `c5eb00e07`, `ba359c767` |
| A dragon death world event follows each listener's position and the global sound gamerule. Pumpkin broadcast the raw position in its world. | `214f60d9a` |
| The Java damage packet encodes the causing entity before the direct entity. Pumpkin swapped them. | `6ea0ba619` |
| Effect clouds count their active lifetime after the wait, sample feet-level contacts every five ticks, and use uniform potency across their radius. Pumpkin used a shorter expiry, a spherical distance check, per-tick contacts and distance falloff. | `d2d753e1e` |
| Summoned dragons start hovering, NoAI suppresses flight side effects, `/kill` removes the dragon immediately, and zero-health dragons rise for 200 ticks. Pumpkin lacked the initial phase save, destroyed blocks under NoAI and removed its corpses early. The port also carries flight paths, attacks and phase transitions. | `f264ade57` |
| Placed End crystals can start and complete the full pillar rebuild and dragon respawn sequence. Pumpkin could deadlock during both the pillar explosions and the final crystal explosions. The port also carries ritual timing and crystal hitbox fixes. | `ed6f8d5a4` |
| Withers reject applied effects, tipped arrows included. Pumpkin accepted most effects. | `6ff99fa02` |
| A tamed wolf gives its owner player kill credit even while the owner is offline. Pumpkin credited direct player hits only. | `a6522fdc8` |
| A Wither kill produces a planted or dropped Wither Rose according to kill credit and mob griefing. Pumpkin produced no rose. | `241f284f0` |
| Natural minecart pickup excludes the Wither and idle strolls allow non-controlling passengers. Pumpkin could scoop up the boss and stopped strolls for every passenger. | `2dbc4318b`, `ff1c62825` |
| Withers cannot use Nether portals, End portals or End gateways. Pumpkin passed them through the ordinary collision handlers. | `dcff4db41` |
| Dispensers can place Wither skulls sequentially over a valid base, and the complete pattern spawns a centered Wither facing the correct way. Pumpkin rejected the first skull of an empty row. | `d86a4f5b0` |
| A dispenser places its armor stand at the center of the target block even with obstructed headspace. East is yaw 270°. Pumpkin ejected the item with an obstruction and used inverted east/west yaw on successful placement. | `d1098097f`, `2e07b0649` |
| Block destruction effects precede the replacement and unchanged fluid replacement reports failure. Pumpkin emitted effects after replacement and reported a successful break. | `4d5d7be17`, `6fb74a274` |
| The Java dragon fireball widens float inertia to double. Pumpkin used double literals, which changed the exact position and motion after one tick. | `3f430c07e` |
| Wither skulls retain sufficiently close aim vectors and the shooter's initial rotation. A lethal direct hit heals the shooter before the victim's death animation ends. Pumpkin could lose close aim and treated the dying victim as alive. | `f9fc4e579` |
| Wither combat uses the ranged and flying goals with boss-specific attack rules. Bossbars follow entity tracking and stay through the death animation. The Nether Star spawns at the boss with a ten-minute lifetime. Pumpkin used separate main-head firing, proximity bossbars and an ordinary item lifetime. | `a97fa9a6a` |
| A dispenser keeps its shulker box when a boat obstructs placement. Pumpkin placed the box through the boat and consumed it. | `869531a50` |
| A rejected shulker box placement at the build ceiling leaves the box in the dispenser. Pumpkin consumed the box without placing it. | `a82a43555` |
| A queued block tick only runs on the block type that scheduled it. Replacing a primed dispenser with a dropper caused an extra, early ejection in Pumpkin. | `207e271a4` |
| A queued fluid tick only runs on its exact fluid type. Pumpkin ran a queued water tick on replacement lava, and a queued flowing-water tick on replacement still water. | `ba8e2a6f1` |

## Known unfixed differences

- Mixed floor/wall support can select a different attachment for player-placed skulls. Java 26.3 iterates the placement candidates in two phases. Pumpkin's shared skull placement does a single pass. Ordinary wall attachment and Wither construction use the current placement implementation.

## Verification

Live Java 26.3 comparisons confirmed that blocked and out-of-height shulker boxes stay in the dispenser, and that a replacement dropper retains two items through the original dispenser's tick. Lava replacing water after step three remained still through step 32 and spread at step 33. A still-water replacement ignored the old flowing-water tick at step five and spread at step eight.

The local Java and Pumpkin replay matched 44 observations across 162 commands. It checked the execute anchor, selector NBT and scoreboard matching, wrapped rotations, five-tick water flow, obstructed armor stand dispensing, Wither effect rejection, Nether Star age, and dispenser-built Withers. Dragon checks covered a command-summoned dragon, synthetic zero-health corpses with NoAI enabled and disabled, and one tick of dry-air fireball motion.

The affected crate library and binary tests passed with 1,451 tests and one ignored benchmark. All 12 dispenser GameTests passed. The seven world-save integration tests passed when run as an unprivileged user. The final-rename test depends on directory mode bits and fails as root, which can still perform the rename.

The full dragon respawn ritual, bossbar audience transitions, projectile attribution on a real client, and many imported boss flight transitions still need current-version differential coverage.

## Next candidates

- Dispenser container updates under repeated pulses, including pulses near chunk borders.
- Scheduled redstone and fluid ticks in loaded chunks outside simulation range, including the first eligible tick after moving closer or reloading a chunk.
- Shield, knockback and damage attribution cases that affect ordinary combat.

## Historical changes superseded during import

- Fill state filters and execute block predicates (`701809df2`, `0060dc6e4`) are in upstream `2a80f4024`. Terminal entity and block condition results (`4e8a17f07`) are in `c6bb20e18`.
- Heightmap coordinate order (`2936d578a`) is in `f38758a86`. Vanilla fluid replacement (`c6f054096`) is in `cfc4bffd2`. Occluded explosion damage (`ee6fbd95a`) is in `a58c63fbe`.
- Upstream `c331e9a3b` and `a5cee62f2` provide traveling dragon fireballs and shared projectile ownership, flight and explosion attribution. They supersede the standalone fireball implementation in `7e5115602` and Wither skull and spawn explosion changes `af7250483`, `fd6117bc1`, `e92422595`, `ae5ddbdde` and `2ae207080`. The current pipeline remains in use with the ported phase and skull-launch adjustments.
- Wither head target search (`aa35dbf55`, `79bf6c194`, `47bfb2e7e`, `6243d3c35`, `924bc8842`, `e549f92cb`) uses upstream `06bcb26af`. The mob AI refactor `a1867b33c` handles NoAI gating, controller ordering and route retention. The current ranged, wander and flying controllers cover `af7958ec7`, `095ba59ee`, `314d434de`, `8c6eadc03`, `92dd1faa1`, `207febfcd`, `5c3e6be36`, `9854b96b1`, `f33539598`, `23095d8c6` and `f42bd6258`.
- Wither distance despawn (`5d87e9bbd`) is in `4cf0bd009`. Enemy leashing (`d0034b1cd`) is in `9e0a612e9`. Silent NBT and suppressed voice sounds (`cd935722c` and parts of `3391fffed` and `3fa600fdf`) are in `4f4f50568`.
- Natural armor (`0412e6b8f`) uses the upstream attribute path (`c17871989`). Zero and dead-entity healing (`74b58b38c`, `9bcbdce59`) and inverted or attributed direct potions (`0b16aa957`, `ed474c889`) use upstream shared code. Player-only XP credit and persistence (`163d87bab` and part of `5c4fedff2`) are in `638beada5`.
- Upstream `0a9ddfd22` covers the Peaceful and air-under-arms checks and ordinary wall skull support (`5d18cb755`, `de46b2036`, `d3b3c0c11`, part of `cbb61a9a7`). The historic uncentered X/Z spawn (`d6e73bff0`) was corrected to Java 26.3's centered transform.
- The lab, its progress commits and the unvalidated Wither snapshot (`f9b709f4c`) were excluded. Bossbar audience updates now use the entity tracker.
