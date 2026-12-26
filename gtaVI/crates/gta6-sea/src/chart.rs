//! Draws the charts from the text the other commands print; no ground grid is read here.
use anyhow::{Context, Result, anyhow};
use resvg::{tiny_skia, usvg};
use std::fmt::Write;
use std::path::Path;

const INK: &str = "#16242e";
const MUTED: &str = "#5b6b76";
const RULE: &str = "#d5dde1";
const BLUE: &str = "#1f6f9c";
const WARM: &str = "#c8562b";

struct Svg {
    s: String,
    w: f32,
    h: f32,
}

impl Svg {
    fn new(w: f32, h: f32, title: &str, sub: &str) -> Svg {
        let mut v = Svg { s: String::new(), w, h };
        v.rect(0.0, 0.0, w, h, "#ffffff");
        v.text(60.0, 62.0, 32.0, INK, "start", 600, title);
        v.text(60.0, 96.0, 20.0, MUTED, "start", 400, sub);
        v
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: &str) {
        let _ = write!(self.s, r#"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" fill="{fill}"/>"#);
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, x: f32, y: f32, size: f32, fill: &str, anchor: &str, weight: u32, t: &str) {
        let t = t.replace('&', "&amp;").replace('<', "&lt;");
        let _ = write!(
            self.s,
            r#"<text x="{x:.1}" y="{y:.1}" font-family="Segoe UI" font-size="{size}" font-weight="{weight}" fill="{fill}" text-anchor="{anchor}">{t}</text>"#
        );
    }

    fn line(&mut self, p: &[[f32; 2]], stroke: &str, width: f32, dash: &str) {
        let pts: Vec<String> = p.iter().map(|q| format!("{:.1},{:.1}", q[0], q[1])).collect();
        let _ = write!(
            self.s,
            r#"<polyline points="{}" fill="none" stroke="{stroke}" stroke-width="{width}" stroke-dasharray="{dash}" stroke-linejoin="round"/>"#,
            pts.join(" ")
        );
    }

    fn area(&mut self, p: &[[f32; 2]], fill: &str) {
        let pts: Vec<String> = p.iter().map(|q| format!("{:.1},{:.1}", q[0], q[1])).collect();
        let _ = write!(self.s, r#"<polygon points="{}" fill="{fill}"/>"#, pts.join(" "));
    }

    fn dot(&mut self, x: f32, y: f32, r: f32, fill: &str) {
        let _ = write!(
            self.s,
            r##"<circle cx="{x:.1}" cy="{y:.1}" r="{r}" fill="{fill}" stroke="#ffffff" stroke-width="1.5"/>"##
        );
    }

    fn save(self, path: &Path, fonts: &usvg::Resolvers) -> Result<()> {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}">{}</svg>"#,
            self.w, self.h, self.s
        );
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), fonts)?;
        let mut px = tiny_skia::Pixmap::new(self.w as u32, self.h as u32).context("pixmap")?;
        resvg::render(&tree, tiny_skia::Transform::identity(), &mut px.as_mut());
        px.save_png(path)?;
        Ok(())
    }
}

fn floats(s: &str) -> Vec<f32> {
    s.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).filter_map(|t| t.parse().ok()).collect()
}

struct Site {
    name: String,
    p: [f32; 2],
    depth: f32,
    shore: f32,
    next: f32,
    solids: Vec<f32>,
    built: Vec<f32>,
}

fn sites(tmp: &Path) -> Result<Vec<Site>> {
    let pos = std::fs::read_to_string(tmp.join("sites.tsv"))?;
    let txt = std::fs::read_to_string(tmp.join("sites.txt"))?;
    let rows: Vec<Vec<&str>> = txt.lines().map(|l| l.split(" | ").collect()).collect();
    pos.lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            let r = rows.iter().find(|r| r[0].trim() == c[0]).ok_or_else(|| anyhow!("no row for {}", c[0]))?;
            let first = |s: &str| s.split_whitespace().next().and_then(|t| t.parse().ok()).unwrap_or(f32::NAN);
            Ok(Site {
                name: c[0].into(),
                p: [c[1].parse()?, c[2].parse()?],
                depth: first(r[1]),
                shore: first(r[2]),
                next: first(r[3]),
                solids: floats(r[4]),
                built: floats(r[5]),
            })
        })
        .collect()
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> String {
    let c = |k: usize| (a[k] + (b[k] - a[k]) * t.clamp(0.0, 1.0)) as u8;
    format!("#{:02x}{:02x}{:02x}", c(0), c(1), c(2))
}

