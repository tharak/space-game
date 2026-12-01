//! prototype03 — Escort. The player moves a formation, not a ship: the
//! flagship and the ships that follow it each go to their place in the
//! formation. Three more ships start beside the flagship, on their own. Keys:
//!
//! - **W / S**: the formation moves forward / back along its heading.
//! - **A / D**: the formation turns left / right.
//! - **1**: a search circle expands from the flagship. The nearest free ship
//!   it reaches starts following; if none is reached by its range, it stops.
//! - **2**: the most damaged follower stops following.
//! - **3**: the formation changes shape.
//!
//! The followers keep in their formation ahead of the flagship. The map is the
//! same as prototype02's, and the battle runs as usual: anything within reach fights.

use super::captains::Skill;
use super::dominion::{Dominion, Owner, View};
use bevy::prelude::Entity;

use crate::sim::components::{Division, Order, Ship};
use crate::voronoi::Vec2;
use crate::voronoi::raster::{Canvas, Rgb};

/// How far beside the home planet the ships start, in world pixels.
const START_GAP: f32 = 60.0;
/// How fast the formation turns, in radians a second.
const TURN_RATE: f32 = 2.0;
/// The formation moves at this share of the flagship's speed, so the ships can keep their places.
const FORMATION_SPEED_SHARE: f32 = 0.6;
/// Gap between neighbouring ships in a formation (world pixels): half the old gap.
const SPACING: f32 = 20.0;
/// The formations, as slots around the anchor: x is ahead of it, y to its left
/// (world pixels). The followers take the slots in the order they joined.
const FORMATIONS: [&[(f32, f32)]; 2] = [
    // Wedge: two ships either side, a step ahead, and one further ahead.
    &[(SPACING, SPACING), (SPACING, -SPACING), (2.0 * SPACING, 0.0)],
    // Column: one ahead of the other.
    &[(SPACING, 0.0), (2.0 * SPACING, 0.0), (3.0 * SPACING, 0.0)],
];
/// The expanding search circle's speed and its range (world pixels).
pub const PULSE_SPEED: f32 = 240.0;
pub const PULSE_RANGE: f32 = 200.0;
// The boid rules, from SpaceCommanders' boids simulation (world pixels and seconds).
/// Followers closer than this push each other apart.
const SEPARATION_DIST: f32 = 16.0;
const SEPARATION_WEIGHT: f32 = 6.5;
/// Share of the speed a follower turns toward the average heading of the others.
const ALIGNMENT_WEIGHT: f32 = 0.18;
/// Share of the speed a follower turns toward the flagship's heading.
const DESIRED_HEADING_WEIGHT: f32 = 0.25;
/// Within this distance of its slot a follower is in place.
const ARRIVAL_DIST: f32 = 4.0;
/// Within this distance of its slot separation eases off to `FINAL_APPROACH_SEP`.
const FINAL_APPROACH_DIST: f32 = 40.0;
const FINAL_APPROACH_SEP: f32 = 0.15;
/// How fast velocity follows the forces, and the speed under which heading stays.
const VELOCITY_RESPONSE: f32 = 1.55;
const HEADING_VEL_THRESHOLD: f32 = 1.0;
/// The order is placed this many seconds ahead along the boid's velocity.
const LOOKAHEAD: f32 = 2.0;
/// How long a formation change shows where the followers are going.
pub const GHOST_SECS: f32 = 4.0;
const GHOST_COL: Rgb = [150, 170, 210];
const PULSE_COL: Rgb = [240, 200, 90];
const FOLLOW_COL: Rgb = [235, 190, 80];
const FLAG_COL: Rgb = [255, 255, 255];

/// A follower's velocity (world pixels a second) between ticks. Its position
/// and heading come from its fleet.
#[derive(Clone, Copy, Debug, Default)]
pub struct Boid {
    pub id: u32,
    pub vel: Vec2,
}

/// The player's flagship and its ships.
#[derive(Clone, Debug)]
pub struct Escort {
    /// The flagship's fleet.
    pub flagship: u32,
    /// Every ship the player has besides the flagship (fleet ids).
    pub ships: Vec<u32>,
    /// The ships following the flagship, in the order they joined.
    pub followers: Vec<u32>,
    /// The search circle's radius in world pixels, while it runs.
    pub pulse: Option<f32>,
    /// Index into `FORMATIONS`.
    pub formation: usize,
    /// Where the formation is: the flagship's place, which the player moves.
    pub anchor: Vec2,
    /// The formation's heading in radians (the way it faces and turns).
    pub heading: f32,
    /// This frame's drive: +1 forward, -1 back, 0 to hold still.
    pub throttle: f32,
    /// This frame's turn: +1 right, -1 left, 0 to keep the heading.
    pub turn: f32,
    /// The followers' boid state, one per follower.
    pub boids: Vec<Boid>,
    /// Placeholder positions (world pixels) where the followers are going
    /// after a formation change, and how long they stay up.
    pub ghosts: Vec<Vec2>,
    pub ghost_secs: f32,
}

