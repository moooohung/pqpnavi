//! Density, repetition, clusters and the surroundings of points of interest.
use crate::placed::{Item, Model, Source, read};
use crate::{pct, world::World};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const CLASSES: [&str; 8] = ["coral", "rock", "plant", "shellfish", "drift", "litter", "built", "wreck"];
const PLANT: usize = 2;
const SHELL: usize = 3;
const DRIFT: usize = 4;
pub const ZONES: [&str; 6] =
    ["shore <=100 m", "reef", "shallow <=10 m", "mid 10-30 m", "slope 30-100 m", "deep >100 m"];
const CELL: f32 = 16.0;

/// Index into [`CLASSES`], or None for ground pieces, distant copies and helpers that a diver does not see as an object.
pub fn class(m: &Model, s: Source) -> Option<usize> {
    let n = m.name.as_str();
    let has = |w: &[&str]| w.iter().any(|k| n.contains(k));
    let b = n.as_bytes();
    let ground_tile = b.len() > 8
        && matches!(b[0], b'n' | b's')
        && b[1].is_ascii_digit()
        && b[3] == b'_'
        && matches!(b[4], b'e' | b'w');
    if ground_tile
        || has(&[
            "terrain",
            "_lod",
            "slod",
            "imposter",
            "proxy",
            "_water_",
            "shadow",
            "decal",
            "_dcl",
            "vfx",
            "blocker",
            "regiontint",
            "prop_box_",
            "prop_cylinder",
            "batchlod",
            "batch_lod",
        ])
    {
        return None;
    }
    Some(match () {
        _ if has(&[
            "wreck",
            "sunken",
            "bermuda",
            "kraken",
            "trollycar",
            "coralfarm",
            "researchfacility",
            "research_facility",
            "underwhotel",
            "underwaterhotel",
            "seacreature",
            "sea_creature",
            "underwater_statues",
            "lost",
            "tireinocean",
            "ww2plane",
            "exploded_boat",
            "creatureruins",
        ]) =>
        {
            7
        }
        _ if n.starts_with("veg_coral") => 0,
        _ if n.contains("rock") => 1,
        _ if n.starts_with("veg_ocean_") && !has(&["algae", "seaweed", "kelp"]) => SHELL,
        _ if has(&[
            "bouy",
            "trash",
            "garbage",
            "debris_litter",
            "rubbish",
            "_rub_",
            "scrap",
            "barrel",
            "crate",
            "bottle",
            "tarp",
            "anchor",
            "pallet",
        ]) =>
        {
            5
        }
        _ if n.starts_with("veg_debris") || n.starts_with("veg_grass_litter") => DRIFT,
        _ if n.starts_with("veg_") || s == Source::Plant => PLANT,
        _ => 6,
    })
}

/// Things with a body of their own: not plants, shellfish or drift.
fn is_solid(c: Option<usize>) -> bool {
    c.is_some_and(|c| ![PLANT, SHELL, DRIFT].contains(&c))
}
pub struct Grid<'a> {
    items: &'a [Item],
    at: HashMap<(i32, i32), Vec<u32>>,
    size: f32,
}

impl<'a> Grid<'a> {
    pub fn new(items: &'a [Item], keep: impl Fn(usize) -> bool, size: f32) -> Self {
        let mut at: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (k, i) in items.iter().enumerate().filter(|(k, _)| keep(*k)) {
            at.entry(((i.p[0] / size).floor() as i32, (i.p[1] / size).floor() as i32)).or_default().push(k as u32);
        }
        Grid { items, at, size }
    }

    /// Items within `r` metres in plan, with their distance.
    pub fn near(&self, x: f32, y: f32, r: f32) -> Vec<(u32, f32)> {
        let c = |v: f32| (v / self.size).floor() as i32;
        let mut out = Vec::new();
        for cy in c(y - r)..=c(y + r) {
            for cx in c(x - r)..=c(x + r) {
                for &k in self.at.get(&(cx, cy)).into_iter().flatten() {
                    let p = self.items[k as usize].p;
                    let d = (p[0] - x).hypot(p[1] - y);
                    if d <= r {
                        out.push((k, d));
                    }
                }
            }
        }
        out
    }

    pub fn nearest(&self, x: f32, y: f32, max: f32) -> f32 {
        let mut r = self.size;
        while r < max {
            if let Some(d) = self.near(x, y, r).into_iter().map(|v| v.1).min_by(f32::total_cmp) {
                return d;
            }
            r *= 2.0;
        }
        max
    }
}