fn by_depth(d: f32) -> String {
    let t = d / 65.0;
    if t < 0.4 {
        mix([92.0, 196.0, 190.0], [38.0, 124.0, 176.0], t / 0.4)
    } else {
        mix([38.0, 124.0, 176.0], [22.0, 32.0, 84.0], (t - 0.4) / 0.6)
    }
}

pub fn draw(tmp: &Path, out: &Path) -> Result<()> {
    let font = usvg::FontdbResolver::system();
    let opt = usvg::Resolvers { font: &font, ..usvg::Resolvers::default() };
    let depth = std::fs::read_to_string(tmp.join("depth.txt"))?;
    depth_share(&depth).save(&out.join("1-depth-share.png"), &opt)?;
    shore_profile(&depth).save(&out.join("2-depth-from-shore.png"), &opt)?;
    density(&std::fs::read_to_string(tmp.join("density.txt"))?).save(&out.join("3-density-by-zone.png"), &opt)?;
    let s = sites(tmp)?;
    site_map(&s).save(&out.join("4-discoveries-map.png"), &opt)?;
    spacing(&s).save(&out.join("5-discoveries-spacing.png"), &opt)?;
    species(&std::fs::read_to_string(tmp.join("list.tsv"))?).save(&out.join("6-species-depth.png"), &opt)?;
    stats(&s);
    Ok(())
}

fn stats(s: &[Site]) {
    let show = |name: &str, f: &dyn Fn(&Site) -> f32| {
        let mut v: Vec<f32> = s.iter().map(f).collect();
        println!(
            "{name}: min/p10/p25/p50/p75/p90/max {:.0?}",
            crate::pct(&mut v, &[0.0, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0])
        );
    };
    show("next site m", &|a| a.next);
    show("depth m", &|a| a.depth);
    show("shore m", &|a| a.shore);
    for k in 0..4 {
        show(&format!("built per ha, ring {k}"), &|a| a.built[k]);
        show(&format!("solids per ha, ring {k}"), &|a| a.solids[k]);
    }
    for r in [250.0, 500.0, 1000.0, 2000.0f32] {
        show(&format!("other sites within {r} m"), &|a| {
            s.iter().filter(|b| (a.p[0] - b.p[0]).hypot(a.p[1] - b.p[1]) <= r).count() as f32 - 1.0
        });
    }
    let core: Vec<&Site> = s.iter().filter(|a| a.p[0] > -4500.0 && a.p[0] < -400.0 && a.p[1] < -5200.0).collect();
    let span = |k: usize| {
        let v = core.iter().map(|a| a.p[k]);
        v.clone().fold(f32::MIN, f32::max) - v.fold(f32::MAX, f32::min)
    };
    println!("core box: {} sites, {:.0} x {:.0} m", core.len(), span(0), span(1));
}

fn depth_share(t: &str) -> Svg {
    let mut v = Svg::new(
        1600.0,
        900.0,
        "Half the detailed sea floor is shallower than 20 m, a quarter is deeper than 200 m",
        "Share of the sea on detailed ground (103.8 km², 4 m grid) by depth band. Shaded: depth range of our sea now, 4 to 51 m.",
    );
    let block = t.split("[tiled]").nth(1).unwrap_or("").split("shore distance band").next().unwrap_or("");
    let rows: Vec<Vec<f32>> = block
        .lines()
        .skip(1)
        .filter(|l| l.contains('%'))
        .map(|l| {
            let (a, b) = l.trim().split_once('-').unwrap();
            let mut r = vec![a.trim().parse().unwrap()];
            r.extend(floats(b));
            r
        })
        .collect();
    let (x0, y0, bh, k) = (240.0, 140.0, 42.0, 62.0);
    let row_of = |d: f32| {
        let i = rows.iter().rposition(|r| r[0] <= d).unwrap();
        y0 + bh * (i as f32 + (d - rows[i][0]) / (rows[i][1] - rows[i][0]))
    };
    v.rect(x0, row_of(4.0), 1300.0, row_of(51.0) - row_of(4.0), "#f1ece2");
    let mut sum = 0.0;
    v.text(x0 - 16.0, y0 - 10.0, 18.0, MUTED, "end", 400, "depth, m");
    v.text(1540.0, y0 - 10.0, 18.0, MUTED, "end", 400, "running total");
    for (i, r) in rows.iter().enumerate() {
        let y = y0 + bh * i as f32;
        let share = r[3];
        sum += share;
        let label = if r[1] >= 1000.0 { "300 (flat plate)".into() } else { format!("{} to {}", r[0], r[1]) };
        v.text(x0 - 16.0, y + 28.0, 20.0, INK, "end", 400, &label);
        v.rect(x0, y + 5.0, share * k, bh - 10.0, if r[0] >= 200.0 { "#8fa5b1" } else { BLUE });
        v.text(x0 + share * k + 12.0, y + 28.0, 20.0, INK, "start", 600, &format!("{share:.1} %"));
        v.text(1540.0, y + 28.0, 20.0, MUTED, "end", 400, &format!("{:.0} %", sum.min(100.0)));
    }
    v.text(60.0, 860.0, 18.0, MUTED, "start", 400,
        "The other 360 km² of the map's sea is an empty plate at 300 m. Error: about 1 m in depth; wreck roofs and bridge decks count as floor.");
    v
}

