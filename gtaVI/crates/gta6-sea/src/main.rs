//! Measures how an open-world sea floor is laid out: numbers only, no geometry, texture or terrain leaves memory.
mod chart;
mod env;
mod placed;
mod study;
mod world;

use anyhow::{Result, bail};
use sixng_core::export::{Workspace, no_progress};
use world::{COARSE, FINE, World, components};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "chart") {
        return chart::draw(std::path::Path::new(&args[1]), std::path::Path::new(&args[2]));
    }
    let game = std::env::var("GTA6_DIR").unwrap_or_else(|_| r"G:\Games\GTA.6.Recomp-InsaneRamZes".into());
    let work = std::env::var("GTA6_WORK")?;
    let ws = Workspace::new(game, work);
    match args.first().map(String::as_str) {
        Some("index") => {
            for a in &args[1..] {
                let info = ws.resolve(a)?;
                let ix = ws.ensure_index(&info, false, true, no_progress())?;
                println!(
                    "{a}: {} entries, {} named",
                    ix.entries.len(),
                    ix.entries.iter().filter(|e| e.name.is_some()).count()
                );
            }
        }
        Some("depth") => depth(&World::load(&ws)?),
        Some("collect") => placed::collect(&ws, &World::load(&ws)?, std::path::Path::new(&args[1]))?,
        Some("list") => placed::list(&World::load(&ws)?, std::path::Path::new(&args[1]))?,
        Some("look") => env::look(&ws, &World::load(&ws)?, std::path::Path::new(&args[1]))?,
        Some("life") => env::life(&ws, &World::load(&ws)?, std::path::Path::new(&args[1]))?,
        Some("density") => study::density(&World::load(&ws)?, std::path::Path::new(&args[1]))?,
        Some("sites") => {
            study::sites(&World::load(&ws)?, std::path::Path::new(&args[1]), std::path::Path::new(&args[2]))?
        }
        _ => bail!(
            "index <archive>… | depth | collect <tmp> | list <tmp> | look <tmp> | life <tmp> | density <tmp> | sites <tmp> <tsv> | chart <tmp> <out>"
        ),
    }
    Ok(())
}

fn pct(v: &mut [f32], p: &[f32]) -> Vec<f32> {
    v.sort_unstable_by(f32::total_cmp);
    p.iter().map(|q| if v.is_empty() { f32::NAN } else { v[((v.len() - 1) as f32 * q) as usize] }).collect()
}

