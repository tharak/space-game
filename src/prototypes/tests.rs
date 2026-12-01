use super::dominion::*;
use super::captains::Skill;
use super::highways::closest_on_segment;
use crate::sim::components::{Morale, Ship, Stores, Supply};
use crate::voronoi::Vec2;
use crate::voronoi::sites::VoronoiConfig;

fn cfg() -> VoronoiConfig {
    VoronoiConfig { sites: 30, w: 720, h: 400, ..Default::default() }
}

fn world() -> Dominion {
    Dominion::new(&cfg(), 12, 3, Tuning::default())
}

/// No independents: their planets make nothing and threaten nothing, and
/// their garrisons are gone, so only the sides are on the map.
fn no_independents(d: &mut Dominion) {
    for p in d.planets.iter_mut().filter(|p| p.owner == Owner::Independent) {
        p.value = 0;
    }
    let garrisons: Vec<u32> = d.fleets.iter().filter(|f| f.owner == Owner::Independent).map(|f| f.id).collect();
    for id in garrisons {
        d.clear_fleet(id);
    }
}

/// The highway neighbour of planet `p` nearest to it.
fn nearest_neighbour(d: &Dominion, p: usize) -> usize {
    *d.links[p].iter().min_by(|a, b| d.planets[**a].pos.distance(d.planets[p].pos).total_cmp(&d.planets[**b].pos.distance(d.planets[p].pos))).unwrap()
}

/// The highway neighbour of planet `p` furthest from it.
fn farthest_neighbour(d: &Dominion, p: usize) -> usize {
    *d.links[p].iter().max_by(|a, b| d.planets[**a].pos.distance(d.planets[p].pos).total_cmp(&d.planets[**b].pos.distance(d.planets[p].pos))).unwrap()
}

/// The map with no production and only these two fleets.
fn duel(a: (Owner, Vec2, f32, u32), b: (Owner, Vec2, f32, u32)) -> (Dominion, u32, u32) {
    let mut d = world();
    d.clear_fleets();
    for p in &mut d.planets {
        p.value = 0;
        p.stock = [0.0; 3];
    }
    // Combat only: supplies never run out, captains command any number.
    d.tuning.ammo_per_shot = 0.0;
    d.tuning.food_per_phase = 0.0;
    d.tuning.command = 1000.0;
    let ia = captained(&mut d, a.0, a.1, a.2, a.3);
    let ib = captained(&mut d, b.0, b.1, b.2, b.3);
    (d, ia, ib)
}

/// A fleet of `n` ships at `pos`: for Blue and Red, `n − 1` escorts and a
/// captain's flagship (Survivor: no effect on the fight).
fn captained(d: &mut Dominion, owner: Owner, pos: Vec2, facing: f32, n: u32) -> u32 {
    captained_with(d, owner, pos, facing, n, Skill::Survivor)
}

fn captained_with(d: &mut Dominion, owner: Owner, pos: Vec2, facing: f32, n: u32, skill: Skill) -> u32 {
    if matches!(owner, Owner::Independent) {
        return d.add_fleet(owner, pos, facing, n, None);
    }
    let id = d.add_fleet(owner, pos, facing, n.max(2) - 1, None);
    d.add_captain(id, skill).unwrap();
    id
}

const BLUE: Owner = Owner::Side(0);
const RED: Owner = Owner::Side(1);
const WEST: f32 = std::f32::consts::PI;

/// Sets what every combat ship of a fleet carries.
fn set_stores(d: &mut Dominion, id: u32, per_ship: Stock) {
    for e in d.fleet(id).unwrap().ship_ids.clone() {
        if let Some(mut s) = d.world.get_mut::<Stores>(e) {
            s.0 = per_ship;
        }
    }
}

/// The ends of the longest highway.
fn long_road(d: &Dominion) -> (Vec2, Vec2) {
    let &(a, b) = d
        .highways
        .edges
        .iter()
        .max_by(|x, y| {
            let l = |e: &(usize, usize)| d.highways.nodes[e.0].distance(d.highways.nodes[e.1]);
            l(x).total_cmp(&l(y))
        })
        .unwrap();
    (d.highways.nodes[a], d.highways.nodes[b])
}

fn ships(d: &Dominion, id: u32) -> u32 {
    d.fleet(id).map_or(0, |f| f.ships)
}

#[test]
fn the_world_starts_with_home_planets_fleets_and_garrisons() {
    let d = world();
    let (planets, fleets, ships, free) = d.tally();
    assert_eq!(planets, [1, 1]);
    // Three start fleets each, plus the home planet's garrison.
    assert_eq!(fleets, [4, 4]);
    for (side, n) in ships.iter().enumerate() {
        let home = d.planets.iter().find(|p| p.owner == Owner::Side(side)).unwrap();
        assert_eq!(home.value, MAX_PLANET_SIZE);
        assert_eq!(home.produces, [AMMO, FOOD, PARTS]);
        // Each start fleet: escorts plus the captain's flagship.
        assert_eq!(*n, 3 * (START_SHIPS + 1) + home.value);
    }
    // Three captains a side, all different skills, each leading a fleet.
    for side in 0..2 {
        let caps: Vec<_> = d.captains.iter().filter(|c| c.side == side).collect();
        assert_eq!(caps.len(), 3);
        assert!(caps[0].skill != caps[1].skill && caps[1].skill != caps[2].skill && caps[0].skill != caps[2].skill);
        for c in caps {
            assert!(d.fleets.iter().any(|f| f.captain == Some(c.id) && f.controllable()));
        }
    }
    assert_eq!(START_SHIPS, 0, "flagships start alone");
    assert_eq!(free, d.planets.len() as u32 - 2, "every planet but the two homes is independent");
    // Every planet starts with as many ships as its size.
    for (i, p) in d.planets.iter().enumerate() {
        let g = d.fleets.iter().find(|f| f.home == Some(i)).expect("garrison");
        assert_eq!((g.owner, g.ships, g.supply), (p.owner, p.value, 0));
    }
    // Start fleets: lone flagships at the home planet, on its highways.
    for f in d.fleets.iter().filter(|f| f.home.is_none()) {
        assert_eq!((f.ships, f.supply), (1, 0));
        assert!(f.captain.is_some());
        let home = d.planets.iter().find(|p| p.owner == f.owner).unwrap();
        assert!(f.pos.distance(home.pos) <= d.capture_radius());
        let s = d.highways.snap(f.pos).unwrap();
        assert!(s.point.distance(f.pos) < 3.0, "{:?} is off the highways", f.pos);
    }
    // Every fleet's ships are ECS entities.
    let total: usize = d.fleets.iter().map(|f| f.ship_px.len()).sum();
    assert_eq!(total as u32, d.fleets.iter().map(|f| f.ships + f.supply).sum::<u32>());
}

#[test]
fn independents_never_take_orders_and_cap_their_garrison() {
    let mut d = world();
    let g = d.fleets.iter().find(|f| matches!(f.owner, Owner::Independent)).unwrap().clone();
    assert!(!d.controllable_id(g.id));
    assert!(!d.order_move(g.id, Vec2::ZERO));
    d.step(60.0);
    assert!(d.fleets.iter().filter(|f| matches!(f.owner, Owner::Independent)).all(|f| {
        let size = d.planets[f.home.unwrap()].value;
        f.ships <= INDEPENDENT_CAP_PER_SIZE * size
    }));
}

#[test]
fn fleets_move_at_the_set_speed_along_a_highway_and_stop_there() {
    let mut d = world();
    d.clear_fleets();
    d.tuning.food_per_phase = 0.0;
    let (from, to) = long_road(&d);
    let a = captained(&mut d, BLUE, from, (to - from).to_angle(), 10);
    assert!(d.order_move(a, to));
    d.step(2.0);
    let gone = d.fleet(a).unwrap().pos.distance(from);
    assert!(gone > 0.6 * d.tuning.speed && gone < 2.0 * d.tuning.speed + 5.0, "{gone}");
    d.step(from.distance(to) / d.tuning.speed + 10.0);
    let f = d.fleet(a).unwrap();
    assert!(f.dest.is_none());
    assert!(f.pos.distance(to) < 6.0, "{:?}", f.pos);
}