fn shore_profile(t: &str) -> Svg {
    let mut v = Svg::new(
        1600.0,
        900.0,
        "A shallow shelf 200 to 300 m wide, then a wall",
        "Depth of the floor by distance from the nearest shore, detailed sea. Line: median. Bands: middle 50 % and middle 80 %.",
    );
    let rows: Vec<Vec<f32>> = t
        .split("shore distance band")
        .nth(1)
        .unwrap_or("")
        .lines()
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .map(|l| {
            let (a, b) = l.trim().split_once('-').unwrap();
            let mut r = vec![a.trim().parse().unwrap()];
            r.extend(floats(b));
            r
        })
        .filter(|r: &Vec<f32>| r[0] < 2000.0)
        .collect();
    let x = |d: f32| 130.0 + 1390.0 * (d / 5.0).log10() / 400f32.log10();
    let y = |d: f32| 150.0 + 620.0 * (d / 300.0).min(1.0).sqrt();
    v.rect(130.0, y(4.0), 1390.0, y(51.0) - y(4.0), "#f1ece2");
    v.text(1510.0, y(4.0) + 26.0, 18.0, "#7d6a45", "end", 400, "our sea now: 4 to 51 m");
    for d in [0.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 300.0] {
        v.line(&[[130.0, y(d)], [1520.0, y(d)]], RULE, 1.0, "");
        v.text(116.0, y(d) + 7.0, 20.0, MUTED, "end", 400, &format!("{d}"));
    }
    for d in [5.0, 10.0, 25.0, 50.0, 100.0, 200.0, 300.0, 500.0, 1000.0, 2000.0] {
        v.text(x(d), 806.0, 20.0, MUTED, "middle", 400, &format!("{d}"));
    }
    v.text(
        825.0,
        846.0,
        20.0,
        INK,
        "middle",
        400,
        "distance from shore, m (log scale); depth in m (square-root scale)",
    );
    let mid = |r: &Vec<f32>| x((r[0].max(2.5) * r[1]).sqrt());
    let band = |lo: usize, hi: usize| -> Vec<[f32; 2]> {
        rows.iter().map(|r| [mid(r), y(r[lo])]).chain(rows.iter().rev().map(|r| [mid(r), y(r[hi])])).collect()
    };
    v.area(&band(3, 7), "#1f6f9c30");
    v.area(&band(4, 6), "#1f6f9c50");
    let m: Vec<[f32; 2]> = rows.iter().map(|r| [mid(r), y(r[5])]).collect();
    v.line(&m, BLUE, 4.0, "");
    for (r, p) in rows.iter().zip(&m) {
        v.dot(p[0], p[1], 6.0, BLUE);
        if r[0] < 1000.0 {
            v.text(p[0] + 12.0, p[1] - 10.0, 19.0, INK, "start", 600, &format!("{:.0}", r[5]));
        }
    }
    v
}

