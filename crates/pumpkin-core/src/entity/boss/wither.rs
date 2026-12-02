use crossbeam::atomic::AtomicCell;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicI32, Ordering},
};
use uuid::Uuid;

use pumpkin_data::{
    Block,
    attributes::Attributes,
    damage::DamageType,
    entity::EntityType,
    item::Item,
    item_stack::ItemStack,
    tag::{self, Taggable},
    tracked_data,
    world::WorldEvent,
};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_util::{
    Difficulty,
    math::{cos, position::BlockPos, sin, vector3::Vector3},
};
use pumpkin_world::world::BlockFlags;

use crate::{
    entity::{
        Entity, EntityBase,
        ai::behavior::hunting::{self, Hunt},
        ai::control::flying_move_control::FlyingMoveControl,
        ai::goal::{
            Controls, Goal, look_around::RandomLookAroundGoal, look_at_entity::LookAtEntityGoal,
            ranged_attack::RangedAttackGoal, revenge::RevengeGoal,
            water_avoiding_random_flying::WaterAvoidingRandomFlyingGoal,
        },
        ai::pathfinder::Navigator,
        ai::target_match::TargetMatch,
        ai::target_predicate::TargetPredicate,
        item::ItemEntity,
        living::LivingEntity,
        mob::{Mob, MobEntity, RangedAttackMob},
        projectile::wither_skull::WitherSkullEntity,
    },
    world::{
        ExplosionInteraction,
        bossbar::{Bossbar, BossbarColor, BossbarDivisions, BossbarFlags},
    },
};

const INVULNERABLE_TICKS: i32 = 220;

struct WitherDoNothingGoal(Weak<WitherEntity>);

impl Goal for WitherDoNothingGoal {
    fn can_start(&mut self, _mob: &dyn Mob) -> bool {
        self.0
            .upgrade()
            .is_some_and(|wither| wither.get_invulnerable_ticks() > 0)
    }

    fn controls(&self) -> Controls {
        Controls::MOVE | Controls::JUMP | Controls::LOOK
    }
}

const WITHER_HUNTS: &[Hunt] = &[Hunt::new(
    2,
    TargetMatch::AllExcept(&tag::EntityType::MINECRAFT_WITHER_FRIENDS),
    false,
)
.every(0)
.matching(|_hunter, target, _world| is_attackable(target))];

/// Vanilla `attackable()`: false only for armor stands.
fn is_attackable(target: &LivingEntity) -> bool {
    target.entity.entity_type != &EntityType::ARMOR_STAND
}

pub struct WitherEntity {
    pub mob_entity: MobEntity,
    pub invulnerable_ticks: AtomicI32,
    pub destroy_blocks_tick: AtomicI32,
    pub next_head_update: [AtomicI32; 2],
    pub idle_head_updates: [AtomicI32; 2],
    pub alternative_targets: [AtomicI32; 3],
    pub bossbar_uuid: Uuid,
    pub bossbar_players: Mutex<Vec<Uuid>>,
    bossbar_progress: AtomicCell<f32>,
    pub dropped_loot: AtomicBool,
}

impl WitherEntity {
    pub fn new(entity: Entity) -> Arc<Self> {
        let mut mob_entity = MobEntity::new(entity);
        *mob_entity
            .move_control
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Box::new(FlyingMoveControl::new(10, false));
        let navigator = mob_entity
            .navigator
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *navigator = Navigator::flying();
        navigator.set_can_open_doors(false);
        navigator.set_can_float(true);
        let wither = Self {
            mob_entity,
            invulnerable_ticks: AtomicI32::new(0),
            destroy_blocks_tick: AtomicI32::new(0),
            next_head_update: [AtomicI32::new(0), AtomicI32::new(0)],
            idle_head_updates: [AtomicI32::new(0), AtomicI32::new(0)],
            alternative_targets: [AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0)],
            bossbar_uuid: Uuid::new_v4(),
            bossbar_players: Mutex::new(Vec::new()),
            bossbar_progress: AtomicCell::new(1.0),
            dropped_loot: AtomicBool::new(false),
        };
        let mob_arc = Arc::new(wither);
        let mob_weak: Weak<dyn Mob> = {
            let mob_arc: Arc<dyn Mob> = mob_arc.clone();
            Arc::downgrade(&mob_arc)
        };
        let ranged_weak: Weak<dyn RangedAttackMob> = {
            let ranged: Arc<dyn RangedAttackMob> = mob_arc.clone();
            Arc::downgrade(&ranged)
        };

