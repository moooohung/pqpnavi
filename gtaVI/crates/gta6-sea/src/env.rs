//! Water clarity, weather keys and the placed life of the sea.
use crate::{pct, world::World};
use anyhow::{Result, anyhow};
use sixng_core::export::{Workspace, model_names_base};
use sixng_core::water::{self, FOG_WEIGHTS, Layer};
use sixng_core::{popzones, scenarios, timecycle};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Extinction per metre (r, g, b) of the water at 16 m, over the shared grid.
pub struct Clarity {
    im: water::Image,
    scatter: water::Image,
    bounds: [f32; 4],
}

impl Clarity {
    pub fn load(ws: &Workspace) -> Result<Clarity> {
        let common = ws.resolve("common")?;
        let docs = water::xml_docs(&common.path, &ws.load_index(&common)?.entries);
        let grids = water::grids(&docs);
        let grid = |c: &str| {
            grids.iter().find(|(_, g)| g.client.eq_ignore_ascii_case(c)).cloned().ok_or_else(|| anyhow!("no grid {c}"))
        };
        let ((s1, g1), (s2, g2)) = (grid("waterfogatlas")?, grid("waterfogatlas2")?);
        let tx = ws.resolve("textures")?;
        let dicts = water::find_dicts(
            &tx.path,
            &ws.load_index(&tx)?.entries,
            &[&g1.suffix, &g2.suffix, &g1.fallback, &g2.fallback],
        );
        let mut a = Layer::build("fog_scattering", &s1, &g1, &tx.path, &dicts, 32, false)?;
        let mut b = Layer::build("fog_extinction", &s2, &g2, &tx.path, &dicts, 32, false)?;
        Layer::place(&mut [&mut a, &mut b], FOG_WEIGHTS);
        Ok(Clarity { scatter: a.mosaic().0, im: b.mosaic().0, bounds: g2.world_box() })
    }

    fn sample(&self, im: &water::Image, x: f32, y: f32) -> Option<[f32; 3]> {
        let c = ((x - self.bounds[0]) / (self.bounds[2] - self.bounds[0]) * im.w as f32) as i64;
        let r = ((self.bounds[3] - y) / (self.bounds[3] - self.bounds[1]) * im.h as f32) as i64;
        (c >= 0 && r >= 0 && c < im.w as i64 && r < im.h as i64)
            .then(|| [0, 1, 2].map(|k| im.at(c as usize, r as usize, k)))
    }

    pub fn extinction(&self, x: f32, y: f32) -> Option<[f32; 3]> {
        self.sample(&self.im, x, y)
    }

    pub fn scattering(&self, x: f32, y: f32) -> Option<[f32; 3]> {
        self.sample(&self.scatter, x, y)
    }
}