fn density(t: &str) -> Svg {
    let mut v = Svg::new(
        1600.0,
        820.0,
        "Coral is almost all on 8 % of the floor; past 100 m two thirds of the ground is bare",
        "Objects per hectare by zone and kind (placed instances, HD copies only). Shade is logarithmic.",
    );
    let names = [
        "shore, within 100 m",
        "reef",
        "shallow, to 10 m",
        "middle, 10 to 30 m",
        "slope, 30 to 100 m",
        "deep, over 100 m",
    ];
    let kinds = ["coral", "rock", "plants", "shellfish", "drift weed", "litter", "built", "wreck"];
    let (x0, y0, cw, ch) = (330.0, 210.0, 122.0, 84.0);
    for (j, k) in kinds.iter().enumerate() {
        v.text(x0 + cw * (j as f32 + 0.5), y0 - 16.0, 20.0, INK, "middle", 600, k);
    }
    v.text(x0 + cw * 8.0 + 130.0, y0 - 40.0, 20.0, INK, "middle", 600, "16 m cells with");
    v.text(x0 + cw * 8.0 + 130.0, y0 - 16.0, 20.0, INK, "middle", 600, "nothing solid");
    for (i, l) in t.lines().skip(1).take(6).enumerate() {
        let c: Vec<&str> = l.split('|').collect();
        let area = floats(c[0]).into_iter().next_back().unwrap_or(0.0);
        let y = y0 + ch * i as f32;
        v.text(x0 - 20.0, y + 38.0, 21.0, INK, "end", 600, names[i]);
        v.text(x0 - 20.0, y + 63.0, 17.0, MUTED, "end", 400, &format!("{area:.0} ha measured"));
        for (j, n) in floats(c[1]).into_iter().enumerate() {
            let k = ((n.max(0.01) / 0.01).log10() / 5.8).clamp(0.0, 1.0);
            let x = x0 + cw * j as f32;
            v.rect(x + 2.0, y + 2.0, cw - 4.0, ch - 4.0, &mix([246.0, 249.0, 250.0], [20.0, 84.0, 122.0], k * k));
            let s = if n >= 10.0 {
                format!("{n:.0}")
            } else if n >= 1.0 {
                format!("{n:.1}")
            } else {
                format!("{n:.2}")
            };
            v.text(x + cw / 2.0, y + 50.0, 23.0, if k > 0.68 { "#ffffff" } else { INK }, "middle", 600, &s);
        }
        let empty = floats(c[3])[0];
        v.rect(x0 + cw * 8.0 + 30.0, y + 26.0, 200.0, 32.0, "#eceff1");
        v.rect(x0 + cw * 8.0 + 30.0, y + 26.0, empty * 2.0, 32.0, WARM);
        v.text(x0 + cw * 8.0 + 44.0 + empty * 2.0, y + 49.0, 20.0, INK, "start", 600, &format!("{empty:.0} %"));
    }
    v.text(60.0, 780.0, 18.0, MUTED, "start", 400,
        "Reef = 16 m cells holding 5 or more corals. Many plants, shellfish and drift pieces are flat patches 0.1 to 5 m wide. Kinds sorted by us from the object names.");
    v
}