#[test]
fn fleets_only_travel_on_highways() {
    let mut d = world();
    d.clear_fleets();
    d.tuning.food_per_phase = 0.0;
    let home = d.planets.iter().position(|p| p.owner == BLUE).unwrap();
    let far = d.planets.iter().position(|p| p.owner == RED).unwrap();
    let at = d.planets[home].pos;
    let a = captained(&mut d, BLUE, at, 0.0, 6);
    // Ordered to empty space: it goes to the nearest point on a highway.
    let goal = d.planets[far].pos + Vec2::new(-30.0, 25.0);
    assert!(d.order_move(a, goal));
    let end = d.highways.snap(goal).unwrap().point;
    assert_eq!(d.fleet(a).unwrap().dest, Some(end));
    // Every waypoint after the first is a highway junction or the end.
    let route = d.fleet(a).unwrap().route.clone();
    for w in &route[..route.len() - 1] {
        assert!(d.highways.nodes.iter().any(|n| n.distance(*w) < 0.01), "{w:?}");
    }
    for _ in 0..200 {
        d.step(0.5);
        let f = d.fleet(a).unwrap();
        let off = d.highways.edges.iter().map(|&(x, y)| closest_on_segment(d.highways.nodes[x], d.highways.nodes[y], f.pos).distance(f.pos)).fold(f32::INFINITY, f32::min);
        assert!(off < 8.0, "{off} px off the highways at {:?}", f.pos);
        if f.dest.is_none() {
            break;
        }
    }
    // Arrived: the ships close up on the anchor.
    d.step(5.0);
    let f = d.fleet(a).unwrap();
    assert!(f.pos.distance(end) < 6.0, "{:?} {:?} {:?} {:?}", f.pos, end, f.dest, f.route);
}

#[test]
fn fleets_out_of_range_dont_fight() {
    let (mut d, a, b) = duel((BLUE, Vec2::new(100.0, 200.0), 0.0, 30), (RED, Vec2::new(400.0, 200.0), WEST, 30));
    d.step(5.0);
    assert_eq!((ships(&d, a), ships(&d, b)), (30, 30));
    assert!(d.shots.is_empty());
}

#[test]
fn fleets_in_range_fight_with_the_battle_systems() {
    let (mut d, a, b) = duel((BLUE, Vec2::new(300.0, 200.0), 0.0, 30), (RED, Vec2::new(325.0, 200.0), WEST, 30));
    d.step(1.0);
    assert!(d.fleet(a).unwrap().engaged, "shots fired");
    d.step(40.0);
    assert!(ships(&d, a) < 30 && ships(&d, b) < 30, "{} {}", ships(&d, a), ships(&d, b));
}

#[test]
fn a_beaten_fleet_routs_and_flees() {
    let (mut d, a, _) = duel((BLUE, Vec2::new(300.0, 200.0), 0.0, 12), (RED, Vec2::new(325.0, 200.0), WEST, 80));
    let mut routed = false;
    for _ in 0..120 {
        d.step(1.0);
        match d.fleet(a) {
            Some(f) if f.morale == Morale::Routed => {
                routed = true;
                assert!(!f.controllable());
                assert!(!d.order_move(a, Vec2::new(500.0, 200.0)));
            }
            Some(_) => {}
            None => break,
        }
    }
    assert!(routed, "the small fleet broke before it was wiped out");
}

#[test]
fn formations_are_set_on_controllable_fleets() {
    let (mut d, a, _) = duel((BLUE, Vec2::new(100.0, 200.0), 0.0, 40), (RED, Vec2::new(600.0, 200.0), WEST, 40));
    assert!(d.set_formation(a, Formation::Wedge));
    assert_eq!(d.fleet(a).unwrap().formation, Formation::Wedge);
    d.set_ships(a, 5);
    assert_eq!(ships(&d, a), 5);
    assert!(d.set_formation(a, Formation::Line), "under 10 ships, but away from home: still commandable");
}

#[test]
fn a_planet_falls_only_after_its_garrison_is_gone_and_it_is_held() {
    let mut d = world();
    let (i, p) = d.planets.iter().enumerate().find(|(_, p)| matches!(p.owner, Owner::Independent)).map(|(i, p)| (i, *p)).unwrap();
    d.planets[i].value = 1;
    // A big Blue fleet next to it, facing it: the garrison fights first.
    d.add_fleet(BLUE, p.pos + Vec2::new(-22.0, 0.0), 0.0, 150, None);
    d.step(1.0);
    assert_eq!(d.planets[i].owner, p.owner, "garrison still there");
    d.step(120.0);
    assert!(d.fleets.iter().all(|f| f.home != Some(i) || f.owner == BLUE), "garrison destroyed");
    assert_eq!(d.planets[i].owner, BLUE);
}

#[test]
fn both_sides_present_stops_the_capture() {
    let mut d = world();
    d.clear_fleets();
    let p = d.planets.iter().position(|p| matches!(p.owner, Owner::Independent)).unwrap();
    for q in &mut d.planets {
        q.value = 0;
    }
    let at = d.planets[p].pos;
    d.add_fleet(BLUE, at + Vec2::new(-10.0, 0.0), 0.0, 10, None);
    d.add_fleet(RED, at + Vec2::new(10.0, 0.0), WEST, 10, None);
    d.step(HOLD_SECS * 0.9);
    assert!(matches!(d.planets[p].owner, Owner::Independent));
    assert!(d.planets[p].hold.is_none());
}

#[test]
fn the_voronoi_cells_are_fixed_whatever_the_planets_and_ships_do() {
    let mut d = world();
    let probes: Vec<Vec2> = (0..400).step_by(23).flat_map(|y| (0..720).step_by(31).map(move |x| Vec2::new(x as f32, y as f32))).collect();
    let before: Vec<Option<usize>> = probes.iter().map(|p| d.cell_at(*p)).collect();
    assert!(before.iter().all(|c| c.is_some_and(|i| i < d.sites.len())));
    // A big fleet and a planet change hands: no cell moves.
    let home = d.planets.iter().position(|p| p.owner == BLUE).unwrap();
    d.add_fleet(RED, d.planets[home].pos + Vec2::new(40.0, 0.0), WEST, 60, None);
    d.planets[home].value = 1;
    let after: Vec<Option<usize>> = probes.iter().map(|p| d.cell_at(*p)).collect();
    assert_eq!(before, after);
}

#[test]
fn deterministic_and_renders() {
    let mut a = world();
    let mut b = world();
    a.step(20.0);
    b.step(20.0);
    assert_eq!(a.fleets, b.fleets);
    // A fixed-size picture, whatever the map size or zoom.
    let mut view = View::fit(&a.cfg, VIEW_W, VIEW_H);
    let bg = render_background(&a, &view, 1);
    let c = render(&a, &bg, &view, &DrawOptions::default());
    // With a selection (its count is drawn above it).
    let sel = DrawOptions { selected: a.fleets[0].ship_ids.clone(), ..Default::default() };
    assert_eq!(render(&a, &bg, &view, &sel).px.len(), c.px.len());
    assert_eq!(render_background(&a, &view, 2).px.len(), bg.px.len());
    assert_eq!((c.w, c.h), (VIEW_W, VIEW_H));
    view.zoom_at(Vec2::new(700.0, 400.0), 4.0, &a.cfg);
    let bg = render_background(&a, &view, 1);
    assert_eq!(render(&a, &bg, &view, &DrawOptions::default()).px.len(), c.px.len());
}

#[test]
fn the_view_zooms_around_the_cursor_and_stays_on_the_map() {
    let c = cfg();
    let mut v = View::fit(&c, VIEW_W, VIEW_H);
    // Fitted: the whole 720×400 world fills the 1440×800 picture.
    assert_eq!(v.zoom, 2.0);
    assert_eq!(v.to_screen(Vec2::ZERO), Vec2::ZERO);
    let p = Vec2::new(1000.0, 300.0);
    let under = v.to_world(p);
    v.zoom_at(p, 3.0, &c);
    assert_eq!(v.zoom, 6.0);
    assert!((v.to_world(p) - under).length() < 1e-3, "the point under the cursor stays put");
    // Can't zoom out past the whole map or pan off it.
    v.zoom_at(p, 0.01, &c);
    assert_eq!(v.zoom, 2.0);
    v.pan(Vec2::new(-5000.0, 0.0), &c);
    assert_eq!(v.center, Vec2::new(360.0, 200.0));
    // Round trip.
    let w = Vec2::new(123.0, 45.0);
    assert!((v.to_world(v.to_screen(w)) - w).length() < 1e-3);
}

