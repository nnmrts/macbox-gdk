//! Image measurements for the suite. Pictures are read as RGB and scaled
//! (area average) to 640x360, so captures of any size compare alike.
//! Regions are fractions of the picture: [x0, y0, x1, y1].

use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub const W: usize = 640;
pub const H: usize = 360;

/// An RGB picture.
#[derive(Clone)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 3]>,
}

impl Img {
    pub fn read(path: &Path) -> Result<Img> {
        let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let mut dec = png::Decoder::new(std::io::BufReader::new(file));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = dec.read_info().with_context(|| format!("reading {}", path.display()))?;
        let size = reader.output_buffer_size().context("PNG too large")?;
        let mut buf = vec![0; size];
        let info = reader.next_frame(&mut buf).with_context(|| format!("decoding {}", path.display()))?;
        let (w, h) = (info.width as usize, info.height as usize);
        let ch = info.color_type.samples();
        let px = (0..w * h)
            .map(|i| {
                let p = &buf[i * ch..i * ch + ch];
                if ch >= 3 { [p[0], p[1], p[2]] } else { [p[0], p[0], p[0]] }
            })
            .collect();
        Ok(Img { w, h, px })
    }

    /// Read and scaled to 640x360.
    pub fn load(path: &Path) -> Result<Img> {
        Ok(Img::read(path)?.scaled(W, H))
    }

    pub fn scaled(&self, w: usize, h: usize) -> Img {
        if self.w == w && self.h == h {
            return self.clone();
        }
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            let (sy0, sy1) = (y * self.h / h, ((y + 1) * self.h / h).max(y * self.h / h + 1));
            for x in 0..w {
                let (sx0, sx1) = (x * self.w / w, ((x + 1) * self.w / w).max(x * self.w / w + 1));
                let mut s = [0u32; 3];
                for yy in sy0..sy1 {
                    for xx in sx0..sx1 {
                        let p = self.px[yy * self.w + xx];
                        for c in 0..3 {
                            s[c] += u32::from(p[c]);
                        }
                    }
                }
                let n = ((sy1 - sy0) * (sx1 - sx0)) as u32;
                px.push([(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8]);
            }
        }
        Img { w, h, px }
    }

    pub fn luma(&self, i: usize) -> f64 {
        let [r, g, b] = self.px[i];
        0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)
    }

    /// The pixel indices of a region.
    pub fn region(&self, r: [f64; 4]) -> (usize, usize, usize, usize) {
        let f = |v: f64, n: usize| ((v * n as f64).round() as usize).min(n);
        (f(r[0], self.w), f(r[1], self.h), f(r[2], self.w), f(r[3], self.h))
    }

    pub fn luma_region(&self, r: [f64; 4]) -> Vec<f64> {
        let (x0, y0, x1, y1) = self.region(r);
        let mut v = Vec::with_capacity((x1 - x0) * (y1 - y0));
        for y in y0..y1 {
            for x in x0..x1 {
                v.push(self.luma(y * self.w + x));
            }
        }
        v
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        let file = std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), self.w as u32, self.h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header()?;
        let data: Vec<u8> = self.px.iter().flat_map(|p| p.iter().copied()).collect();
        w.write_image_data(&data)?;
        Ok(())
    }
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len().max(1) as f64
}

pub fn round(v: f64, d: i32) -> f64 {
    let k = 10f64.powi(d);
    (v * k).round() / k
}

/// Not black, not one flat colour.
pub fn sanity(img: &Img) -> Value {
    let l: Vec<f64> = (0..img.px.len()).map(|i| img.luma(i)).collect();
    let m = mean(&l);
    let sd = (l.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / l.len() as f64).sqrt();
    json!({"mean": round(m, 1), "spread": round(sd, 1), "ok": m > 15.0 && sd > 8.0})
}

/// Mean absolute frame-to-frame change in the region over its brightness.
/// The frame-to-frame grey differences within each clip of consecutive
/// frames (none across clips: the gap between them is not a frame).
fn grey_diffs(clips: &[Vec<Img>]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for frames in clips {
        let n = frames[0].w * frames[0].h;
        let grey: Vec<Vec<u8>> = frames.iter().map(|f| (0..n).map(|i| f.luma(i).round() as u8).collect()).collect();
        out.extend(grey.windows(2).map(|p| p[0].iter().zip(&p[1]).map(|(a, b)| a.abs_diff(*b)).collect::<Vec<u8>>()));
    }
    out
}

