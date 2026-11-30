//! prototype03 — Escort. The player controls one flagship (WASD); three more
//! ships start beside it, on their own. Keys:
//!
//! - **1**: a search circle expands from the flagship. The nearest free ship
//!   it reaches starts following the flagship; if none is reached by its
//!   range, it stops.
//! - **2**: the most damaged follower stops following.
//! - **3**: the followers move on to the next formation.
//!
//! Followers keep in a loose group behind the flagship. The map is the same
//! as prototype02's, and the battle runs as usual: anything within reach fights.

use std::f32::consts::PI;

use super::captains::Skill;
use super::dominion::{Dominion, Formation, Owner, View};
use bevy::prelude::Entity;

use crate::sim::components::{Division, InDivision, Order, Ship, Slot};
use crate::voronoi::Vec2;
use crate::voronoi::raster::{Canvas, Rgb};

/// How far beside the home planet the ships start, in world pixels.
const START_GAP: f32 = 60.0;
/// The flagship's steering target, ahead of it in its direction of travel.
const STEER_PX: f32 = 80.0;
/// The expanding search circle's speed and its range (world pixels).
pub const PULSE_SPEED: f32 = 240.0;
pub const PULSE_RANGE: f32 = 200.0;
/// Followers keep this far behind the flagship.
const FOLLOW_GAP: f32 = 40.0;
/// Spread of the followers' slots behind the flagship (radians between them).
const SLOT_SPREAD: f32 = 0.6;
/// How long a formation change shows where the followers are going.
pub const GHOST_SECS: f32 = 4.0;
const GHOST_COL: Rgb = [150, 170, 210];
const PULSE_COL: Rgb = [240, 200, 90];
const FOLLOW_COL: Rgb = [235, 190, 80];
const FLAG_COL: Rgb = [255, 255, 255];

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
    /// Index into `Formation::PLAYER` for the followers.
    pub formation: usize,
    /// Steering this frame (unit length, or zero to stop).
    pub dir: Vec2,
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
        Some(Escort { flagship, ships, followers: Vec::new(), pulse: None, formation: 0, dir: Vec2::ZERO, ghosts: Vec::new(), ghost_secs: 0.0 })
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

    /// The followers move on to the next formation, and placeholders show
    /// where each one is going.
    pub fn cycle_formation(&mut self, d: &mut Dominion) {
        self.formation = (self.formation + 1) % Formation::PLAYER.len();
        let f = Formation::PLAYER[self.formation];
        for id in self.followers.clone() {
            d.set_formation(id, f);
        }
        self.ghosts = self.placeholders(d);
        self.ghost_secs = GHOST_SECS;
    }

    /// Where the followers' ships are going: their formation slots, in world pixels.
    fn placeholders(&self, d: &mut Dominion) -> Vec<Vec2> {
        let unit = d.unit();
        let mut out = Vec::new();
        for id in &self.followers {
            let Some(e) = d.fleet(*id).map(|f| f.division) else { continue };
            let Some(div) = d.world.get::<Division>(e).cloned() else { continue };
            let slots: Vec<Vec2> = d
                .world
                .query::<(&Slot, &InDivision)>()
                .iter(&d.world)
                .filter(|(_, idv)| idv.0 == e)
                .map(|(s, _)| s.0)
                .collect();
            out.extend(slots.into_iter().map(|s| div.to_world(s) * unit));
        }
        out
    }

    /// Counts the placeholders down.
    pub fn age(&mut self, dt: f32) {
        self.ghost_secs = (self.ghost_secs - dt).max(0.0);
    }

    /// Orders the flagship a little way along the steering direction (or
    /// holds it still).
    pub fn steer(&self, d: &mut Dominion) {
        let Some((at, facing, division)) = Self::flagship_at(d, self.flagship) else { return };
        let to = at + self.dir * STEER_PX;
        set_order(d, division, to, facing);
    }

    /// Orders each follower to its slot behind the flagship.
    pub fn follow(&self, d: &mut Dominion) {
        let Some((at, facing, _)) = Self::flagship_at(d, self.flagship) else { return };
        let n = self.followers.len() as f32;
        for (k, id) in self.followers.iter().enumerate() {
            let Some(division) = d.fleet(*id).map(|f| f.division) else { continue };
            let slot = (k as f32 - (n - 1.0) / 2.0) * SLOT_SPREAD;
            let to = at + Vec2::from_angle(facing + PI + slot) * FOLLOW_GAP;
            set_order(d, division, to, facing);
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