fn site_map(s: &[Site]) -> Svg {
    let mut v = Svg::new(
        1600.0,
        930.0,
        "Twenty-three of the 33 discoveries sit in one patch of 4 by 3 km",
        "Positions we measured; coast not drawn. Colour: floor depth. North is up. Grid: 5 km on the left, 1 km on the right.",
    );
    let whole = |p: [f32; 2]| [80.0 + (p[0] + 10500.0) * 0.043, 840.0 - (p[1] + 9200.0) * 0.043];
    let part = |p: [f32; 2]| [700.0 + (p[0] + 4650.0) * 0.175, 765.0 - (p[1] + 8400.0) * 0.175];
    for g in [-10000.0, -5000.0, 0.0] {
        v.line(&[[whole([g, 0.0])[0], 178.0], [whole([g, 0.0])[0], 840.0]], RULE, 1.0, "");
    }
    for g in [-5000.0, 0.0, 5000.0] {
        v.line(&[[80.0, whole([0.0, g])[1]], [640.0, whole([0.0, g])[1]]], RULE, 1.0, "");
    }
    for g in -4..=0 {
        let x = part([g as f32 * 1000.0, 0.0])[0];
        v.line(&[[x, 170.0], [x, 765.0]], RULE, 1.0, "");
    }
    for g in -8..=-6 {
        let y = part([0.0, g as f32 * 1000.0])[1];
        v.line(&[[700.0, y], [1540.0, y]], RULE, 1.0, "");
    }
    v.line(&[[700.0, 170.0], [1540.0, 170.0], [1540.0, 765.0], [700.0, 765.0], [700.0, 170.0]], MUTED, 1.5, "");
    let (a, b) = (whole([-4650.0, -8400.0]), whole([150.0, -5000.0]));
    v.line(&[a, [b[0], a[1]], b, [a[0], b[1]], a], MUTED, 1.5, "");
    v.text(80.0, 156.0, 20.0, INK, "start", 600, "All 33");
    v.text(700.0, 156.0, 20.0, INK, "start", 600, "The dense patch");
    for q in s {
        let (w, c) = (whole(q.p), part(q.p));
        let inside = (700.0..1540.0).contains(&c[0]) && (170.0..765.0).contains(&c[1]);
        v.dot(w[0], w[1], if inside { 5.0 } else { 9.0 }, &by_depth(q.depth));
        if inside {
            v.dot(c[0], c[1], 11.0, &by_depth(q.depth));
            let (dx, dy, anchor) = match q.name.as_str() {
                "treasure wreck A" | "treasure wreck B" | "treasure wreck E" | "passenger plane" | "freighter"
                | "yacht" | "helicopter" | "fighter plane" => (-17.0, 6.0, "end"),
                "treasure wreck D" => (0.0, -18.0, "middle"),
                "treasure wreck F" => (50.0, -18.0, "end"),
                "fishing vessel" => (-10.0, 31.0, "start"),
                "coral farm" => (0.0, 30.0, "middle"),
                _ => (17.0, 6.0, "start"),
            };
            v.text(c[0] + dx, c[1] + dy, 17.0, INK, anchor, 400, &format!("{} {:.0} m", q.name, q.depth));
        } else {
            let left = q.p[0] > 0.0 || q.name == "giant bones";
            v.text(
                w[0] + if left { -14.0 } else { 14.0 },
                w[1] + 6.0,
                16.0,
                INK,
                if left { "end" } else { "start" },
                400,
                &q.name,
            );
        }
    }
    for i in 0..66 {
        v.rect(700.0 + i as f32 * 6.0, 800.0, 6.2, 20.0, &by_depth(i as f32));
    }
    for d in [0, 20, 40, 65] {
        v.text(700.0 + d as f32 * 6.0, 846.0, 18.0, MUTED, "middle", 400, &format!("{d} m"));
    }
    v
}

fn spacing(s: &[Site]) -> Svg {
    let mut v = Svg::new(
        1600.0,
        1120.0,
        "Two thirds of the discoveries have another within 700 m; their debris stays within 50 m",
        "Left: distance from each of the 33 to its nearest neighbour. Right: man-made pieces per hectare in rings around each one.",
    );
    let mut o: Vec<&Site> = s.iter().collect();
    o.sort_by(|a, b| a.next.total_cmp(&b.next));
    let x = |m: f32| 250.0 + 560.0 * (m / 100.0).log10() / 2.0;
    for m in [100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0] {
        v.line(&[[x(m), 140.0], [x(m), 1046.0]], RULE, 1.0, "");
        v.text(
            x(m),
            1076.0,
            18.0,
            MUTED,
            "middle",
            400,
            &if m < 1000.0 { format!("{m}") } else { format!("{} km", m / 1000.0) },
        );
    }
    for (i, q) in o.iter().enumerate() {
        let y = 154.0 + 27.0 * i as f32;
        v.text(236.0, y + 6.0, 17.0, INK, "end", 400, &q.name);
        v.line(&[[x(100.0), y], [x(q.next), y]], "#b9c8d0", 3.0, "");
        v.dot(x(q.next), y, 8.0, &by_depth(q.depth));
        v.text(x(q.next) + 14.0, y + 6.0, 16.0, MUTED, "start", 400, &format!("{:.0} m", q.next));
    }
    v.text(530.0, 1104.0, 18.0, INK, "middle", 400, "distance to the next one (log scale); colour: depth");
    let (cx, cw) = (980.0, 145.0);
    let y = |n: f32| 1000.0 - 800.0 * (n.max(0.5) / 0.5).log10() / (1000.0f32 / 0.5).log10();
    for n in [1.0, 10.0, 100.0, 1000.0] {
        v.line(&[[cx - 40.0, y(n)], [1560.0, y(n)]], RULE, 1.0, "");
        v.text(cx - 50.0, y(n) + 6.0, 18.0, MUTED, "end", 400, &format!("{n}"));
    }
    v.text(cx - 50.0, y(0.5) + 6.0, 18.0, MUTED, "end", 400, "none");
    for (k, name) in ["0 to 25 m", "25 to 50", "50 to 100", "100 to 200"].iter().enumerate() {
        let c = cx + cw * (k as f32 + 0.5);
        let mut r: Vec<f32> = s.iter().map(|q| q.built[k]).collect();
        r.sort_by(f32::total_cmp);
        for (i, n) in r.iter().enumerate() {
            v.dot(c + ((i * 7) % 11) as f32 * 8.0 - 40.0, y(*n), 6.0, "#7ea6bb");
        }
        let m = r[r.len() / 2];
        v.line(&[[c - 54.0, y(m)], [c + 54.0, y(m)]], WARM, 5.0, "");
        v.text(c, 1034.0, 18.0, INK, "middle", 400, name);
        v.text(c, y(m) - 12.0, 19.0, WARM, "middle", 600, &format!("{m:.0}"));
    }
    v.text(
        1250.0,
        1070.0,
        18.0,
        INK,
        "middle",
        400,
        "distance from the discovery; orange: median; pieces per ha (log scale)",
    );
    v
}