/// The noise in consecutive frames (grey, 0-255): sigma = median
/// |frame-to-frame difference| / 0.6745, the median of whole-number
/// differences interpolated within its step (grouped data: 0 stands for
/// [0, 0.5), k for [k - 0.5, k + 0.5)); a plain median is 0 once most
/// differences are 0.
pub fn noise_sigma(clips: &[Vec<Img>]) -> Result<f64> {
    ensure!(!clips.is_empty() && clips.iter().all(|c| c.len() >= 2), "noise: need clips of 2 frames or more");
    let mut hist = [0u64; 256];
    for d in grey_diffs(clips) {
        for v in d {
            hist[v as usize] += 1;
        }
    }
    let total: u64 = hist.iter().sum();
    let half = total as f64 / 2.0;
    let mut below = 0.0;
    for (k, &c) in hist.iter().enumerate() {
        let c = c as f64;
        if below + c >= half && c > 0.0 {
            let (lo, width) = if k == 0 { (0.0, 0.5) } else { (k as f64 - 0.5, 1.0) };
            return Ok((lo + width * (half - below) / c) / 0.6745);
        }
        below += c;
    }
    Ok(0.0)
}

/// How much of the picture moves, over clips of consecutive frames: a pixel
/// changed in a pair (two consecutive frames of one clip) when its grey
/// difference exceeds `cut` (3 sigma of the noise baseline). Value: the
/// share of pixel-pairs that changed, in percent, over all clips; also per
/// clip and per pair, and these frames' own noise. Writes `heat`: each
/// pixel's share of pairs it changed in, black never to white every pair.
pub fn motion(clips: &[Vec<Img>], heat: &Path, cut: f64) -> Result<Value> {
    let sigma = noise_sigma(clips)?;
    let (w, h) = (clips[0][0].w, clips[0][0].h);
    ensure!(clips.iter().flatten().all(|f| f.w == w && f.h == h), "motion: frames of different sizes");
    let diffs = grey_diffs(clips);
    let mut count = vec![0u32; w * h];
    let mut per = Vec::new();
    for d in &diffs {
        let mut n = 0u64;
        for (i, &v) in d.iter().enumerate() {
            if f64::from(v) > cut {
                count[i] += 1;
                n += 1;
            }
        }
        per.push(round(100.0 * n as f64 / (w * h) as f64, 2));
    }
    let pairs = diffs.len() as f64;
    let moving = 100.0 * count.iter().map(|&c| f64::from(c)).sum::<f64>() / (pairs * (w * h) as f64);
    let mut per_clip = Vec::new();
    let mut at = 0;
    for c in clips {
        let n = c.len() - 1;
        per_clip.push(round(per[at..at + n].iter().sum::<f64>() / n as f64, 2));
        at += n;
    }
    let img = Img { w, h, px: count.iter().map(|&c| { let v = (255.0 * f64::from(c) / pairs).round() as u8; [v, v, v] }).collect() };
    img.write(heat)?;
    Ok(json!({
        "value": round(moving, 2),
        "noise_sigma": round(sigma, 2),
        "cut": round(cut, 2),
        "per_clip": per_clip,
        "per_pair": per,
    }))
}

pub fn flicker(frames: &[Img], r: [f64; 4]) -> Value {
    let px: Vec<Vec<f64>> = frames.iter().map(|f| f.luma_region(r)).collect();
    let changes: Vec<f64> =
        px.windows(2).map(|w| w[0].iter().zip(&w[1]).map(|(a, b)| (a - b).abs()).sum::<f64>() / w[0].len() as f64).collect();
    let means: Vec<f64> = px.iter().map(|p| mean(p)).collect();
    let bright = mean(&means);
    let change = mean(&changes);
    json!({
        "value": round(change / bright.max(1.0), 4),
        "change": round(change, 2),
        "brightness": round(bright, 1),
        "darkest": round(means.iter().copied().fold(f64::MAX, f64::min), 1),
        "brightest": round(means.iter().copied().fold(0.0, f64::max), 1),
    })
}