#[test]
fn a_moving_fleet_never_rams_an_enemy() {
    let (mut d, _, _) = duel((BLUE, Vec2::ZERO, 0.0, 1), (RED, Vec2::ZERO, 0.0, 1));
    no_independents(&mut d);
    d.clear_fleets();
    // A road of about the length the map had before the homes moved apart.
    let (from, to) = d
        .highways
        .edges
        .iter()
        .map(|&(a, b)| (d.highways.nodes[a], d.highways.nodes[b]))
        .min_by(|x, y| (x.0.distance(x.1) - 300.0).abs().total_cmp(&(y.0.distance(y.1) - 300.0).abs()))
        .unwrap();
    let dir = (to - from).normalize();
    let a = captained(&mut d, BLUE, from, dir.to_angle(), 20);
    let b = captained(&mut d, RED, from + dir * 200.0_f32.min(from.distance(to) * 0.6), WEST + dir.to_angle(), 30);
    assert!(d.order_move(a, to));
    // Run until they meet (a minute at most), checking the gap all the way.
    let stop = d.battle.stop_distance * d.unit();
    for _ in 0..120 {
        d.step(0.5);
        let (fa, fb) = (d.fleet(a).unwrap(), d.fleet(b).unwrap());
        let gap = fa.ship_px.iter().flat_map(|s| fb.ship_px.iter().map(move |t| s.0.distance(t.0))).fold(f32::INFINITY, f32::min);
        assert!(gap > stop * 0.8, "never closer than the stop distance: {gap} vs {stop}");
        if fa.engaged && fb.engaged {
            break;
        }
    }
    let (fa, fb) = (d.fleet(a).unwrap(), d.fleet(b).unwrap());
    assert!(fa.engaged && fb.engaged, "and they fight");
}

#[test]
fn a_fleet_sent_at_a_planet_takes_it() {
    let mut d = world();
    let (i, p) = d.planets.iter().enumerate().find(|(_, p)| matches!(p.owner, Owner::Independent)).map(|(i, p)| (i, *p)).unwrap();
    d.planets[i].value = 1;
    d.tuning.command = 100.0;
    let blue = captained(&mut d, BLUE, p.pos + Vec2::new(-80.0, 0.0), 0.0, 80);
    assert!(d.order_move(blue, p.pos));
    let mut t = 0.0;
    while d.planets[i].owner != BLUE && t < 90.0 {
        d.step(0.5);
        t += 0.5;
    }
    assert_eq!(d.planets[i].owner, BLUE);
    // A fresh conquest is resented for a minute.
    assert!(d.planets[i].occupation > 0.25);
    d.step(OCCUPATION_SECS + 1.0);
    assert_eq!(d.planets[i].occupation, 0.0);
    assert_eq!(d.planets[i].owner, BLUE, "80 ships keep the peace");
}

/// Blue's home planet of size 2 and nothing else on the map.
fn economy() -> (Dominion, usize) {
    let mut d = world();
    d.clear_fleets();
    let home = d.planets.iter().position(|p| p.owner == BLUE).unwrap();
    for (i, p) in d.planets.iter_mut().enumerate() {
        p.value = if i == home { 2 } else { 0 };
    }
    // Content people: nobody ever rebels.
    d.rebellion.threshold = 2.0;
    (d, home)
}

#[test]
fn a_planet_runs_out_of_its_reserve() {
    let (mut d, home) = economy();
    d.tuning.ship_cost = 1e6;
    d.planets[home].produces = [AMMO, FOOD, PARTS];
    d.planets[home].stock = [0.0; 3];
    // Size 2 would make 16 in 10 s at the default rate; only 4 is in the ground.
    d.planets[home].reserve = 4.0;
    d.step(10.0);
    let made: f32 = d.planets[home].stock.iter().sum();
    assert!((made - 4.0).abs() < 0.05, "{made}");
    assert_eq!(d.planets[home].reserve, 0.0);
    d.step(10.0);
    let after: f32 = d.planets[home].stock.iter().sum();
    assert!((after - made).abs() < 1e-3, "an empty planet makes nothing");
}

#[test]
fn planets_make_their_kinds_at_their_tax_share() {
    let (mut d, home) = economy();
    d.tuning.ship_cost = 1e6;
    d.planets[home].produces = [AMMO, FOOD, PARTS];
    d.planets[home].stock = [0.0; 3];
    d.step(10.0);
    // Size 2: one point of ammo, one of food; income 4 × tax 0.2 a second.
    let s = d.planets[home].stock;
    assert!((s[AMMO] - 8.0).abs() < 0.1 && (s[FOOD] - 8.0).abs() < 0.1 && s[PARTS] == 0.0, "{s:?}");
    // Strikes take their share.
    d.planets[home].unrest = 0.5;
    assert!((d.planet_income(BLUE)[AMMO] - 0.4).abs() < 1e-4);
    d.set_tax(home, 2.0);
    assert_eq!(d.planets[home].tax, MAX_TAX);
}

#[test]
fn an_unguarded_overtaxed_planet_revolts() {
    let (mut d, home) = economy();
    d.rebellion = Default::default();
    d.tuning.ship_cost = 1e6;
    // Not a home planet any more (those stay loyal).
    d.planets[home].home_of = None;
    d.set_tax(home, 0.6);
    d.step(60.0);
    let p = d.planets[home];
    assert_eq!(p.owner, Owner::Independent);
    assert_eq!(d.revolts[0], 1);
    // No garrison appears: with ships this expensive it can't build one.
    assert!(!d.fleets.iter().any(|f| f.home == Some(home) && f.owner == Owner::Independent));
}

#[test]
fn a_revolted_planet_builds_its_garrison_from_parts() {
    let (mut d, home) = economy();
    d.rebellion = Default::default();
    d.tuning.income = 0.0;
    d.tuning.ship_cost = 5.0;
    d.planets[home].home_of = None;
    d.planets[home].owner = Owner::Independent;
    d.planets[home].value = 2;
    d.planets[home].produces = [AMMO, FOOD, FOOD];
    d.planets[home].stock = [0.0, 0.0, 20.0];
    // Size 2 builds about 4 ships in 31 s from 20 parts at 5 each. New ships
    // are equipped from the stock at maintenance, so the count can be a little
    // lower; the planet must stop short of a ship it can't pay for.
    d.step(31.0);
    let built: u32 = d.fleets.iter().filter(|f| f.home == Some(home) && f.owner == Owner::Independent).map(|f| f.ships).sum();
    assert!((2..=4).contains(&built), "built {built}");
    assert!(d.planets[home].stock[PARTS] < 5.0, "{:?}", d.planets[home].stock);
}

#[test]
fn a_home_planet_never_rebels_against_its_own_side() {
    let (mut d, home) = economy();
    d.rebellion = Default::default();
    d.tuning.ship_cost = 1e6;
    d.set_tax(home, MAX_TAX);
    d.step(60.0);
    assert_eq!(d.planets[home].owner, BLUE);
    assert!(d.planets[home].loyal());
    assert_eq!(d.revolts[0], 0);
    assert_eq!(d.ships_needed(home), Some(0));
    // Held by the enemy, it is just another planet.
    d.planets[home].owner = RED;
    assert!(!d.planets[home].loyal() && d.planets[home].restless());
}

#[test]
fn the_ships_a_planet_needs_grow_with_tax_and_occupation() {
    let (mut d, home) = economy();
    d.planets[home].home_of = None;
    d.set_tax(home, 0.1);
    assert_eq!(d.ships_needed(home), Some(0));
    d.set_tax(home, 0.2);
    let fair = d.ships_needed(home).unwrap();
    assert!(fair >= 1);
    d.planets[home].occupation = OCCUPATION_PENALTY;
    let occupied = d.ships_needed(home).unwrap_or(u32::MAX);
    assert!(occupied > fair, "{occupied} vs {fair}");
    d.set_tax(home, MAX_TAX);
    assert!(d.ships_needed(home).is_none_or(|n| n >= occupied));
}