fn species(t: &str) -> Svg {
    let mut v = Svg::new(
        1600.0,
        980.0,
        "The commonest coral stands far below where it lives in nature",
        "Depth of the placed objects: bar 10th to 90th percentile, mark median. Outline: natural depth range from NOAA and floras where we found one.",
    );
    // Name part, label, natural range in metres.
    let rows: [(&str, &str, Option<[f32; 2]>); 15] = [
        ("veg_coral_elkhorn_01_ps", "elkhorn coral", Some([1.0, 5.0])),
        ("veg_coral_staghorn_01", "staghorn coral", Some([5.0, 20.0])),
        ("veg_coral_finger_ps_01", "finger coral", None),
        ("veg_coral_mustardhill_01", "mustard hill coral", None),
        ("veg_coral_searod_01", "sea rod", None),
        ("veg_coral_purpleseafan_01", "sea fan", None),
        ("veg_coral_pipesponge_01_ps", "pipe sponge", None),
        ("veg_coral_acropora_sml_01", "table acropora (Pacific look)", None),
        ("veg_coral_boulderstar_ps_01", "boulder star coral", Some([5.0, 50.0])),
        ("veg_coral_anemone_01", "large anemone (Pacific look)", None),
        ("veg_ocean_giant_clam_01", "giant clam (Pacific)", None),
        ("veg_seagrass_manatee_01", "seagrass, long", Some([0.5, 12.0])),
        ("veg_seagrass_manatee_02", "seagrass, short", Some([0.5, 12.0])),
        ("veg_ocean_kelp_med_01", "kelp, 22 m tall (none in the tropics)", None),
        ("veg_ocean_kelp_lrg_01", "kelp, 33 m tall (none in the tropics)", None),
    ];
    let x = |d: f32| 430.0 + 1000.0 * d / 200.0;
    for d in (0..=200).step_by(20) {
        v.line(&[[x(d as f32), 140.0], [x(d as f32), 890.0]], RULE, 1.0, "");
        v.text(x(d as f32), 920.0, 18.0, MUTED, "middle", 400, &format!("{d}"));
    }
    v.text(930.0, 954.0, 19.0, INK, "middle", 400, "depth, m");
    v.text(1450.0, 136.0, 18.0, MUTED, "start", 400, "placed");
    for (i, (key, label, real)) in rows.iter().enumerate() {
        let Some(c) = t.lines().map(|l| l.split('\t').collect::<Vec<_>>()).find(|c| c.get(2) == Some(key)) else {
            continue;
        };
        let q = floats(c[3]);
        let n: f32 = c[0].parse().unwrap_or(0.0);
        let y = 168.0 + 49.0 * i as f32;
        v.text(414.0, y + 7.0, 20.0, INK, "end", 400, label);
        if let Some(r) = real {
            v.rect(x(r[0]), y - 17.0, x(r[1]) - x(r[0]), 34.0, "#4a8f5a");
            v.rect(x(r[0]) + 2.0, y - 15.0, x(r[1]) - x(r[0]) - 4.0, 30.0, "#e7f3e9");
        }
        v.rect(x(q[0]), y - 7.0, x(q[2]) - x(q[0]), 14.0, if key.contains("coral") { WARM } else { BLUE });
        v.rect(x(q[1]) - 2.5, y - 13.0, 5.0, 26.0, INK);
        let n = if n >= 1e6 {
            format!("{:.1} M", n / 1e6)
        } else if n >= 1e4 {
            format!("{:.0} k", n / 1e3)
        } else {
            format!("{:.1} k", n / 1e3)
        };
        v.text(1450.0, y + 7.0, 18.0, MUTED, "start", 400, &n);
    }
    v
}