/// Pixels in the region that jump for one frame and come back (A, B, A),
/// per frame on average; writes a heat map (red: more than once).
pub fn spikes(frames: &[Img], r: [f64; 4], heat: &Path) -> Result<Value> {
    const T: f64 = 40.0;
    let px: Vec<Vec<f64>> = frames.iter().map(|f| f.luma_region(r)).collect();
    let n = px[0].len();
    let mut count = vec![0u32; n];
    let mut per = Vec::new();
    for t in 1..px.len().saturating_sub(1) {
        let (a, b, c) = (&px[t - 1], &px[t], &px[t + 1]);
        let mut k = 0;
        for i in 0..n {
            if (b[i] - a[i]).abs() > T && (b[i] - c[i]).abs() > T && (c[i] - a[i]).abs() < T / 2.0 {
                count[i] += 1;
                k += 1;
            }
        }
        per.push(k);
    }
    let mut img = frames[0].clone();
    let (x0, y0, x1, _) = img.region(r);
    let w = x1 - x0;
    for (i, &c) in count.iter().enumerate() {
        if c > 0 {
            img.px[(y0 + i / w) * img.w + x0 + i % w] = if c > 1 { [255, 0, 0] } else { [255, 200, 0] };
        }
    }
    img.write(heat)?;
    let avg = per.iter().sum::<u32>() as f64 / per.len().max(1) as f64;
    Ok(json!({
        "value": round(avg, 1),
        "worst_frame": per.iter().max().copied().unwrap_or(0),
        "pixels": count.iter().filter(|&&c| c > 0).count(),
    }))
}

/// How far the region's mean colour strays from its median over a series.
pub fn region_stability(frames: &[Img], r: [f64; 4]) -> Value {
    let means: Vec<[f64; 3]> = frames
        .iter()
        .map(|f| {
            let (x0, y0, x1, y1) = f.region(r);
            let mut s = [0.0; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = f.px[y * f.w + x];
                    for c in 0..3 {
                        s[c] += f64::from(p[c]);
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)).max(1) as f64;
            [s[0] / n, s[1] / n, s[2] / n]
        })
        .collect();
    let med: Vec<f64> = (0..3)
        .map(|c| {
            let mut v: Vec<f64> = means.iter().map(|m| m[c]).collect();
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        })
        .collect();
    let dev: Vec<f64> = means.iter().map(|m| (0..3).map(|c| (m[c] - med[c]).abs()).fold(0.0, f64::max)).collect();
    let worst = dev.iter().copied().fold(0.0, f64::max);
    json!({
        "value": round(worst, 1),
        "median_rgb": med.iter().map(|v| v.round()).collect::<Vec<_>>(),
        "deviations": dev.iter().map(|v| round(*v, 1)).collect::<Vec<_>>(),
    })
}

/// Straight vertical edges through the region: columns where the colour
/// steps sharply (between 2 px to the left and 2 px to the right) in at
/// least half its rows (near the top a bar can match the sky). A bar drawn top to bottom gives two, one per
/// side, whatever its width; sky, clouds and foliage give none. Counts the
/// edges (adjacent edge columns are one); with `mark`, writes the picture
/// with them outlined.
pub fn vertical_bar(img: &Img, r: [f64; 4], mark: &Path) -> Result<Value> {
    const D: usize = 2;
    const T: i32 = 36;
    let (x0, y0, x1, y1) = img.region(r);
    let rows = (y1 - y0).max(1);
    let mut cols = Vec::new();
    for x in x0.max(D)..x1.min(img.w - D) {
        let mut k = 0;
        for y in y0..y1 {
            let (a, b) = (img.px[y * img.w + x - D], img.px[y * img.w + x + D]);
            if (0..3).map(|c| (i32::from(a[c]) - i32::from(b[c])).abs()).sum::<i32>() > T {
                k += 1;
            }
        }
        if k * 2 >= rows {
            cols.push(x);
        }
    }
    let mut edges: Vec<(usize, usize)> = Vec::new();
    for x in cols {
        match edges.last_mut() {
            Some(last) if last.1 + 1 >= x => last.1 = x,
            _ => edges.push((x, x)),
        }
    }
    if !edges.is_empty() {
        let mut m = img.clone();
        for &(a, b) in &edges {
            for x in [a.saturating_sub(3), (b + 3).min(m.w - 1)] {
                for y in y0..y1 {
                    m.px[y * m.w + x] = [255, 0, 0];
                }
            }
        }
        m.write(mark)?;
    }
    Ok(json!({
        "value": edges.len(),
        "edges_at": edges.iter().map(|(a, b)| round((a + b) as f64 / 2.0 / img.w as f64, 3)).collect::<Vec<_>>(),
    }))
}