impl Escort {
    /// The flagship and three ships beside Blue's home planet.
    pub fn start(d: &mut Dominion) -> Option<Escort> {
        let home = d.planets.iter().find(|p| p.home_of == Some(0))?.pos;
        let centre = Vec2::new(d.cfg.w as f32, d.cfg.h as f32) * 0.5;
        let dir = (centre - home).normalize_or_zero();
        let side = Vec2::new(-dir.y, dir.x);
        let at = home + dir * START_GAP;
        let owner = Owner::Side(0);
        // Spawned bare (as the game's own flagships are), then the captain's
        // flagship is its only ship.
        let flagship = d.spawn(owner, at, dir.to_angle(), 0, None);
        d.add_captain(flagship, Skill::Survivor)?;
        let ships = (0..3)
            .map(|k| {
                let off = (k as f32 - 1.0) * 40.0;
                d.add_fleet(owner, at + side * off - dir * 40.0, dir.to_angle(), 1, None)
            })
            .collect();
        Some(Escort {
            flagship,
            ships,
            followers: Vec::new(),
            pulse: None,
            formation: 0,
            anchor: at,
            heading: dir.to_angle(),
            throttle: 0.0,
            turn: 0.0,
            boids: Vec::new(),
            ghosts: Vec::new(),
            ghost_secs: 0.0,
        })
    }

    fn flagship_at(d: &Dominion, id: u32) -> Option<(Vec2, f32, Entity)> {
        d.fleet(id).map(|f| (f.pos, f.facing, f.division))
    }

    /// Starts the search circle, unless every ship already follows.
    pub fn start_pulse(&mut self) {
        if self.pulse.is_none() && self.free().next().is_some() {
            self.pulse = Some(0.0);
        }
    }

