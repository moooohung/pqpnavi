//! What stands on the sea floor: positions and model identity only.
use crate::world::World;
use anyhow::Result;
use rayon::prelude::*;
use sixng_core::batches::{GRASS_BATCH, PROP_BATCH, grass_batches, prop_batches};
use sixng_core::export::{Workspace, model_names_base};
use sixng_core::meta7a::{ENTITY, MAPDATA, Meta};
use sixng_core::resource::Resource;
use sixng_core::scan::Entry;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Mutex;

const ARCHETYPES: [u32; 2] = [0x82d6_fc83, 0x76b0_c56c];
const LOD_LEVEL: u32 = 0x6c8f_1715;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum Source {
    Entity = 0,
    Batch = 1,
    Plant = 2,
}

#[derive(Clone, Copy)]
pub struct Item {
    pub arch: u32,
    pub p: [f32; 3],
    pub scale: f32,
    pub source: Source,
}

#[derive(Clone, Default)]
pub struct Model {
    pub name: String,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
}

/// The system page. Single-stream entries read only their own bytes; the library reads 4 MB for each.
fn load_sys(path: &Path, e: &Entry) -> Option<Resource> {
    if let [[off, packed, size]] = e.streams[..] {
        let mut f = std::fs::File::open(path).ok()?;
        f.seek(SeekFrom::Start(off)).ok()?;
        let mut sys = Vec::with_capacity(size as usize);
        let whole = flate2::read::ZlibDecoder::new(f.take(packed)).read_to_end(&mut sys);
        if whole.is_ok() && sys.len() as u64 == size {
            return Some(Resource { sys, gfx: Vec::new(), gfx_base: 0 });
        }
    }
    Resource::load_sys(path, e).ok()
}

fn below(w: &World, p: [f32; 3]) -> bool {
    p[2] < -0.7 && w.fine_at(p[0], p[1]).is_some_and(|i| w.is_sea(i) && p[2] > w.z[i] - 12.0)
}

pub fn collect(ws: &Workspace, w: &World, out: &Path) -> Result<()> {
    let lv = ws.resolve("levels")?;
    let names = model_names_base(ws);
    let metas: Vec<_> = ws.load_index(&lv)?.entries.into_iter().filter(|e| e.sub == "7a").collect();
    println!("{} map resources, {} model names", metas.len(), names.len());
    let items = Mutex::new(Vec::<Item>::new());
    let boxes = Mutex::new(HashMap::<u32, ([f32; 3], [f32; 3])>::new());
    let seen = Mutex::new([0usize; 4]);
    metas.par_iter().for_each(|e| {
        let Some(r) = load_sys(&lv.path, e) else { return };
        let Some(m) = Meta::parse(&r) else { return };
        let v3 = |r: &Resource, o: usize| [r.f32(o), r.f32(o + 4), r.f32(o + 8)];
        let mut b: Vec<(u32, ([f32; 3], [f32; 3]))> = Vec::new();
        for h in ARCHETYPES {
            b.extend(m.objects(h).into_iter().map(|o| (r.u32(o + 0x74), (v3(&r, o + 0x40), v3(&r, o + 0x4C)))));
        }
        if !b.is_empty() {
            boxes.lock().unwrap().extend(b);
        }
        if m.objects(MAPDATA).is_empty() {
            return;
        }
        let mut got = Vec::new();
        let ents = m.objects(ENTITY);
        let mut n = [ents.len(), 0, 0, 0];
        for o in ents {
            let p = v3(&r, o + 0x38);
            if below(w, p) {
                let level = m.scalars_by_hash(ENTITY, o, &[]).get(&LOD_LEVEL).and_then(|v| v.as_i64());
                if matches!(level, None | Some(0 | 5)) {
                    got.push(Item { arch: r.u32(o + 0x44), p, scale: r.f32(o + 0x54), source: Source::Entity });
                } else {
                    n[3] += 1;
                }
            }
        }
        if !(m.objects(PROP_BATCH).is_empty() && m.objects(GRASS_BATCH).is_empty())
            && let Ok(r) = Resource::load_meta(&lv.path, e)
            && let Some(m) = Meta::parse(&r)
        {
            for b in prop_batches(&r, &m) {
                n[1] += b.instances.len();
                got.extend(b.instances.iter().filter(|i| below(w, i.p)).map(|i| Item {
                    arch: b.archetype,
                    p: i.p,
                    scale: i.s[0],
                    source: Source::Batch,
                }));
            }
            for b in grass_batches(&r, &m) {
                n[2] += b.instances.len();
                got.extend(b.instances.iter().filter(|i| below(w, i.p)).map(|i| Item {
                    arch: b.archetype,
                    p: i.p,
                    scale: f32::from(i.scale) / 255.0,
                    source: Source::Plant,
                }));
            }
        }
        items.lock().unwrap().append(&mut got);
        let mut s = seen.lock().unwrap();
        (0..4).for_each(|k| s[k] += n[k]);
    });
    let mut items = items.into_inner().unwrap();
    let seen = seen.into_inner().unwrap();
    println!("scanned entities/batch/plant: {:?}; LOD copies dropped {}", &seen[..3], seen[3]);
    println!("under the sea: {}", items.len());
    items.sort_unstable_by_key(|i| (i.p.map(f32::to_bits), i.source as u8, i.arch));
    // A batch instance exactly on an HD entity is that entity's distant copy.
    let before = items.len();
    items.dedup_by(|b, a| a.p == b.p && (a.arch == b.arch || a.source == Source::Entity && b.source == Source::Batch));
    println!("copies at the same point dropped: {}", before - items.len());
    let boxes = boxes.into_inner().unwrap();
    let mut f = std::io::BufWriter::new(std::fs::File::create(out.join("items.bin"))?);
    let mut used: HashMap<u32, usize> = HashMap::new();
    for i in &items {
        *used.entry(i.arch).or_default() += 1;
        f.write_all(&i.arch.to_le_bytes())?;
        for v in i.p.iter().chain([&i.scale]) {
            f.write_all(&v.to_le_bytes())?;
        }
        f.write_all(&[i.source as u8])?;
    }
    let mut f = std::io::BufWriter::new(std::fs::File::create(out.join("models.tsv"))?);
    for arch in used.keys() {
        let name = names
            .get(arch)
            .map(|n| n.0.clone())
            .or_else(|| sixng_core::names::lookup(*arch, sixng_core::names::Ctx::Field))
            .unwrap_or_else(|| format!("#{arch:08x}"));
        let (lo, hi) = boxes.get(arch).copied().unwrap_or_default();
        writeln!(f, "{arch:08x}\t{name}\t{}\t{}\t{}\t{}\t{}\t{}", lo[0], lo[1], lo[2], hi[0], hi[1], hi[2])?;
    }
    Ok(())
}