/// Mean blue minus mean red in the region.
pub fn blue_cast(img: &Img, r: [f64; 4]) -> Value {
    let (x0, y0, x1, y1) = img.region(r);
    let mut s = [0.0; 3];
    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.px[y * img.w + x];
            for c in 0..3 {
                s[c] += f64::from(p[c]);
            }
        }
    }
    let n = ((x1 - x0) * (y1 - y0)).max(1) as f64;
    json!({"value": round((s[2] - s[0]) / n, 1), "rgb": [round(s[0] / n, 0), round(s[1] / n, 0), round(s[2] / n, 0)]})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(v: u8) -> Img {
        Img { w: W, h: H, px: vec![[v, v, v]; W * H] }
    }

    #[test]
    fn still_frames_do_not_flicker() {
        let f = vec![flat(100), flat(100), flat(100)];
        assert_eq!(flicker(&f, [0.0, 0.0, 1.0, 1.0])["value"], 0.0);
        let g = vec![flat(100), flat(150), flat(100)];
        assert!(flicker(&g, [0.0, 0.0, 1.0, 1.0])["value"].as_f64().unwrap() > 0.3);
    }

    #[test]
    fn motion_counts_change_beyond_the_noise() {
        let tmp = std::env::temp_dir().join("xtask-suite-motion.png");
        // Noise of +-1 everywhere, and a patch that jumps by 40 every
        // other frame: about the patch's share of the picture moves.
        let frames: Vec<Img> = (0..10)
            .map(|k| {
                let mut img = flat(100);
                for (i, p) in img.px.iter_mut().enumerate() {
                    let n = ((i * 7 + k * 13) % 3) as u8;
                    *p = [99 + n, 99 + n, 99 + n];
                }
                if k % 2 == 1 {
                    for y in 0..H / 10 {
                        for x in 0..W / 10 {
                            img.px[y * W + x] = [140, 140, 140];
                        }
                    }
                }
                img
            })
            .collect();
        let clips = vec![frames.clone(), frames];
        let sigma = noise_sigma(&clips).unwrap();
        assert!((1.0..=2.5).contains(&sigma), "sigma {sigma}");
        let v = motion(&clips, &tmp, 3.0 * sigma).unwrap();
        let share = v["value"].as_f64().unwrap();
        assert!((0.9..=1.1).contains(&share), "{v}");
        assert_eq!(v["per_pair"].as_array().unwrap().len(), 18, "{v}");
        let still = motion(&[clips[0].iter().map(|_| flat(100)).collect::<Vec<_>>()], &tmp, 3.0 * sigma).unwrap();
        assert_eq!(still["value"], 0.0, "{still}");
    }

    #[test]
    fn a_bar_is_found() {
        let tmp = std::env::temp_dir().join("xtask-suite-bar.png");
        for width in [6, 30, 60] {
            let mut img = flat(200);
            for y in 0..H {
                for x in 300..300 + width {
                    img.px[y * W + x] = [40, 90, 150];
                }
            }
            let v = vertical_bar(&img, [0.0, 0.0, 1.0, 0.5], &tmp).unwrap();
            assert_eq!(v["value"], 2, "width {width}: {v}");
        }
        let none = vertical_bar(&flat(200), [0.0, 0.0, 1.0, 0.5], &tmp).unwrap();
        assert_eq!(none["value"], 0);
    }

    #[test]
    fn scaling_averages() {
        let img = Img { w: 2, h: 1, px: vec![[0, 0, 0], [200, 200, 200]] };
        assert_eq!(img.scaled(1, 1).px[0], [100, 100, 100]);
    }
}

#[cfg(test)]
mod real_frames {
    use super::*;

    /// `SUITE_BAR_PNGS=a.png:b.png cargo test -p xtask real_frames -- --ignored --nocapture`:
    /// the bar check on real captures.
    #[test]
    #[ignore]
    fn bar_on_files() {
        let tmp = std::env::temp_dir().join("xtask-suite-bar-real.png");
        for f in std::env::var("SUITE_BAR_PNGS").unwrap_or_default().split(':').filter(|f| !f.is_empty()) {
            let v = vertical_bar(&Img::load(Path::new(f)).unwrap(), [0.0, 0.0, 1.0, 0.4], &tmp).unwrap();
            println!("{f}: {v}");
        }
    }
}

#[cfg(test)]
mod motion_files {
    use super::*;

    /// `SUITE_MOTION_DIR=dir cargo test -p xtask motion_files -- --ignored --nocapture`:
    /// the motion measure on a folder of consecutive captures.
    #[test]
    #[ignore]
    fn motion_on_folder() {
        let Ok(dir) = std::env::var("SUITE_MOTION_DIR") else { return };
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.file_name().is_some_and(|n| n.len() == 6 && n.to_string_lossy().ends_with(".png"))).collect();
        files.sort();
        let frames: Vec<Img> = files.iter().map(|f| Img::read(f).unwrap()).collect();
        let clips = [frames];
        let cut = 3.0 * noise_sigma(&clips).unwrap();
        let v = motion(&clips, &std::env::temp_dir().join("xtask-motion-files.png"), cut).unwrap();
        let frames = &clips[0];
        println!("{dir}: {} frames {v}", frames.len());
    }
}