    /// The ships not following the flagship.
    fn free(&self) -> impl Iterator<Item = u32> + '_ {
        self.ships.iter().copied().filter(|id| !self.followers.contains(id))
    }

    /// Grows the search circle; the nearest free ship it reaches joins.
    pub fn pulse_tick(&mut self, d: &Dominion, dt: f32) {
        let Some(r) = self.pulse else { return };
        let r = r + PULSE_SPEED * dt;
        let Some((at, _, _)) = Self::flagship_at(d, self.flagship) else {
            self.pulse = None;
            return;
        };
        let hit = self
            .free()
            .filter_map(|id| d.fleet(id).map(|f| (id, f.pos.distance(at))))
            .filter(|(_, dist)| *dist <= r)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((id, _)) = hit {
            self.followers.push(id);
            self.pulse = None;
        } else if r >= PULSE_RANGE {
            self.pulse = None;
        } else {
            self.pulse = Some(r);
        }
    }

    /// Stops the most damaged follower following.
    pub fn drop_most_damaged(&mut self, d: &Dominion) {
        let worst = self
            .followers
            .iter()
            .enumerate()
            .filter_map(|(k, id)| d.fleet(*id).map(|f| (k, hull_share(d, &f.ship_ids))))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((k, _)) = worst {
            self.followers.remove(k);
        }
    }

    /// The formation changes shape; placeholders show where the followers are going.
    pub fn cycle_formation(&mut self) {
        self.formation = (self.formation + 1) % FORMATIONS.len();
        self.ghosts = (0..self.followers.len()).map(|k| self.slot_of(k)).collect();
        self.ghost_secs = GHOST_SECS;
    }

    /// Follower `k`'s place in the current formation, in world pixels.
    fn slot_of(&self, k: usize) -> Vec2 {
        let slots = FORMATIONS[self.formation];
        let (ahead, left) = slots[k.min(slots.len() - 1)];
        let fwd = Vec2::from_angle(self.heading);
        self.anchor + fwd * ahead + fwd.perp() * left
    }

    /// Counts the placeholders down.
    pub fn age(&mut self, dt: f32) {
        self.ghost_secs = (self.ghost_secs - dt).max(0.0);
    }

    /// Turns the formation by `turn`, moves its anchor `throttle` along the
    /// heading, and orders the flagship onto the anchor, facing the heading.
    pub fn steer(&mut self, d: &mut Dominion, dt: f32) {
        let Some((_, _, division)) = Self::flagship_at(d, self.flagship) else { return };
        self.heading += self.turn * TURN_RATE * dt;
        let speed = d.tuning.speed * FORMATION_SPEED_SHARE;
        self.anchor += Vec2::from_angle(self.heading) * self.throttle * speed * dt;
        set_order(d, division, self.anchor, self.heading);
    }

    /// Moves each follower with the boid rules: it is pulled toward its place
    /// in the formation, pushed off its neighbours (the other followers and
    /// the flagship), and turns toward the others' average heading and the
    /// formation's. The battle then moves it toward a point a little ahead along
    /// its velocity.
    pub fn follow(&mut self, d: &mut Dominion, dt: f32) {
        let Some((at, _, _)) = Self::flagship_at(d, self.flagship) else { return };
        let speed = d.tuning.speed;
        // Keep one boid per follower.
        let followers = self.followers.clone();
        self.boids.retain(|b| followers.contains(&b.id));
        for id in &followers {
            if !self.boids.iter().any(|b| b.id == *id) {
                self.boids.push(Boid { id: *id, vel: Vec2::ZERO });
            }
        }
        // The followers as they are now: position, heading, division.
        let snap: Vec<(u32, Vec2, Vec2, Entity)> = followers
            .iter()
            .filter_map(|id| d.fleet(*id).map(|f| (*id, f.pos, Vec2::from_angle(f.facing), f.division)))
            .collect();
        let flag_heading = Vec2::from_angle(self.heading);
        for (k, (id, pos, heading, division)) in snap.iter().enumerate() {
            let slot = self.slot_of(k);
            let Some(b) = self.boids.iter_mut().find(|b| b.id == *id) else { continue };
            let to_slot = slot - *pos;
            let dist = to_slot.length();
            let arrived = dist <= ARRIVAL_DIST;
            let mut force = if arrived { Vec2::ZERO } else { to_slot.normalize_or_zero() * speed };
            // Near the slot, separation eases off so the ranks can close.
            let approach = if dist >= FINAL_APPROACH_DIST {
                0.0
            } else {
                ((FINAL_APPROACH_DIST - dist) / (FINAL_APPROACH_DIST - ARRIVAL_DIST).max(1.0)).clamp(0.0, 1.0)
            };
            let sep_weight = SEPARATION_WEIGHT * (1.0 - approach * (1.0 - FINAL_APPROACH_SEP));
            // Separation from every neighbour, the flagship included.
            let neighbours = snap.iter().filter(|o| o.0 != *id).map(|o| o.1).chain(std::iter::once(at));
            for other in neighbours {
                let sep = pos.distance(other);
                if sep >= SEPARATION_DIST {
                    continue;
                }
                force += (*pos - other).normalize_or_zero() * (SEPARATION_DIST - sep) * sep_weight;
            }
            // Alignment with the other followers' headings.
            let mut align = Vec2::ZERO;
            let mut count = 0;
            for o in snap.iter().filter(|o| o.0 != *id) {
                align += o.2;
                count += 1;
            }
            if count > 0 {
                force += align.normalize_or_zero() * speed * ALIGNMENT_WEIGHT;
            }
            if !arrived {
                force += flag_heading * speed * DESIRED_HEADING_WEIGHT;
            }
            b.vel += (force - b.vel) * (dt * VELOCITY_RESPONSE).min(1.0);
            let next_heading = if b.vel.length() > HEADING_VEL_THRESHOLD { b.vel.normalize() } else { *heading };
            let target = *pos + b.vel * LOOKAHEAD;
            set_order(d, *division, target, next_heading.to_angle());
        }
    }

    /// The search circle, the lines to the followers, and the flagship's ring.
    pub fn draw(&self, d: &Dominion, c: &mut Canvas, view: &View) {
        let Some((at, _, _)) = Self::flagship_at(d, self.flagship) else { return };
        let flag = view.to_screen(at);
        for id in &self.followers {
            if let Some(f) = d.fleet(*id) {
                c.dashed_line(view.to_screen(f.pos), flag, 6.0, 5.0, FOLLOW_COL, 0.8);
            }
        }
        if self.ghost_secs > 0.0 {
            for g in &self.ghosts {
                c.circle(view.to_screen(*g), 5.0, GHOST_COL, 0.7);
            }
        }
        if let Some(r) = self.pulse {
            c.circle(flag, r * view.zoom, PULSE_COL, 0.9);
        }
        c.circle(flag, 9.0, FLAG_COL, 0.9);
    }
}

/// The hull share of a fleet's ships (1.0 when they have none).
fn hull_share(d: &Dominion, ships: &[Entity]) -> f32 {
    let (mut hull, mut max) = (0.0, 0.0);
    for e in ships {
        if let Some(s) = d.world.get::<Ship>(*e) {
            hull += s.hull;
            max += s.max_hull;
        }
    }
    if max > 0.0 { hull / max } else { 1.0 }
}

/// Orders a division to move to `to` (world pixels) and face `facing`.
fn set_order(d: &mut Dominion, division: Entity, to: Vec2, facing: f32) {
    let unit = d.unit();
    if let Some(mut div) = d.world.get_mut::<Division>(division) {
        div.order = Order::MoveTo { to: to / unit, facing };
    }
}