fn depth(w: &World) {
    let cell_km2 = FINE * FINE / 1e6;
    let sea: Vec<usize> = (0..w.z.len()).filter(|&i| w.is_sea(i)).collect();
    let tiled: Vec<usize> = sea.iter().copied().filter(|&i| w.is_tiled(i)).collect();
    println!("sea km2: grid {:.1}, on 1 m tiles {:.1}", sea.len() as f32 * cell_km2, tiled.len() as f32 * cell_km2);
    println!(
        "land km2 {:.1}; tiles {}",
        w.land.iter().filter(|&&l| l).count() as f32 * COARSE * COARSE / 1e6,
        w.tiled.iter().filter(|&&t| t).count()
    );
    for (name, set) in [("all", &sea), ("tiled", &tiled)] {
        println!("\n[{name}] depth band: km2, share, slope p50/p90 (8 m run), shore distance p10/p50/p90");
        let edges =
            [0.0, 2.0, 5.0, 10.0, 15.0, 20.0, 30.0, 40.0, 50.0, 60.0, 80.0, 100.0, 120.0, 150.0, 200.0, 300.0, 1000.0];
        for e in edges.windows(2) {
            let c: Vec<usize> = set.iter().copied().filter(|&i| (-w.z[i]) >= e[0] && (-w.z[i]) < e[1]).collect();
            if c.is_empty() {
                continue;
            }
            let mut s: Vec<f32> = c.iter().filter_map(|&i| w.slope(i, 1)).collect();
            let mut d: Vec<f32> = c.iter().map(|&i| w.shore_at(i)).collect();
            println!(
                "{:>4}-{:<4} {:8.2} {:5.1}%  slope {:.1?}  shore {:.0?}",
                e[0],
                e[1],
                c.len() as f32 * cell_km2,
                100.0 * c.len() as f32 / set.len() as f32,
                pct(&mut s, &[0.5, 0.9]),
                pct(&mut d, &[0.1, 0.5, 0.9])
            );
        }
    }
    println!("\nshore distance band: km2, depth p10/p25/p50/p75/p90/max (tiled)");
    let edges = [
        0.0, 10.0, 25.0, 50.0, 100.0, 200.0, 300.0, 500.0, 750.0, 1000.0, 1500.0, 2000.0, 3000.0, 4000.0, 6000.0,
        9000.0,
    ];
    for e in edges.windows(2) {
        let mut v: Vec<f32> =
            tiled.iter().filter(|&&i| w.shore_at(i) >= e[0] && w.shore_at(i) < e[1]).map(|&i| -w.z[i]).collect();
        if !v.is_empty() {
            println!(
                "{:>5}-{:<5} {:7.2} {:.1?}",
                e[0],
                e[1],
                v.len() as f32 * cell_km2,
                pct(&mut v, &[0.1, 0.25, 0.5, 0.75, 0.9, 1.0])
            );
        }
    }
    let (cw, ch) = w.coarse();
    for (name, step) in [("8 m run", 1usize), ("32 m run", 4)] {
        println!(
            "\nslope classes over {name}: share; patch count >= 0.1 ha, patch ha p50/p90/max, area-weighted median ha"
        );
        for (label, lo, hi) in [
            ("flat <2", 0.0, 2.0),
            ("gentle 2-6", 2.0, 6.0),
            ("slope 6-15", 6.0, 15.0),
            ("steep 15-30", 15.0, 30.0),
            ("drop >30", 30.0, 91.0),
        ] {
            let mut m = vec![false; cw * ch];
            let mut n = 0usize;
            for &i in &tiled {
                if w.slope(i, step).is_some_and(|s| s >= lo && s < hi) {
                    n += 1;
                    if i % 2 == 0 && (i / w.w) % 2 == 0 {
                        m[(i / w.w / 2) * cw + i % w.w / 2] = true;
                    }
                }
            }
            let mut ha: Vec<f32> = components(&m, cw, ch)
                .iter()
                .map(|c| c.len() as f32 * COARSE * COARSE / 1e4)
                .filter(|&a| a >= 0.1)
                .collect();
            let q = pct(&mut ha, &[0.5, 0.9, 1.0]);
            let total: f32 = ha.iter().sum();
            let mut run = 0.0;
            let half = ha
                .iter()
                .copied()
                .find(|a| {
                    run += a;
                    run >= total / 2.0
                })
                .unwrap_or(0.0);
            println!(
                "{label:>12} {:5.1}%  n {:5}  {:.2?}  half the area in patches over {half:.1}",
                100.0 * n as f32 / tiled.len() as f32,
                ha.len(),
                q
            );
        }
    }
    println!("\nbasins below each depth (>= 1 ha): count, km2, largest with centre and deepest point");
    for lim in [30.0f32, 50.0, 60.0, 80.0, 100.0, 120.0, 150.0] {
        let m: Vec<bool> = (0..cw * ch)
            .map(|i| {
                let f = (i / cw) * 2 * w.w + (i % cw) * 2;
                w.sea[i] && w.is_tiled(f) && -w.z[f] > lim
            })
            .collect();
        let mut c: Vec<_> = components(&m, cw, ch).into_iter().filter(|c| c.len() >= 157).collect();
        c.sort_by_key(|c| std::cmp::Reverse(c.len()));
        let km = |n: usize| n as f32 * COARSE * COARSE / 1e6;
        print!("> {lim:>3} m: {:3} basins, {:.2} km2;", c.len(), km(c.iter().map(Vec::len).sum()));
        for b in c.iter().take(5) {
            let f = |i: u32| (i as usize / cw) * 2 * w.w + (i as usize % cw) * 2;
            let deep = b.iter().copied().min_by(|&a, &b| w.z[f(a)].total_cmp(&w.z[f(b)])).unwrap();
            let p = w.fine_pos(f(deep));
            print!(
                " [{:.2} km2, {:.0} m at ({:.0},{:.0}), {:.0} m off shore]",
                km(b.len()),
                -w.z[f(deep)],
                p[0],
                p[1],
                w.shore_at(f(deep))
            );
        }
        println!();
    }
}