#[test]
fn a_garrisoned_planet_at_a_fair_tax_stays_calm() {
    let (mut d, home) = economy();
    d.rebellion = Default::default();
    d.tuning.ship_cost = 1e6;
    let at = d.planets[home].pos;
    d.add_fleet(BLUE, at, 0.0, 10, Some(home));
    d.step(120.0);
    assert_eq!(d.planets[home].owner, BLUE);
    assert!(d.planets[home].unrest < 0.05, "{}", d.planets[home].unrest);
    assert_eq!(d.revolts[0], 0);
}

#[test]
fn hungry_ships_desert_and_shake_the_fleet() {
    let (mut d, _) = economy();
    d.tuning.desert_chance = 1.0;
    let (from, _) = long_road(&d);
    let id = d.add_fleet(BLUE, from + Vec2::new(0.0, 60.0), 0.0, 20, None);
    set_stores(&mut d, id, [10.0, 0.0, 2.0]);
    d.step(MAINTENANCE_SECS + 0.05);
    assert!(ships(&d, id) < 20, "nobody deserted");
    assert!(d.deserted[0] > 0);
    let e = d.fleet(id).map(|f| f.division);
    if let Some(div) = e.and_then(|e| d.world.get::<crate::sim::components::Division>(e)) {
        assert!(div.shock > 0.0);
    }
}

#[test]
fn ships_without_ammo_cannot_fire() {
    let (mut d, a, b) = duel((BLUE, Vec2::new(300.0, 200.0), 0.0, 30), (RED, Vec2::new(325.0, 200.0), WEST, 30));
    d.tuning.ammo_per_shot = 0.1;
    set_stores(&mut d, a, [10.0, 3.0, 2.0]);
    set_stores(&mut d, b, [0.0, 3.0, 2.0]);
    d.step(20.0);
    assert!(!d.shots.is_empty());
    assert!(d.shots.iter().all(|s| s.2 == 0), "Red fired with no ammo");
    assert!(ships(&d, b) < 30);
    assert_eq!(ships(&d, a), 30);
    // Blue spent some.
    let (stores, _) = d.fleet_stores(d.fleet(a).unwrap());
    assert!(stores[AMMO] < 300.0);
}

#[test]
fn parts_repair_ships_and_without_them_damaged_ships_break_up() {
    let (mut d, _) = economy();
    d.tuning.food_per_phase = 0.0;
    let (from, _) = long_road(&d);
    let id = d.add_fleet(BLUE, from + Vec2::new(0.0, 60.0), 0.0, 10, None);
    for mut s in d.world.query::<&mut Ship>().iter_mut(&mut d.world) {
        s.hull = 3.0;
    }
    // 10 ships × 2 parts × 2.5 hull: every ship mended (2 hull points each).
    d.step(MAINTENANCE_SECS + 0.05);
    assert!(d.world.query::<&Ship>().iter(&d.world).all(|s| s.hull == s.max_hull));
    let (stores, _) = d.fleet_stores(d.fleet(id).unwrap());
    assert!((stores[PARTS] - 12.0).abs() < 0.01, "{stores:?}");
    // No parts and badly hurt: they break up.
    set_stores(&mut d, id, [10.0, 3.0, 0.0]);
    for mut s in d.world.query::<&mut Ship>().iter_mut(&mut d.world) {
        s.hull = 0.5;
    }
    d.tuning.wreck_chance = 1.0;
    d.step(3.0 * MAINTENANCE_SECS);
    assert!(ships(&d, id) < 10, "{}", ships(&d, id));
}

#[test]
fn a_fleet_in_need_gets_one_convoy_per_kind_that_joins_and_is_used_up() {
    let (mut d, home) = economy();
    no_independents(&mut d);
    d.tuning.ship_cost = 1e6;
    // Enough for one supply ship of each kind, and no more coming.
    d.tuning.income = 0.0;
    d.planets[home].stock = [10.0; 3];
    let start = d.planets[home].pos;
    let far = farthest_neighbour(&d, home);
    let at = d.planets[home].pos + (d.planets[far].pos - start) * 0.6;
    let id = d.add_fleet(BLUE, at, 0.0, 6, None);
    set_stores(&mut d, id, [1.0, 1.0, 0.0]);
    d.step(MAINTENANCE_SECS + 0.05);
    assert_eq!(d.convoys_sent[0], 3);
    let convoys: Vec<&Fleet> = d.fleets.iter().filter(|f| f.joining == Some(id)).collect();
    assert_eq!(convoys.len(), 3);
    for c in &convoys {
        let (_, cargo) = d.fleet_stores(c);
        assert_eq!(cargo.iter().filter(|v| **v > 0.0).count(), 1, "one kind a ship: {cargo:?}");
    }
    assert!(d.planets[home].stock.iter().sum::<f32>() < 0.01, "all loaded");
    // They travel the highway and join (and may unload at once).
    let mut seen = 0;
    for _ in 0..600 {
        d.step(0.05);
        seen = seen.max(d.fleet(id).unwrap().supply);
        if !d.fleets.iter().any(|f| f.joining == Some(id)) {
            break;
        }
    }
    assert!(seen >= 1, "no convoy ever joined");
    assert!(!d.fleets.iter().any(|f| f.joining == Some(id)), "convoys still under way");
    // Their cargo is used up by the next phase.
    d.step(MAINTENANCE_SECS + 0.05);
    let f = d.fleet(id).unwrap();
    let (stores, _) = d.fleet_stores(f);
    assert!(stores[AMMO] > 10.0 && stores[FOOD] > 6.0 && stores[PARTS] > 9.0, "{stores:?}");
    assert_eq!(f.supply, 0, "the empty supply ships are used up");
}

#[test]
fn a_convoy_goes_through_enemy_cells() {
    let (mut d, home) = economy();
    d.tuning.food_per_phase = 0.0;
    let far = nearest_neighbour(&d, home);
    let (a, b) = (d.planets[home].pos, d.planets[far].pos);
    let target = d.add_fleet(BLUE, b, 0.0, 6, None);
    // A big Red fleet sits beside the road, in its cell. It is 80 px off: the
    // route runs through the map's junctions, and any closer its guns cut the convoy down.
    let mid = a + (b - a) * 0.5;
    let red = d.add_fleet(RED, mid + (b - a).perp().normalize() * 80.0, 0.0, 60, None);
    let convoy = d.add_convoy(BLUE, a, [10.0, 0.0, 0.0], Some(target));
    // Cells don't stop supply: it passes the Red fleet and joins. The route
    // runs through the map's junctions, so it takes a little over 30 s.
    for _ in 0..200 {
        d.step(0.5);
        if d.fleet(convoy).is_none() {
            break;
        }
    }
    assert!(d.fleet(convoy).is_none(), "the convoy never arrived");
    assert_eq!(d.fleet(target).unwrap().supply, 1);
    assert!(d.fleet(red).is_some());
}

#[test]
fn supply_ships_trail_their_fleet_and_can_be_shot() {
    let (mut d, a, b) = duel((BLUE, Vec2::new(300.0, 200.0), 0.0, 10), (RED, Vec2::new(500.0, 200.0), WEST, 30));
    assert!(d.add_supply_ship(a, [5.0; 3]));
    d.step(6.0);
    let f = d.fleet(a).unwrap();
    let k = f.is_supply.iter().position(|s| *s).unwrap();
    let behind = (f.ship_px[k].0 - f.pos).dot(Vec2::from_angle(f.facing));
    assert!(behind < 0.0 && behind > -d.range(), "close behind: {behind}");
    assert!(d.world.get::<Supply>(f.ship_ids[k]).is_some());
    // A lone supply ship next to an enemy fleet gets shot down.
    let lone = d.add_convoy(BLUE, d.fleet(b).unwrap().pos + Vec2::new(-18.0, 0.0), [5.0; 3], None);
    assert_eq!(d.fleet(lone).unwrap().supply, 1);
    d.step(30.0);
    assert!(d.fleet(lone).is_none(), "the supply ship survived");
}