pub fn read(dir: &Path) -> Result<(Vec<Item>, HashMap<u32, Model>)> {
    let path = dir.join("items.bin");
    let n = std::fs::metadata(&path)?.len() as usize / 21;
    let mut file = std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(path)?);
    let f = |r: &[u8], o: usize| f32::from_le_bytes(r[o..o + 4].try_into().unwrap());
    let mut items = Vec::with_capacity(n);
    let mut r = [0u8; 21];
    for _ in 0..n {
        file.read_exact(&mut r)?;
        let r = &r[..];
        items.push(Item {
            arch: u32::from_le_bytes(r[..4].try_into().unwrap()),
            p: [f(r, 4), f(r, 8), f(r, 12)],
            scale: f(r, 16),
            source: [Source::Entity, Source::Batch, Source::Plant][r[20] as usize],
        });
    }
    let models = std::fs::read_to_string(dir.join("models.tsv"))?
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            let n = |i: usize| c[i].parse::<f32>().unwrap_or(0.0);
            Some((
                u32::from_str_radix(c.first()?, 16).ok()?,
                Model { name: c[1].to_ascii_lowercase(), lo: [n(2), n(3), n(4)], hi: [n(5), n(6), n(7)] },
            ))
        })
        .collect();
    Ok((items, models))
}

/// Model table for reading by eye: count, depth and height over the ground.
pub fn list(w: &World, dir: &Path) -> Result<()> {
    let (items, models) = read(dir)?;
    let mut by: HashMap<(u32, u8), Vec<usize>> = HashMap::new();
    for (k, i) in items.iter().enumerate() {
        by.entry((i.arch, i.source as u8)).or_default().push(k);
    }
    let mut rows: Vec<_> = by.into_iter().collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.1.len()));
    let mut f = std::io::BufWriter::new(std::fs::File::create(dir.join("list.tsv"))?);
    for ((arch, src), v) in rows {
        let m = &models[&arch];
        let mut d: Vec<f32> = v.iter().map(|&k| -items[k].p[2]).collect();
        let mut h: Vec<f32> =
            v.iter().map(|&k| items[k].p[2] - w.z[w.fine_at(items[k].p[0], items[k].p[1]).unwrap()]).collect();
        let (d, h) = (crate::pct(&mut d, &[0.1, 0.5, 0.9]), crate::pct(&mut h, &[0.1, 0.5, 0.9]));
        let p = items[v[0]].p;
        writeln!(
            f,
            "{}\t{}\t{}\t{:.1}/{:.1}/{:.1}\t{:.1}/{:.1}/{:.1}\t{:.1}x{:.1}x{:.1}\t{:.0},{:.0}",
            v.len(),
            ["E", "B", "P"][src as usize],
            m.name,
            d[0],
            d[1],
            d[2],
            h[0],
            h[1],
            h[2],
            m.hi[0] - m.lo[0],
            m.hi[1] - m.lo[1],
            m.hi[2] - m.lo[2],
            p[0],
            p[1]
        )?;
    }
    Ok(())
}