/// Repeatable sampling without a dependency.
pub struct Rng(pub u64);
impl Rng {
    pub fn pick(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

pub struct Study {
    pub items: Vec<Item>,
    pub class: Vec<Option<u8>>,
    /// Zone per 16 m cell (4 x 4 fine cells), 255 outside the measured sea.
    pub zone: Vec<u8>,
    pub zw: usize,
}

impl Study {
    pub fn load(w: &World, dir: &Path) -> Result<Study> {
        let (items, models) = read(dir)?;
        let by_model: HashMap<(u32, u8), Option<u8>> = models
            .iter()
            .flat_map(|(a, m)| {
                [Source::Entity, Source::Batch, Source::Plant].map(|s| ((*a, s as u8), class(m, s).map(|c| c as u8)))
            })
            .collect();
        let class: Vec<Option<u8>> = items.iter().map(|i| by_model[&(i.arch, i.source as u8)]).collect();
        let (zw, zh) = (w.w / 4, w.h / 4);
        let mut corals = vec![0u16; zw * zh];
        for (i, c) in items.iter().zip(&class) {
            if *c == Some(0)
                && let Some(f) = w.fine_at(i.p[0], i.p[1])
            {
                corals[f / w.w / 4 * zw + f % w.w / 4] += 1;
            }
        }
        let zone = (0..zw * zh)
            .map(|c| {
                let f = (c / zw * 4 + 2) * w.w + c % zw * 4 + 2;
                let d = -w.z[f];
                if !(w.is_sea(f) && w.is_tiled(f)) {
                    return 255;
                }
                match () {
                    _ if corals[c] >= 5 => 1,
                    _ if d > 100.0 => 5,
                    _ if d > 30.0 => 4,
                    _ if w.shore_at(f) <= 100.0 => 0,
                    _ if d > 10.0 => 3,
                    _ => 2,
                }
            })
            .collect();
        Ok(Study { items, class, zone, zw })
    }

    pub fn class_of(&self, k: usize) -> Option<usize> {
        self.class[k].map(usize::from)
    }

    pub fn zone_at(&self, w: &World, x: f32, y: f32) -> Option<usize> {
        let f = w.fine_at(x, y)?;
        let z = self.zone[f / w.w / 4 * self.zw + f % w.w / 4];
        (z != 255).then_some(z as usize)
    }

    fn cell_pos(&self, w: &World, c: usize) -> [f32; 2] {
        w.fine_pos((c / self.zw * 4 + 2) * w.w + c % self.zw * 4 + 2)
    }
}

pub fn density(w: &World, dir: &Path) -> Result<()> {
    let s = Study::load(w, dir)?;
    let ha = CELL * CELL / 1e4;
    let zones: Vec<Option<u8>> = s.items.iter().map(|i| s.zone_at(w, i.p[0], i.p[1]).map(|z| z as u8)).collect();
    println!(
        "zone            area ha | per ha: {} | solids/ha | empty 16 m cells (no solid) | models used",
        CLASSES.join(" ")
    );
    let solid = |k: usize| is_solid(s.class_of(k));
    let mut filled: HashSet<usize> = HashSet::new();
    for (k, i) in s.items.iter().enumerate().filter(|(k, _)| solid(*k)) {
        let _ = k;
        let f = w.fine_at(i.p[0], i.p[1]).unwrap();
        filled.insert(f / w.w / 4 * s.zw + f % w.w / 4);
    }
    for (z, name) in ZONES.iter().enumerate() {
        let cells: Vec<usize> = (0..s.zone.len()).filter(|&c| s.zone[c] == z as u8).collect();
        let area = cells.len() as f32 * ha;
        let mut n = [0usize; 8];
        let mut used: [HashSet<u32>; 8] = Default::default();
        for (k, i) in s.items.iter().enumerate() {
            if let (Some(c), true) = (s.class_of(k), zones[k] == Some(z as u8)) {
                n[c] += 1;
                used[c].insert(i.arch);
            }
        }
        let empty = cells.iter().filter(|c| !filled.contains(c)).count() as f32 / cells.len().max(1) as f32;
        let solids: usize = n.iter().enumerate().filter(|(c, _)| is_solid(Some(*c))).map(|(_, v)| v).sum();
        println!(
            "{name:<15} {area:7.0} | {} | {:.1} | {:.0} % | {:?}",
            n.iter().map(|v| format!("{:.2}", *v as f32 / area)).collect::<Vec<_>>().join(" "),
            solids as f32 / area,
            empty * 100.0,
            used.iter().map(HashSet::len).collect::<Vec<_>>()
        );
    }
    let all = Grid::new(&s.items, solid, 32.0);
    let plants = Grid::new(&s.items, |k| s.class_of(k) == Some(PLANT), 32.0);
    let mut by_model: HashMap<u32, Vec<Item>> = HashMap::new();
    s.items
        .iter()
        .enumerate()
        .filter(|(k, _)| solid(*k))
        .for_each(|(_, i)| by_model.entry(i.arch).or_default().push(*i));
    let grids: HashMap<u32, Grid> = by_model.iter().map(|(a, v)| (*a, Grid::new(v, |_| true, 32.0))).collect();
    println!(
        "\nwithin 30 m of a random floor point (400 a zone): solids p10/p50/p90, models, most copies of one; nearest solid m p50/p90/max; plants p50; nearest twin of an object p10/p50/p90"
    );
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for (z, name) in ZONES.iter().enumerate() {
        let cells: Vec<usize> = (0..s.zone.len()).filter(|&c| s.zone[c] == z as u8).collect();
        let own: Vec<usize> = (0..s.items.len()).filter(|&k| zones[k] == Some(z as u8) && solid(k)).collect();
        if cells.is_empty() || own.is_empty() {
            continue;
        }
        let (mut a, mut b, mut c, mut d, mut e, mut t) = (vec![], vec![], vec![], vec![], vec![], vec![]);
        for _ in 0..400 {
            let p = s.cell_pos(w, cells[rng.pick(cells.len())]);
            let v = all.near(p[0], p[1], 30.0);
            let mut m: HashMap<u32, usize> = HashMap::new();
            v.iter().for_each(|x| *m.entry(s.items[x.0 as usize].arch).or_default() += 1);
            a.push(v.len() as f32);
            b.push(m.len() as f32);
            c.push(m.values().copied().max().unwrap_or(0) as f32);
            d.push(all.nearest(p[0], p[1], 1024.0));
            e.push(plants.near(p[0], p[1], 30.0).len() as f32);
            let i = &s.items[own[rng.pick(own.len())]];
            let twin = grids[&i.arch]
                .near(i.p[0], i.p[1], 512.0)
                .into_iter()
                .map(|v| v.1)
                .filter(|d| *d > 0.01)
                .min_by(f32::total_cmp);
            t.push(twin.unwrap_or(512.0));
        }
        let q = [0.1, 0.5, 0.9];
        println!(
            "{name:<15} {:.0?} {:.0?} {:.0?} | {:.1?} | {:.0?} | {:.1?}",
            pct(&mut a, &q),
            pct(&mut b, &q),
            pct(&mut c, &q),
            pct(&mut d, &[0.5, 0.9, 1.0]),
            pct(&mut e, &[0.5]),
            pct(&mut t, &q)
        );
    }
    println!(
        "\nclusters of solids linked at 3 m: singles %, size p50/p90/max, plan radius p50/p90, gap to the next cluster of 5+ p50/p90"
    );
    for (z, name) in ZONES.iter().enumerate() {
        let own: Vec<usize> = (0..s.items.len()).filter(|&k| zones[k] == Some(z as u8) && solid(k)).collect();
        let mut seen: HashSet<u32> = HashSet::new();
        let set: HashSet<usize> = own.iter().copied().collect();
        let (mut size, mut rad, mut mid) = (vec![], vec![], vec![]);
        for &k in &own {
            if !seen.insert(k as u32) {
                continue;
            }
            let mut c = vec![k as u32];
            let mut n = 0;
            while n < c.len() {
                let p = s.items[c[n] as usize].p;
                n += 1;
                for (j, _) in all.near(p[0], p[1], 3.0) {
                    if set.contains(&(j as usize)) && seen.insert(j) {
                        c.push(j);
                    }
                }
            }
            let m = [0, 1].map(|a| c.iter().map(|&j| s.items[j as usize].p[a]).sum::<f32>() / c.len() as f32);
            size.push(c.len() as f32);
            rad.push(
                c.iter()
                    .map(|&j| (s.items[j as usize].p[0] - m[0]).hypot(s.items[j as usize].p[1] - m[1]))
                    .fold(0.0, f32::max),
            );
            if c.len() >= 5 {
                mid.push(Item { arch: 0, p: [m[0], m[1], 0.0], scale: 1.0, source: Source::Entity });
            }
        }
        let single = size.iter().filter(|v| **v == 1.0).count() as f32 / size.len().max(1) as f32;
        let g = Grid::new(&mid, |_| true, 32.0);
        let mut gap: Vec<f32> = mid
            .iter()
            .map(|m| {
                g.near(m.p[0], m.p[1], 1024.0)
                    .into_iter()
                    .map(|v| v.1)
                    .filter(|d| *d > 0.0)
                    .min_by(f32::total_cmp)
                    .unwrap_or(1024.0)
            })
            .take(4000)
            .collect();
        println!(
            "{name:<15} n {} singles {:.0} % size {:.0?} radius {:.1?} gap {:.1?}",
            size.len(),
            single * 100.0,
            pct(&mut size, &[0.5, 0.9, 1.0]),
            pct(&mut rad, &[0.5, 0.9]),
            pct(&mut gap, &[0.5, 0.9])
        );
    }
    println!("\nmost used models per class: share of the class held by the top 1, 5, 20");
    for (c, name) in CLASSES.iter().enumerate() {
        let mut n: HashMap<u32, usize> = HashMap::new();
        s.items
            .iter()
            .zip(&s.class)
            .filter(|(_, k)| **k == Some(c as u8))
            .for_each(|(i, _)| *n.entry(i.arch).or_default() += 1);
        let mut v: Vec<usize> = n.values().copied().collect();
        v.sort_unstable_by_key(|x| std::cmp::Reverse(*x));
        let t: usize = v.iter().sum();
        let top = |k: usize| 100.0 * v.iter().take(k).sum::<usize>() as f32 / t.max(1) as f32;
        println!(
            "{name:<10} {t:8} items, {:4} models, top 1/5/20: {:.0}/{:.0}/{:.0} %",
            v.len(),
            top(1),
            top(5),
            top(20)
        );
    }
    Ok(())
}

/// `sites` rows: name, x, y. Floor depth, spacing and what lies in rings around each.
pub fn sites(w: &World, dir: &Path, sites: &Path) -> Result<()> {
    let s = Study::load(w, dir)?;
    let grid = Grid::new(&s.items, |k| s.class[k].is_some(), 32.0);
    let rows: Vec<(String, f32, f32)> = std::fs::read_to_string(sites)?
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            Some((c.first()?.to_string(), c.get(1)?.parse().ok()?, c.get(2)?.parse().ok()?))
        })
        .collect();
    println!(
        "site | floor depth m | shore m | next site m | per ha of solids (non-plant) in rings 0-25 / 25-50 / 50-100 / 100-200 m | litter+structure same rings | shallowest floor within 100 m"
    );
    for (n, x, y) in &rows {
        let Some(f) = w.fine_at(*x, *y) else { continue };
        let next = rows
            .iter()
            .filter(|r| r.0 != *n)
            .map(|r| ((r.1 - x).hypot(r.2 - y), &r.0))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let v = grid.near(*x, *y, 200.0);
        let ring = |f: &dyn Fn(usize) -> bool| {
            [(0.0, 25.0), (25.0, 50.0), (50.0, 100.0), (100.0, 200.0f32)].map(|(a, b): (f32, f32)| {
                v.iter().filter(|(k, d)| *d >= a && *d < b && f(s.class_of(*k as usize).unwrap())).count() as f32
                    / (std::f32::consts::PI * (b * b - a * a) / 1e4)
            })
        };
        let mut floor = Vec::new();
        for dy in -25..=25i32 {
            for dx in -25..=25i32 {
                if let Some(g) = w.fine_at(x + dx as f32 * 4.0, y + dy as f32 * 4.0) {
                    floor.push(-w.z[g]);
                }
            }
        }
        let fl = pct(&mut floor, &[0.05, 0.5, 0.95]);
        println!(
            "{n} | {:.1} | {:.0} | {:.0} {} | {:.0?} | {:.0?} | {:.0?}",
            -w.z[f],
            w.shore_at(f),
            next.map_or(0.0, |v| v.0),
            next.map_or("", |v| v.1),
            ring(&|c| is_solid(Some(c))),
            ring(&|c| (5..=7).contains(&c)),
            fl
        );
    }
    Ok(())
}