fn ids(d: &Dominion, id: u32) -> Vec<bevy::prelude::Entity> {
    d.fleet(id).unwrap().ship_ids.clone()
}

#[test]
fn one_whole_fleet_selected_just_moves() {
    let (mut d, a, _) = duel((BLUE, Vec2::new(100.0, 100.0), 0.0, 10), (RED, Vec2::new(650.0, 350.0), WEST, 10));
    let to = Vec2::new(200.0, 100.0);
    assert_eq!(d.form_fleet(&ids(&d, a), to), Some(a));
    assert_eq!(d.fleets.len(), 2);
    assert_eq!(d.fleet(a).unwrap().dest, Some(d.highways.snap(to).unwrap().point));
}

#[test]
fn captains_travel_apart_and_never_merge() {
    let mut d = world();
    d.clear_fleets();
    d.tuning.food_per_phase = 0.0;
    let home = d.planets.iter().position(|p| p.owner == BLUE).unwrap();
    let ns = d.links[home].clone();
    let (p1, p2) = (d.planets[ns[0]].pos, d.planets[ns[1]].pos);
    let a = captained(&mut d, BLUE, p1, 0.0, 12);
    let b = captained(&mut d, BLUE, p2, 0.0, 5);
    let mut sel = ids(&d, a);
    sel.extend(ids(&d, b));
    let to = d.planets[home].pos;
    assert_eq!(d.form_fleet(&sel, to), Some(a), "the strongest leads");
    d.step(60.0);
    let (fa, fb) = (d.fleet(a).unwrap(), d.fleet(b).unwrap());
    assert_eq!((fa.ships, fb.ships), (12, 5));
    assert!(fa.pos.distance(to) < 30.0 && fb.pos.distance(to) < 30.0);
}

#[test]
fn ships_without_a_captain_move_or_join_a_captain_nearby() {
    let (mut d, home) = economy();
    d.tuning.food_per_phase = 0.0;
    d.tuning.ship_cost = 1e6;
    let at = d.planets[home].pos;
    let garrison = d.add_fleet(BLUE, at, 0.0, 6, Some(home));
    assert!(d.controllable_id(garrison));
    // Alone, it moves on its own.
    let to = d.planets[nearest_neighbour(&d, home)].pos;
    assert_eq!(d.form_fleet(&ids(&d, garrison), to), Some(garrison));
    assert!(d.fleet(garrison).unwrap().dest.is_some());
    // With a captain nearby, the captain takes them along.
    let cap = captained(&mut d, BLUE, at + Vec2::new(15.0, 0.0), 0.0, 3);
    let mut sel = ids(&d, garrison);
    sel.extend(ids(&d, cap));
    assert_eq!(d.form_fleet(&sel, to), Some(cap));
    assert!(d.fleet(garrison).is_none());
    assert_eq!(ships(&d, cap), 9);
}

#[test]
fn part_of_a_fleet_without_its_flagship_splits_off_and_goes_alone() {
    let (mut d, a, _) = duel((BLUE, Vec2::new(100.0, 100.0), 0.0, 10), (RED, Vec2::new(650.0, 350.0), WEST, 10));
    let flag = d.captain(d.fleet(a).unwrap().captain.unwrap()).unwrap().flagship.unwrap();
    let part: Vec<_> = ids(&d, a).into_iter().filter(|e| *e != flag).take(4).collect();
    let new = d.form_fleet(&part, Vec2::new(100.0, 300.0)).unwrap();
    assert_ne!(new, a);
    let nf = d.fleet(new).unwrap();
    assert_eq!((ships(&d, a), nf.ships), (6, 4));
    assert!(nf.captain.is_none() && nf.dest.is_some(), "it goes on its own");
    // The flagship with part of its fleet: that part goes, the rest stays.
    let mut go: Vec<_> = ids(&d, a).into_iter().filter(|e| *e != flag).take(2).collect();
    go.push(flag);
    assert_eq!(d.form_fleet(&go, Vec2::new(300.0, 100.0)), Some(a));
    assert_eq!(ships(&d, a), 3);
    assert!(d.fleet(a).unwrap().dest.is_some());
}

#[test]
fn a_mixed_selection_only_moves_one_owner_and_never_independents() {
    let (mut d, a, b) = duel((BLUE, Vec2::new(100.0, 100.0), 0.0, 10), (RED, Vec2::new(650.0, 350.0), WEST, 10));
    let mut sel = ids(&d, a);
    sel.extend(ids(&d, b));
    assert_eq!(d.form_fleet(&sel, Vec2::new(300.0, 200.0)), Some(a));
    assert_eq!((ships(&d, a), ships(&d, b)), (10, 10));
    assert!(d.fleet(b).unwrap().dest.is_none());
    let ind = d.add_fleet(Owner::Independent, Vec2::new(400.0, 100.0), 0.0, 3, None);
    assert_eq!(d.form_fleet(&ids(&d, ind), Vec2::ZERO), None);
}

#[test]
fn a_flagship_counts_as_several_ships() {
    let (mut d, home) = economy();
    d.tuning.food_per_phase = 0.0;
    let at = d.planets[home].pos;
    let id = captained(&mut d, BLUE, at, 0.0, 5);
    let f = d.fleet(id).unwrap().clone();
    assert_eq!(f.ships, 5);
    assert_eq!(f.strength(&d.tuning), 4.0 + d.tuning.flagship_ships);
    assert_eq!(d.police_ships(home), 4 + d.tuning.flagship_ships as u32);
    // Its stores share and its hull are the flagship's weight.
    let flag = d.captain(f.captain.unwrap()).unwrap().flagship.unwrap();
    d.step(MAINTENANCE_SECS + 0.05);
    let s = d.world.get::<Stores>(flag).unwrap().0;
    let other = d.world.get::<Stores>(*ids(&d, id).iter().find(|e| **e != flag && d.world.get::<Stores>(**e).is_some()).unwrap()).unwrap().0;
    assert!((s[AMMO] - other[AMMO] * d.tuning.flagship_ships).abs() < 0.01, "{s:?} {other:?}");
    assert_eq!(d.world.get::<Ship>(flag).unwrap().max_hull, d.battle.hull * d.tuning.flagship_ships);
}

#[test]
fn over_capacity_shakes_and_slows_a_fleet() {
    let (mut d, _) = economy();
    d.tuning.food_per_phase = 0.0;
    let (from, _) = long_road(&d);
    let id = captained(&mut d, BLUE, from + Vec2::new(0.0, 60.0), 0.0, 21);
    let e = d.fleet(id).unwrap().division;
    d.step(MAINTENANCE_SECS + 0.05);
    let div = d.world.get::<crate::sim::components::Division>(e).unwrap();
    // 20 escorts for 10: 100% over.
    assert!((div.pace - 0.5).abs() < 1e-4, "{}", div.pace);
    assert!(div.shock > 0.0);
    // A Commander handles 15 without slowing as much.
    let c = captained_with(&mut d, BLUE, from + Vec2::new(0.0, 120.0), 0.0, 16, Skill::Commander);
    assert_eq!(d.capacity(d.fleet(c).unwrap()), 15.0);
}

#[test]
fn a_lost_flagship_kills_its_captain_or_sends_them_home() {
    for death in [1.0, 0.0] {
        let (mut d, home) = economy();
        d.tuning.food_per_phase = 0.0;
        d.tuning.captain_death = death;
        d.tuning.captain_return = 5.0;
        let (from, _) = long_road(&d);
        let id = captained_with(&mut d, BLUE, from + Vec2::new(0.0, 60.0), 0.0, 6, Skill::Gunner);
        let cid = d.fleet(id).unwrap().captain.unwrap();
        let flag = d.captain(cid).unwrap().flagship.unwrap();
        let e = d.fleet(id).unwrap().division;
        crate::sim::despawn_ships(&mut d.world, e, &[flag]);
        d.step(0.1);
        let f = d.fleet(id).unwrap();
        assert!(f.captain.is_none(), "the fleet lost its captain");
        let c = d.captain(cid).unwrap().clone();
        if death == 1.0 {
            assert!(!c.alive);
            d.step(10.0);
            assert!(d.captain(cid).unwrap().flagship.is_none());
        } else {
            assert!(c.alive && c.flagship.is_none());
            d.step(6.0);
            let back = d.fleets.iter().find(|f| f.captain == Some(cid)).expect("a new flagship");
            assert!(back.pos.distance(d.planets[home].pos) < 30.0);
        }
    }
}