        {
            let goal_selector = &mob_arc.mob_entity.goals_selector;
            let target_selector = &mob_arc.mob_entity.target_selector;

            goal_selector.add_goal(0, Box::new(WitherDoNothingGoal(Arc::downgrade(&mob_arc))));
            goal_selector.add_goal(
                2,
                Box::new(RangedAttackGoal::new(ranged_weak, 1.0, 40, 20.0)),
            );
            goal_selector.add_goal(5, Box::new(WaterAvoidingRandomFlyingGoal::new(1.0)));
            goal_selector.add_goal(
                6,
                LookAtEntityGoal::with_default(mob_weak, &EntityType::PLAYER, 8.0),
            );
            goal_selector.add_goal(7, Box::new(RandomLookAroundGoal::default()));

            target_selector.add_goal(1, Box::new(RevengeGoal::new(true)));
            hunting::apply(target_selector, &mob_arc.mob_entity, WITHER_HUNTS);
        };

        mob_arc
    }

    #[must_use]
    pub fn get_invulnerable_ticks(&self) -> i32 {
        self.invulnerable_ticks.load(Ordering::Relaxed)
    }

    pub fn set_invulnerable_ticks(&self, ticks: i32) {
        self.invulnerable_ticks.store(ticks, Ordering::Relaxed);
        self.mob_entity
            .living_entity
            .entity
            .set_synced_data(tracked_data::wither::DATA_ID_INV, VarInt(ticks));
    }

    #[must_use]
    pub fn get_alternative_target(&self, head: usize) -> i32 {
        if head < 3 {
            self.alternative_targets[head].load(Ordering::Relaxed)
        } else {
            0
        }
    }

    pub fn set_alternative_target(&self, head: usize, entity_id: i32) {
        if head < 3 {
            let old = self.alternative_targets[head].swap(entity_id, Ordering::Relaxed);
            if old != entity_id {
                let tracker_id = match head {
                    0 => tracked_data::wither::DATA_TARGET_A,
                    1 => tracked_data::wither::DATA_TARGET_B,
                    _ => tracked_data::wither::DATA_TARGET_C,
                };
                self.mob_entity
                    .living_entity
                    .entity
                    .set_synced_data(tracker_id, VarInt(entity_id));
            }
        }
    }

    #[must_use]
    pub fn is_powered(&self) -> bool {
        let living = &self.mob_entity.living_entity;
        living.health.load() <= living.get_max_health() / 2.0
    }

    pub fn make_invulnerable(&self) {
        self.set_invulnerable_ticks(INVULNERABLE_TICKS);
        self.bossbar_progress.store(0.0);
        self.mob_entity
            .living_entity
            .set_health(self.mob_entity.living_entity.get_max_health() / 3.0);
    }

    #[must_use]
    pub fn can_destroy(block: &Block) -> bool {
        block != &Block::AIR && !block.has_tag(&tag::Block::MINECRAFT_WITHER_IMMUNE)
    }

    fn head_position(&self, head: usize) -> Vector3<f64> {
        let living = &self.mob_entity.living_entity;
        let mut position = living.entity.pos.load();
        let scale = living.get_attribute_value(&Attributes::SCALE) as f32;
        let height = if head == 0 { 3.0 } else { 2.2 };
        position.y += f64::from(height * scale);
        if head == 0 {
            return position;
        }
        let angle = (living.entity.body_yaw.load() + 180.0 * (head as f32 - 1.0)).to_radians();
        position.x += f64::from(cos(angle)) * 1.3 * f64::from(scale);
        position.z += f64::from(sin(angle)) * 1.3 * f64::from(scale);
        position
    }

    fn shoot_skull(&self, head: usize, target_pos: Vector3<f64>, dangerous: bool) {
        let entity = &self.mob_entity.living_entity.entity;
        let world = entity.world.load();

        if !entity.silent.load(Ordering::Relaxed) {
            world.sync_world_event(WorldEvent::SoundWitherBossShoot, entity.block_pos.load(), 0);
        }

        let head_pos = self.head_position(head);

        let skull_entity = Entity::from_uuid(
            Uuid::new_v4(),
            (*world).clone(),
            head_pos,
            &EntityType::WITHER_SKULL,
        );
        let skull = Arc::new(WitherSkullEntity::new_shot(
            skull_entity,
            entity,
            dangerous,
            target_pos - head_pos,
        ));
        world.spawn_entity(skull);
    }

    fn set_bossbar_progress(&self, progress: f32) {
        let players = self.get_entity().world.load().players.load_full();
        let bossbar_players = self
            .bossbar_players
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.bossbar_progress.swap(progress).to_bits() != progress.to_bits() {
            for player in players.iter() {
                if bossbar_players.contains(&player.gameprofile.id) {
                    player.update_bossbar_health(&self.bossbar_uuid, progress);
                }
            }
        }
    }

    fn remove_all_bossbar(&self, world: &Arc<crate::world::World>) {
        let mut bossbar_players = self
            .bossbar_players
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let players = world.players.load();
        for player in players.iter() {
            if bossbar_players.contains(&player.gameprofile.id) {
                player.remove_bossbar(self.bossbar_uuid);
            }
        }
        bossbar_players.clear();
    }

    fn tick_wither_movement(&self) {
        let entity = &self.mob_entity.living_entity.entity;
        let mut movement = entity.velocity.load().multiply(1.0, 0.6, 1.0);
        let target_id = self.get_alternative_target(0);
        if target_id > 0
            && let Some(target) = entity.world.load().get_entity_by_id(target_id)
        {
            let target_pos = target.get_entity().pos.load();
            let pos = entity.pos.load();
            if pos.y < target_pos.y || (!self.is_powered() && pos.y < target_pos.y + 5.0) {
                movement.y = movement.y.max(0.0);
                movement.y += 0.3 - movement.y * 0.6;
            }
            let delta = Vector3::new(target_pos.x - pos.x, 0.0, target_pos.z - pos.z);
            if delta.horizontal_length_squared() > 9.0 {
                let direction = delta.normalize();
                movement.x += direction.x * 0.3 - movement.x * 0.6;
                movement.z += direction.z * 0.3 - movement.z * 0.6;
            }
        }
        entity.velocity.store(movement);
        if movement.horizontal_length_squared() > 0.05 {
            let yaw = (movement.z.atan2(movement.x).to_degrees() as f32) - 90.0;
            entity.set_rotation(yaw, entity.pitch.load());
        }
    }

    #[expect(clippy::too_many_lines)]
    fn tick_wither(&self) {
        let entity = &self.mob_entity.living_entity.entity;
        let world = entity.world.load();
        let invul = self.get_invulnerable_ticks();
        let tick_count = entity.tick_count.load(Ordering::Relaxed);

        if invul > 0 {
            let new_count = invul - 1;
            let progress = (1.0 - (new_count as f32) / INVULNERABLE_TICKS as f32).clamp(0.0, 1.0);
            self.set_bossbar_progress(progress);

            if new_count <= 0 {
                let pos = entity.pos.load();
                let eye_y = pos.y + entity.get_eye_height();
                world.explode_from(
                    self,
                    Vector3::new(pos.x, eye_y, pos.z),
                    7.0,
                    ExplosionInteraction::Mob,
                );

                if !entity.silent.load(Ordering::Relaxed) {
                    world.sync_global_world_event(
                        WorldEvent::SoundWitherBossSpawn,
                        entity.block_pos.load(),
                        0,
                    );
                }
            }

            self.set_invulnerable_ticks(new_count);
            if tick_count % 10 == 0 {
                self.mob_entity.living_entity.heal(10.0);
            }
        } else {
            let living = &self.mob_entity.living_entity;

            // Side heads attack logic
            let difficulty = world.level_info.load().difficulty;
            let wither_pos = entity.pos.load();

            for i in 1..=2 {
                let next_update = self.next_head_update[i - 1].load(Ordering::Relaxed);
                if tick_count >= next_update {
                    let rand_delay = rand::random_range(0..10);
                    self.next_head_update[i - 1]
                        .store(tick_count + 10 + rand_delay, Ordering::Relaxed);

                    if (difficulty == Difficulty::Normal || difficulty == Difficulty::Hard)
                        && self.idle_head_updates[i - 1].fetch_add(1, Ordering::Relaxed) > 15
                    {
                        let (xt, yt, zt) = (
                            wither_pos.x + rand::random_range(-10.0..10.0),
                            wither_pos.y + rand::random_range(-5.0..5.0),
                            wither_pos.z + rand::random_range(-10.0..10.0),
                        );
                        self.shoot_skull(i + 1, Vector3::new(xt, yt, zt), true);
                        self.idle_head_updates[i - 1].store(0, Ordering::Relaxed);
                    }

                    let head_target_id = self.get_alternative_target(i);
                    if head_target_id > 0 {
                        let head_target = world.get_entity_by_id(head_target_id);
                        if let Some(target) = head_target {
                            let t_pos = target.get_entity().pos.load();
                            if self.can_attack(target.as_ref())
                                && (wither_pos - t_pos).length_squared() <= 900.0
                                && self.has_line_of_sight(target.get_entity())
                            {
                                let eye_h = target.get_entity().get_eye_height();
                                self.shoot_skull(
                                    i + 1,
                                    Vector3::new(t_pos.x, t_pos.y + eye_h * 0.5, t_pos.z),
                                    false,
                                );
                                let next_delay = 40 + rand::random_range(0..20);
                                self.next_head_update[i - 1]
                                    .store(tick_count + next_delay, Ordering::Relaxed);
                                self.idle_head_updates[i - 1].store(0, Ordering::Relaxed);
                            } else {
                                self.set_alternative_target(i, 0);
                            }
                        } else {
                            self.set_alternative_target(i, 0);
                        }
                    } else {
                        // Vanilla `TARGETING_CONDITIONS`: combat test within 20, players included.
                        let search_box = entity.bounding_box.load().expand(20.0, 8.0, 20.0);
                        let predicate =
                            TargetPredicate::create_attackable().set_base_max_distance(20.0);
                        let mut candidates = world.get_all_at_box(&search_box);
                        candidates.retain(|candidate| {
                            let candidate_entity = candidate.get_entity();
                            !candidate_entity
                                .entity_type
                                .has_tag(&tag::EntityType::MINECRAFT_WITHER_FRIENDS)
                                && candidate.get_living_entity().is_some_and(is_attackable)
                                && predicate.test(&world, Some(self), candidate.as_ref())
                        });

                        if !candidates.is_empty() {
                            let idx = rand::random_range(0..candidates.len());
                            self.set_alternative_target(i, candidates[idx].get_entity().entity_id);
                        }
                    }
                }
            }

            let main_target = self
                .mob_entity
                .get_target()
                .map_or(0, |target| target.get_entity().entity_id);
            self.set_alternative_target(0, main_target);

            // Block destruction
            let destroy_tick = self.destroy_blocks_tick.load(Ordering::Relaxed);
            if destroy_tick > 0 {
                let next_destroy = destroy_tick - 1;
                self.destroy_blocks_tick
                    .store(next_destroy, Ordering::Relaxed);

                if next_destroy == 0 && world.level_info.load().game_rules.mob_griefing {
                    let bb = entity.bounding_box.load();
                    let bb_width = bb.max.x - bb.min.x;
                    let bb_height = bb.max.y - bb.min.y;
                    let width = (bb_width as f32 / 2.0 + 1.0).floor() as i32;
                    let height = (bb_height as f32).floor() as i32;
                    let min_pos = entity.block_pos.load();
                    let mut destroyed = false;

                    let mut flags = BlockFlags::NOTIFY_ALL;
                    if !world.level_info.load().game_rules.block_drops {
                        flags |= BlockFlags::SKIP_DROPS;
                    }
                    for pos in BlockPos::between_closed_coords(
                        min_pos.0.x - width,
                        min_pos.0.y,
                        min_pos.0.z - width,
                        min_pos.0.x + width,
                        min_pos.0.y + height,
                        min_pos.0.z + width,
                    ) {
                        let (block, state) = world.get_block_and_state(&pos);
                        if !state.is_air() && Self::can_destroy(block) {
                            destroyed |=
                                world.break_block_if_state(&pos, state.id, flags).is_some();
                        }
                    }

                    if destroyed {
                        world.sync_world_event(
                            WorldEvent::SoundWitherBlockBreak,
                            entity.block_pos.load(),
                            0,
                        );
                    }
                }
            }

            if tick_count % 20 == 0 {
                living.heal(1.0);
            }
            let max_health = living.get_max_health();
            let health = living.health.load();
            let progress = if max_health > 0.0 {
                (health / max_health).clamp(0.0, 1.0)
            } else {
                0.0
            };
            self.set_bossbar_progress(progress);
        }
    }
}