pub fn look(ws: &Workspace, w: &World, out: &Path) -> Result<()> {
    let common = ws.resolve("common")?;
    let ix = ws.load_index(&common)?;
    let entries: Vec<_> = ix.entries.iter().collect();
    let tc = timecycle::decode(&common.path, &entries)?;
    std::fs::write(out.join("tc_water.json"), serde_json::to_vec(&water::timecycle_keys(&tc))?)?;
    let under: Vec<_> = tc
        .modifiers
        .iter()
        .filter(|m| m["name"].as_str().is_some_and(|n| n.to_ascii_lowercase().contains("water")))
        .collect();
    std::fs::write(out.join("tc_under.json"), serde_json::to_vec(&under)?)?;
    std::fs::write(
        out.join("tc_time.json"),
        serde_json::to_vec(
            &serde_json::json!({"time": tc.time, "weather": tc.weather, "cycles": tc.cycles.iter().map(|c| &c["name"]).collect::<Vec<_>>()}),
        )?,
    )?;
    let settings: Vec<_> = water::settings_json(&water::xml_docs(&common.path, &ix.entries))
        .into_iter()
        .map(|(n, _, v)| (n, v))
        .filter(|(n, _)| n != "ShoreWavePlacementData")
        .collect();
    std::fs::write(out.join("ocean.json"), serde_json::to_vec(&settings)?)?;
    let cl = Clarity::load(ws)?;
    let sea: Vec<usize> = (0..w.z.len()).step_by(7).filter(|&i| w.is_sea(i) && w.is_tiled(i)).collect();
    let sight = |e: [f32; 3]| [0, 1, 2].map(|k| 3.912 / e[k].max(1e-5));
    let show = |label: String, set: Vec<usize>| {
        let mut v: [Vec<f32>; 3] = Default::default();
        let mut albedo = Vec::new();
        for i in set {
            let p = w.fine_pos(i);
            if let (Some(e), Some(s)) = (cl.extinction(p[0], p[1]), cl.scattering(p[0], p[1])) {
                let m = sight(e);
                (0..3).for_each(|k| v[k].push(m[k]));
                albedo.push(s[1] / e[1].max(1e-6));
            }
        }
        let n = v[0].len();
        println!(
            "{label:>16} n {n:7}  sight m (2 % contrast) red {:.0?} green {:.0?} blue {:.0?}  scatter/extinct green {:.2?}",
            pct(&mut v[0], &[0.1, 0.5, 0.9]),
            pct(&mut v[1], &[0.1, 0.5, 0.9]),
            pct(&mut v[2], &[0.1, 0.5, 0.9]),
            pct(&mut albedo, &[0.5])
        );
    };
    for e in [0.0f32, 2.0, 5.0, 10.0, 20.0, 40.0, 60.0, 100.0, 1000.0].windows(2) {
        show(
            format!("depth {}-{}", e[0], e[1]),
            sea.iter().copied().filter(|&i| -w.z[i] >= e[0] && -w.z[i] < e[1]).collect(),
        );
    }
    for e in [0.0f32, 50.0, 200.0, 500.0, 1000.0, 2000.0, 9000.0].windows(2) {
        show(
            format!("shore {}-{}", e[0], e[1]),
            sea.iter().copied().filter(|&i| w.shore_at(i) >= e[0] && w.shore_at(i) < e[1]).collect(),
        );
    }
    Ok(())
}

pub fn life(ws: &Workspace, w: &World, out: &Path) -> Result<()> {
    let lv = ws.resolve("levels")?;
    let ix = ws.load_index(&lv)?;
    let entries: Vec<_> = ix.entries.iter().collect();
    let pz = popzones::scan_archive(&lv, &entries);
    std::fs::write(out.join("pop_schedules.json"), serde_json::to_vec(&pz.pop_schedules)?)?;
    std::fs::write(out.join("pop_zones.json"), serde_json::to_vec(&pz.zone_modelsets)?)?;
    std::fs::write(out.join("pop_groups.json"), serde_json::to_vec(&pz.scenario_manifests)?)?;
    let names: HashMap<u32, String> = model_names_base(ws).into_iter().map(|(h, n)| (h, n.0)).collect();
    let ds = scenarios::scan_archive(&lv, &entries, &names);
    let mut by: BTreeMap<(String, String), Vec<[f32; 3]>> = BTreeMap::new();
    let mut lines = String::new();
    for p in &ds.points {
        let q = p.position;
        if q[2] < -0.7 && w.fine_at(q[0], q[1]).is_some_and(|i| w.is_sea(i)) {
            let set = p.model_set.clone().unwrap_or_default();
            by.entry((p.scenario_type.clone(), set.clone())).or_default().push(q);
            lines += &format!(
                "{}\t{}\t{:.1}\t{:.1}\t{:.1}\t{}\t{}\t{}\n",
                p.scenario_type,
                set,
                q[0],
                q[1],
                q[2],
                p.cluster_id.as_deref().unwrap_or(""),
                p.flag_names.join(","),
                p.tod_overrides
                    .iter()
                    .map(|t| format!("{}-{}", t.time_start, t.time_end))
                    .collect::<Vec<_>>()
                    .join(",")
            );
        }
    }
    std::fs::write(out.join("life_points.tsv"), lines)?;
    println!("scenario points {} in all, {} under the sea", ds.points.len(), by.values().map(Vec::len).sum::<usize>());
    let mut rows: Vec<_> = by.into_iter().collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.1.len()));
    for ((t, s), v) in rows.iter().take(80) {
        let mut d: Vec<f32> = v.iter().map(|p| -p[2]).collect();
        println!("{:5} {t} | {s} | depth {:.0?} | e.g. {:.0?}", v.len(), pct(&mut d, &[0.1, 0.5, 0.9]), v[0]);
    }
    Ok(())
}