#[test]
fn skills_change_the_rules() {
    let (mut d, home) = economy();
    d.tuning.food_per_phase = 0.0;
    let at = d.planets[home].pos;
    d.planets[home].home_of = None;
    // Governor: ships count double as cops.
    let plain = d.cops_for(home);
    let g = captained_with(&mut d, BLUE, at, 0.0, 4, Skill::Governor);
    let gov = d.cops_for(home);
    d.clear_fleet(g);
    let p = captained_with(&mut d, BLUE, at, 0.0, 4, Skill::Survivor);
    let normal = d.cops_for(home);
    assert!(gov > normal && normal > plain, "{plain} {normal} {gov}");
    d.clear_fleet(p);
    // Navigator: faster.
    let (from, _) = long_road(&d);
    let n = captained_with(&mut d, BLUE, from + Vec2::new(0.0, 60.0), 0.0, 4, Skill::Navigator);
    d.step(MAINTENANCE_SECS + 0.05);
    let e = d.fleet(n).unwrap().division;
    assert_eq!(d.world.get::<crate::sim::components::Division>(e).unwrap().pace, 1.25);
}

#[test]
fn a_sharpshooter_spends_half_the_ammo() {
    // Each shot spends from the shooter's own stores: a Sharpshooter's half.
    let mut per_shot = Vec::new();
    for skill in [Skill::Survivor, Skill::Sharpshooter] {
        let (mut d, a, _b) = duel((BLUE, Vec2::new(300.0, 200.0), 0.0, 10), (RED, Vec2::new(325.0, 200.0), WEST, 30));
        d.tuning.ammo_per_shot = 0.1;
        let cid = d.fleet(a).unwrap().captain.unwrap();
        d.captains.iter_mut().find(|c| c.id == cid).unwrap().skill = skill;
        set_stores(&mut d, a, [10.0, 3.0, 2.0]);
        let shooter = d.fleet(a).unwrap().ship_ids[0];
        let before = d.world.get::<Stores>(shooter).unwrap().0[AMMO];
        d.spend_ammo(shooter);
        let after = d.world.get::<Stores>(shooter).unwrap().0[AMMO];
        per_shot.push(before - after);
    }
    assert!((per_shot[0] - 0.1).abs() < 1e-4, "{per_shot:?}");
    assert!((per_shot[1] - 0.05).abs() < 1e-4, "{per_shot:?}");
}

#[test]
fn a_conqueror_takes_planets_twice_as_fast() {
    let mut d = world();
    let (i, p) = d.planets.iter().enumerate().find(|(_, p)| matches!(p.owner, Owner::Independent)).map(|(i, p)| (i, *p)).unwrap();
    d.fleets.retain(|f| f.home != Some(i));
    d.clear_fleets();
    d.tuning.food_per_phase = 0.0;
    captained_with(&mut d, BLUE, p.pos, 0.0, 5, Skill::Conqueror);
    d.step(HOLD_SECS * 0.5 + 0.2);
    assert_eq!(d.planets[i].owner, BLUE);
    assert!((d.planets[i].occupation - OCCUPATION_PENALTY * 0.5).abs() < 0.02);
}

#[test]
fn a_box_takes_ships_of_one_side_only() {
    let (d, a, b) = duel((BLUE, Vec2::new(300.0, 200.0), 0.0, 10), (RED, Vec2::new(340.0, 200.0), WEST, 20));
    let all = d.ships_in_box(Vec2::new(0.0, 0.0), Vec2::new(720.0, 400.0));
    assert_eq!(all, ids(&d, b));
    let left = d.ships_in_box(Vec2::new(0.0, 0.0), Vec2::new(320.0, 400.0));
    assert_eq!(left, ids(&d, a));
}

// prototype02: motherships.

fn carrier_world() -> Dominion {
    Dominion::with_mode(&cfg(), 12, 3, Tuning::default(), Mode::Motherships)
}

fn blue_mother(d: &Dominion) -> super::mothership::Mothership {
    d.motherships.iter().find(|m| m.owner == BLUE).unwrap().clone()
}

#[test]
fn motherships_start_one_a_side_at_home() {
    let d = carrier_world();
    assert_eq!(d.motherships.len(), 2);
    assert!(d.captains.is_empty());
    for m in &d.motherships {
        let f = d.fleet(m.fleet).unwrap();
        let home = d.planets.iter().find(|p| p.owner == m.owner).unwrap();
        assert!(f.pos.distance(home.pos) < 5.0);
        assert_eq!((f.ships, f.armed()), (0, false));
        assert!(m.carried > 0 && m.morale == 1.0);
        assert_eq!(m.people.population(), d.tuning.start_population as usize);
    }
}

#[test]
fn a_mothership_builds_ships_aboard_from_parts() {
    let mut d = carrier_world();
    no_independents(&mut d);
    let i = d.motherships.iter().position(|m| m.owner == BLUE).unwrap();
    d.motherships[i].stores[PARTS] = 50.0;
    let before = d.motherships[i].carried;
    d.tuning.mothership_build_secs = 5.0;
    d.step(3.0 * MAINTENANCE_SECS + 0.1);
    assert!(d.motherships[i].carried > before);
}

#[test]
fn a_mothership_launches_at_a_threat_and_docks_when_it_is_gone() {
    let mut d = carrier_world();
    d.tuning.food_per_phase = 0.0;
    let m = blue_mother(&d);
    let at = d.fleet(m.fleet).unwrap().pos;
    let red = d.add_fleet(RED, at + Vec2::new(70.0, 0.0), WEST, 4, None);
    d.step(4.0);
    let m2 = blue_mother(&d);
    let wing = m2.wing.and_then(|w| d.fleet(w)).expect("a wing");
    assert!(wing.ships > 0 && m2.carried < m.carried);
    assert!(!wing.controllable());
    // The threat gone, the wing comes home and docks.
    d.clear_fleet(red);
    d.step(25.0);
    let m3 = blue_mother(&d);
    assert!(m3.wing.and_then(|w| d.fleet(w)).is_none_or(|f| f.ships == 0), "the wing docked");
    assert!(m3.carried + 1 >= m.carried, "{} of {}", m3.carried, m.carried);
}

#[test]
fn shortages_and_crowding_cost_morale_and_low_morale_breeds_rebels() {
    let mut d = carrier_world();
    let i = d.motherships.iter().position(|m| m.owner == BLUE).unwrap();
    // Empty stores (and a home planet with none to give), too many ships to crew.
    d.motherships[i].stores = [0.0; 3];
    d.motherships[i].carried = 60;
    let home = d.planets.iter().position(|p| p.owner == BLUE).unwrap();
    d.planets[home].stock = [0.0; 3];
    d.planets[home].produces = [AMMO; 3];
    d.planets[home].value = 0;
    d.step(MAINTENANCE_SECS + 0.1);
    let m = &d.motherships[i];
    assert!(m.morale < 1.0, "{}", m.morale);
    assert!(m.crowding(d.tuning.crew_per_ship) > 0.0);
    // Legitimacy is morale: at low morale people rebel.
    d.motherships[i].morale = 0.3;
    d.motherships[i].carried = 0;
    // (Before the unrest builds up enough for the rebels to escape.)
    d.step(2.0);
    assert!(d.motherships[i].people.active_share() > 0.1);
}

/// Mothership `i` with no food: its own stores empty, and its home planet
/// has none to give (and makes nothing). Its ships aboard stay (they are
/// its cops).
fn starve(d: &mut Dominion, i: usize) {
    d.motherships[i].stores[FOOD] = 0.0;
    let home = d.planets.iter().position(|p| p.owner == d.motherships[i].owner).unwrap();
    d.planets[home].stock = [0.0; 3];
    d.planets[home].produces = [AMMO; 3];
    d.planets[home].value = 0;
}