impl RangedAttackMob for WitherEntity {
    fn perform_ranged_attack(&self, target: &Arc<dyn EntityBase>, _power: f32) {
        let entity = target.get_entity();
        let mut target_pos = entity.pos.load();
        target_pos.y += entity.get_eye_height() * 0.5;
        self.shoot_skull(0, target_pos, rand::random::<f32>() < 0.001);
    }
}

impl Mob for WitherEntity {
    fn on_removed(&self) {
        self.remove_all_bossbar(&self.get_entity().world.load());
    }

    fn remove_when_far_away(&self, _distance_sq: f64) -> bool {
        false
    }

    fn get_mob_entity(&self) -> &MobEntity {
        &self.mob_entity
    }

    fn tick_links(&self) -> Vec<i32> {
        self.alternative_targets
            .iter()
            .map(|target| target.load(Ordering::Relaxed))
            .filter(|&target| target > 0)
            .collect()
    }

    fn has_global_tick_reach(&self) -> bool {
        // The spawn explosion can start a chain of block updates.
        self.get_invulnerable_ticks() == 1 && !self.mob_entity.is_no_ai()
    }

    fn mob_init_data_tracker(&self) {
        let entity = &self.mob_entity.living_entity.entity;
        entity.set_synced_data(
            tracked_data::wither::DATA_TARGET_A,
            VarInt(self.get_alternative_target(0)),
        );
        entity.set_synced_data(
            tracked_data::wither::DATA_TARGET_B,
            VarInt(self.get_alternative_target(1)),
        );
        entity.set_synced_data(
            tracked_data::wither::DATA_TARGET_C,
            VarInt(self.get_alternative_target(2)),
        );
        entity.set_synced_data(
            tracked_data::wither::DATA_ID_INV,
            VarInt(self.get_invulnerable_ticks()),
        );
    }