#[test]
fn starving_costs_morale_and_people_but_a_fed_mothership_stays_calm() {
    let mut fed = carrier_world();
    let mut starved = carrier_world();
    let i = fed.motherships.iter().position(|m| m.owner == BLUE).unwrap();
    starve(&mut starved, i);
    for _ in 0..40 {
        fed.step(0.5);
        starved.step(0.5);
    }
    let (f, s) = (&fed.motherships[i], &starved.motherships[i]);
    assert_eq!(f.hardship, 0.0);
    assert!(s.hardship >= 0.5, "hardship {}", s.hardship);
    assert!(s.morale < f.morale, "{} vs {}", s.morale, f.morale);
    assert!(s.people.population() < f.people.population());
    assert!(s.starved > 0 && f.starved == 0, "{} starved", s.starved);
}

#[test]
fn restocked_food_lifts_morale_back_up() {
    let mut d = carrier_world();
    let i = d.motherships.iter().position(|m| m.owner == BLUE).unwrap();
    starve(&mut d, i);
    d.step(2.0 * MAINTENANCE_SECS + 0.1);
    let low = d.motherships[i].morale;
    assert!(d.motherships[i].hardship > 0.5 && low < 0.9, "hardship {}, morale {low}", d.motherships[i].hardship);
    d.motherships[i].stores[FOOD] = d.tuning.mothership_cap[FOOD];
    d.step(3.0 * MAINTENANCE_SECS + 0.1);
    let m = &d.motherships[i];
    assert_eq!(m.hardship, 0.0);
    assert!(m.morale > low, "{} then {}", low, m.morale);
}

#[test]
fn past_the_revolt_share_the_rebels_leave_in_escape_pods() {
    let mut d = carrier_world();
    let i = d.motherships.iter().position(|m| m.owner == BLUE).unwrap();
    let before = d.motherships[i].people.population();
    starve(&mut d, i);
    // No cops aboard (the wing is out): nothing holds the hungry in check.
    d.motherships[i].carried = 0;
    let mut pods = false;
    for _ in 0..40 {
        d.step(0.5);
        pods |= !d.pods.is_empty();
    }
    let m = &d.motherships[i];
    assert!(m.escaped > 0, "unrest {}", m.unrest);
    assert!(m.people.population() < before);
    assert!(pods, "escape pods on the map");
    // It stays Blue's and takes orders.
    assert_eq!(m.owner, BLUE);
    assert!(d.fleet(m.fleet).unwrap().controllable());
}

#[test]
fn ships_out_fighting_still_keep_order_aboard() {
    let mut d = carrier_world();
    d.tuning.food_per_phase = 0.0;
    let m = blue_mother(&d);
    let at = d.fleet(m.fleet).unwrap().pos;
    d.add_fleet(RED, at + Vec2::new(70.0, 0.0), WEST, 30, None);
    // Long enough to launch everything.
    d.step(20.0);
    let m = blue_mother(&d);
    let out = m.wing.and_then(|w| d.fleet(w)).map_or(0, |f| f.ships);
    assert!(out >= 5 && m.carried <= 1, "{out} out, {} aboard", m.carried);
    assert!(m.cops >= (out as f32 * d.tuning.cops_per_ship / 3.0) as usize, "the wing still counts as cops");
}

#[test]
fn ships_near_a_mothership_board_it() {
    let mut d = carrier_world();
    let m = blue_mother(&d);
    let at = d.fleet(m.fleet).unwrap().pos;
    let g = d.add_fleet(BLUE, at + Vec2::new(12.0, 0.0), 0.0, 5, None);
    let mut sel = ids(&d, g);
    sel.push(m.ship);
    let to = d.planets[d.links[d.planets.iter().position(|p| p.owner == BLUE).unwrap()].iter().copied().min_by(|a, b| d.planets[*a].pos.distance(d.planets[0].pos).total_cmp(&d.planets[*b].pos.distance(d.planets[0].pos))).unwrap()].pos;
    d.form_fleet(&sel, to);
    assert!(d.fleet(g).is_none());
    assert_eq!(blue_mother(&d).carried, m.carried + 5);
    assert!(d.fleet(m.fleet).unwrap().dest.is_some(), "and the mothership sets off");
}

#[test]
fn the_mothership_view_renders() {
    let d = carrier_world();
    let m = blue_mother(&d);
    let view = View::fit(&d.cfg, VIEW_W, VIEW_H);
    let bg = render_background(&d, &view, 1);
    let opts = DrawOptions { selected: vec![m.ship], ..Default::default() };
    let c = render(&d, &bg, &view, &opts);
    assert_eq!((c.w, c.h), (VIEW_W, VIEW_H));
    assert!(status(&d, &[m.ship], None).contains("mothership"));
}

#[test]
fn hunger_and_battle_losses_are_logged_and_shown_as_pieces() {
    use super::mothership::PodKind;
    let mut d = carrier_world();
    let i = d.motherships.iter().position(|m| m.owner == BLUE).unwrap();
    starve(&mut d, i);
    d.step(MAINTENANCE_SECS + 0.1);
    assert!(d.pods.iter().any(|p| p.kind == PodKind::Hunger), "dark pods for the hungry");
    assert!(d.motherships[i].log.iter().any(|l| l.ends_with("lost to hunger")), "{:?}", d.motherships[i].log);
    // The hull takes a hit in a fight: pieces fall, and the log says so.
    let ship = d.motherships[i].ship;
    if let Some(mut s) = d.world.get_mut::<Ship>(ship) {
        s.hull = 50.0;
    }
    d.step(MAINTENANCE_SECS + 0.1);
    assert!(d.pods.iter().any(|p| p.kind == PodKind::Wreck), "hull pieces on the map");
    assert!(d.motherships[i].log[0].ends_with("lost in battle"), "{:?}", d.motherships[i].log);
}

#[test]
fn an_independent_garrison_belongs_to_its_own_planet_only() {
    let mut d = world();
    let ind: Vec<usize> = (0..d.planets.len()).filter(|i| d.planets[*i].owner == Owner::Independent).collect();
    let (a, b) = (ind[0], ind[1]);
    let id = d.add_fleet(Owner::Independent, d.planets[a].pos, 0.0, 10, Some(a));
    let f = d.fleet(id).unwrap().clone();
    assert!(d.belongs_to_planet(&f, a));
    assert!(!d.belongs_to_planet(&f, b), "another independent planet's garrison is not its cops");
}

#[test]
fn each_layer_draws_on_its_own() {
    let d = world();
    let view = View::fit(&d.cfg, VIEW_W, VIEW_H);
    let bg = render_background(&d, &view, 1);
    let off = DrawOptions { borders: false, planets: false, fleets: false, ..Default::default() };
    let none = render(&d, &bg, &view, &off);
    assert!(none.px == bg.px, "no layers: just the background");
    let planets = render(&d, &bg, &view, &DrawOptions { planets: true, ..off.clone() });
    let fleets = render(&d, &bg, &view, &DrawOptions { fleets: true, ..off.clone() });
    let map = render(&d, &bg, &view, &DrawOptions { borders: true, ..off.clone() });
    assert!(planets.px != bg.px && fleets.px != bg.px && map.px != bg.px);
    assert!(planets.px != fleets.px);
}

#[test]
fn the_home_planets_are_at_opposite_ends_of_the_map() {
    for seed in 1..=8 {
        let cfg = VoronoiConfig { seed, ..cfg() };
        let d = Dominion::with_mode(&cfg, 20, 3, Tuning::default(), Mode::Captains);
        let blue = d.planets.iter().find(|p| p.owner == BLUE).unwrap().pos;
        let red = d.planets.iter().find(|p| p.owner == RED).unwrap().pos;
        assert!(blue.x < red.x && red.x - blue.x > 0.6 * cfg.w as f32, "seed {seed}: blue {blue:?}, red {red:?}");
    }
}


#[test]
fn planets_are_never_next_to_each_other() {
    for seed in 1..=8 {
        let cfg = VoronoiConfig { seed, ..cfg() };
        let d = Dominion::with_mode(&cfg, 30, 3, Tuning::default(), Mode::Captains);
        assert!(d.planets.len() >= 2, "seed {seed}: {} planets", d.planets.len());
        for p in &d.planets {
            for &m in &d.highways.neighbors[p.node] {
                assert!(!d.planets.iter().any(|q| q.node == m), "seed {seed}: planets next to each other");
            }
        }
    }
}

#[test]
fn planet_spots_skip_the_vertices_next_to_a_planet() {
    use super::highways::Highways;
    // A 5 × 5 grid of vertices.
    let nodes: Vec<Vec2> = (0..25).map(|i| Vec2::new((i % 5) as f32 * 10.0, (i / 5) as f32 * 10.0)).collect();
    let mut edges = Vec::new();
    for i in 0..25 {
        if i % 5 < 4 { edges.push((i, i + 1)); }
        if i / 5 < 4 { edges.push((i, i + 5)); }
    }
    let h = Highways::from_graph(nodes.clone(), &edges);
    let order: Vec<usize> = (0..25).collect();
    let spots = planet_spots(&nodes, &h, &order, 25);
    assert!(spots.len() >= 2);
    for (a, b) in spots.iter().enumerate().flat_map(|(a, x)| spots.iter().skip(a + 1).map(move |y| (*x, *y))) {
        assert!(!h.neighbors[a].contains(&b), "{a} and {b} are next to each other");
    }
    // On a 5 × 5 grid with no two picks next to each other, at most 13 fit.
    assert!(spots.len() <= 13, "{spots:?}");
}


mod escort_tests {
    use super::super::escort::{Escort, GHOST_SECS, PULSE_RANGE};
    use super::*;

    fn start() -> (Dominion, Escort) {
        let mut d = Dominion::with_mode(&cfg(), 20, 0, Tuning::default(), Mode::Motherships);
        let es = Escort::start(&mut d).expect("the player starts beside its home planet");
        (d, es)
    }

    /// Runs the search circle until it stops, a second at most.
    fn pulse_out(d: &Dominion, es: &mut Escort) {
        for _ in 0..100 {
            if es.pulse.is_none() {
                break;
            }
            es.pulse_tick(d, 0.1);
        }
    }

    #[test]
    fn the_player_starts_with_a_flagship_and_three_ships() {
        let (d, es) = start();
        assert_eq!(es.ships.len(), 3);
        assert!(es.followers.is_empty());
        let flag = d.fleet(es.flagship).unwrap();
        assert_eq!(flag.ships, 1);
        assert!(flag.captain.is_some(), "the flagship has a captain");
        assert!(es.ships.iter().all(|id| d.fleet(*id).unwrap().ships == 1));
    }

    #[test]
    fn key_one_attaches_the_nearest_ship_the_circle_reaches() {
        let (d, mut es) = start();
        es.start_pulse();
        assert!(es.pulse.is_some());
        pulse_out(&d, &mut es);
        assert_eq!(es.followers.len(), 1, "one ship joins");
        assert!(es.pulse.is_none(), "the circle stops at the ship");
        assert!(es.ships.contains(&es.followers[0]));
    }

    #[test]
    fn the_circle_stops_at_its_range_when_no_ship_is_reached() {
        let (mut d, mut es) = start();
        // The only free ship is out of the circle's reach.
        let flag = d.fleet(es.flagship).unwrap().pos;
        let far = d.add_fleet(Owner::Side(0), flag + Vec2::new(PULSE_RANGE * 3.0, 0.0), 0.0, 1, None);
        es.ships = vec![far];
        es.start_pulse();
        pulse_out(&d, &mut es);
        assert!(es.followers.is_empty());
        assert!(es.pulse.is_none(), "the circle stops at its range");
    }

    #[test]
    fn key_two_drops_the_most_damaged_follower() {
        let (mut d, mut es) = start();
        for _ in 0..2 {
            es.start_pulse();
            pulse_out(&d, &mut es);
        }
        assert_eq!(es.followers.len(), 2);
        let hurt = es.followers[1];
        let ship = d.fleet(hurt).unwrap().ship_ids[0];
        d.world.get_mut::<crate::sim::components::Ship>(ship).unwrap().hull = 0.1;
        es.drop_most_damaged(&d);
        assert_eq!(es.followers.len(), 1);
        assert!(!es.followers.contains(&hurt), "the damaged ship stopped following");
    }

    #[test]
    fn key_three_changes_the_formation_shape() {
        let (_d, mut es) = start();
        let before = es.formation;
        es.cycle_formation();
        assert_ne!(es.formation, before);
    }

    #[test]
    fn followers_settle_in_tight_slots_ahead_of_the_flagship() {
        let (mut d, mut es) = start();
        for _ in 0..3 {
            es.start_pulse();
            pulse_out(&d, &mut es);
        }
        assert_eq!(es.followers.len(), 3);
        // Hold still and let the formation settle.
        for _ in 0..300 {
            es.steer(&mut d, 0.1);
            es.follow(&mut d, 0.1);
            d.step(0.1);
        }
        let fwd = Vec2::from_angle(es.heading);
        let flag = d.fleet(es.flagship).unwrap().pos;
        for id in &es.followers {
            let p = d.fleet(*id).unwrap().pos;
            let rel = p - flag;
            assert!(rel.dot(fwd) > 0.0, "a follower is behind the flagship: {rel:?}");
            assert!(rel.length() < 4.0 * 20.0, "a follower is {} px away", rel.length());
        }
    }

    #[test]
    fn a_formation_change_shows_placeholders_for_a_while() {
        let (d, mut es) = start();
        es.start_pulse();
        pulse_out(&d, &mut es);
        es.start_pulse();
        pulse_out(&d, &mut es);
        es.cycle_formation();
        assert_eq!(es.ghosts.len(), es.followers.len(), "one placeholder a follower");
        assert!(es.ghost_secs > 0.0);
        es.age(GHOST_SECS + 0.1);
        assert_eq!(es.ghost_secs, 0.0, "the placeholders go away");
    }

    #[test]
    fn followers_keep_up_with_a_moving_flagship() {
        let (mut d, mut es) = start();
        es.start_pulse();
        pulse_out(&d, &mut es);
        es.throttle = 1.0;
        for _ in 0..200 {
            es.steer(&mut d, 0.1);
            es.follow(&mut d, 0.1);
            d.step(0.1);
        }
        let flag = d.fleet(es.flagship).unwrap().pos;
        let follower = d.fleet(es.followers[0]).unwrap().pos;
        assert!(flag.distance(follower) < 150.0, "{} px behind", flag.distance(follower));
    }

    #[test]
    fn w_moves_the_flagship_along_its_heading_not_up_the_map() {
        let (mut d, mut es) = start();
        es.start_pulse();
        pulse_out(&d, &mut es);
        // Face east (+x), then drive forward: the flagship goes east and not up (-y).
        es.heading = 0.0;
        es.throttle = 1.0;
        let before = d.fleet(es.flagship).unwrap().pos;
        for _ in 0..100 {
            es.steer(&mut d, 0.1);
            d.step(0.1);
        }
        let after = d.fleet(es.flagship).unwrap().pos;
        let (dx, dy) = (after.x - before.x, after.y - before.y);
        assert!(dx > 0.0 && dx > dy.abs() * 4.0, "moved ({dx}, {dy}) with the heading east");
    }

    #[test]
    fn a_and_d_turn_the_heading_and_s_drives_back() {
        let (mut d, mut es) = start();
        es.start_pulse();
        pulse_out(&d, &mut es);
        let h0 = es.heading;
        es.turn = 1.0;
        es.steer(&mut d, 0.5);
        assert!((es.heading - (h0 + 1.0)).abs() < 1e-5, "turning right adds TURN_RATE a second");
        es.turn = 0.0;
        es.heading = 0.0;
        es.throttle = -1.0;
        let before = d.fleet(es.flagship).unwrap().pos;
        for _ in 0..100 {
            es.steer(&mut d, 0.1);
            d.step(0.1);
        }
        assert!(d.fleet(es.flagship).unwrap().pos.x < before.x, "backing up while facing east goes west");
    }
}