    fn mob_tick(&self, _caller: &dyn EntityBase) {
        if self.mob_entity.living_entity.is_alive() {
            self.tick_wither_movement();
        }
    }

    fn custom_server_ai_step(&self, _caller: &dyn EntityBase) {
        self.tick_wither();
    }

    fn pre_damage_with_context(
        &self,
        damage_type: DamageType,
        source: Option<&dyn EntityBase>,
        cause: Option<&dyn EntityBase>,
    ) -> bool {
        if self.get_entity().is_invulnerable_to(&damage_type, cause)
            || damage_type.has_tag(&tag::DamageType::MINECRAFT_WITHER_IMMUNE_TO)
            || cause.is_some_and(|attacker| {
                let entity_type = attacker.get_entity().entity_type;
                entity_type == &EntityType::WITHER
                    || entity_type.has_tag(&tag::EntityType::MINECRAFT_WITHER_FRIENDS)
            })
            || (self.get_invulnerable_ticks() > 0
                && !damage_type.has_tag(&tag::DamageType::MINECRAFT_BYPASSES_INVULNERABILITY))
            || (self.is_powered()
                && source.is_some_and(|projectile| {
                    let entity_type = projectile.get_entity().entity_type;
                    entity_type == &EntityType::ARROW
                        || entity_type == &EntityType::SPECTRAL_ARROW
                        || entity_type == &EntityType::TRIDENT
                        || entity_type == &EntityType::WIND_CHARGE
                }))
        {
            return false;
        }

        // Vanilla primes retaliation before base damage can reject a hit on cooldown.
        let _ =
            self.destroy_blocks_tick
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |ticks| {
                    (ticks <= 0).then_some(20)
                });
        for idle in &self.idle_head_updates {
            idle.fetch_add(3, Ordering::Relaxed);
        }
        true
    }

    fn on_damage(&self, _damage_type: DamageType, _source: Option<&dyn EntityBase>) {
        let living = &self.mob_entity.living_entity;
        // Drop in the lethal hit so a save during the death animation cannot lose the star.
        if !living.dead.load(Ordering::Relaxed) || self.dropped_loot.swap(true, Ordering::SeqCst) {
            return;
        }

        let world = living.entity.world.load_full();
        if world.level_info.load().game_rules.mob_drops {
            let stack = ItemStack::new(1, &Item::NETHER_STAR);
            let entity = Entity::new(world.clone(), living.entity.pos.load(), &EntityType::ITEM);
            if world.fire_item_spawn_event(&entity, &stack) {
                let item = ItemEntity::new(entity, stack);
                item.set_extended_lifetime();
                world.spawn_entity(Arc::new(item));
            }
        }
    }

    fn start_seen_by_player(&self, player: &crate::entity::player::Player) {
        let mut bossbar_players = self
            .bossbar_players
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !self.get_entity().is_removed() && !bossbar_players.contains(&player.gameprofile.id) {
            bossbar_players.push(player.gameprofile.id);
            player.send_bossbar(&Bossbar {
                uuid: self.bossbar_uuid,
                title: self.get_display_name(),
                health: self.bossbar_progress.load(),
                color: BossbarColor::Purple,
                division: BossbarDivisions::NoDivision,
                flags: BossbarFlags::DARKEN_SKY,
            });
        }
    }

    fn on_custom_name_changed(&self) {
        let title = self.get_display_name();
        let players = self.get_entity().world.load().players.load_full();
        let bossbar_players = self
            .bossbar_players
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for player in players.iter() {
            if bossbar_players.contains(&player.gameprofile.id) {
                player.update_bossbar_title(&self.bossbar_uuid, title.clone());
            }
        }
    }

    fn stop_seen_by_player(&self, player: &crate::entity::player::Player) {
        let mut bossbar_players = self
            .bossbar_players
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(index) = bossbar_players
            .iter()
            .position(|uuid| *uuid == player.gameprofile.id)
        {
            bossbar_players.swap_remove(index);
            player.remove_bossbar(self.bossbar_uuid);
        }
    }

    fn mob_write_nbt(&self, nbt: &mut NbtCompound) {
        nbt.put_int("Invul", self.get_invulnerable_ticks());
    }

    fn mob_read_nbt(&self, nbt: &NbtCompound) {
        self.set_invulnerable_ticks(nbt.get_int("Invul").unwrap_or(0));
    }
}
