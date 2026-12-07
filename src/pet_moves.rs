//! Moves the pet taught itself. The brain generates a loose horizontal strip
//! of poses with the image service; this cuts it into frames and fits them
//! to the pet's own sheet (same cell size, same height, same footing) so the
//! new rows can simply be appended below the sheet and drawn like any other.

use anyhow::{Context, Result, bail};
use image::{Rgba, RgbaImage, imageops};

/// Pixels with less alpha than this count as background.
const SOLID: u8 = 40;
pub const MAX_FRAMES: usize = 12;

/// Opaque bounds `(left, top, right, bottom)` (exclusive) of a region.
fn bounds(image: &RgbaImage, x0: u32, x1: u32) -> Option<(u32, u32, u32, u32)> {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..image.height() {
        for x in x0..x1 {
            if image.get_pixel(x, y).0[3] > SOLID {
                left = left.min(x);
                right = right.max(x + 1);
                top = top.min(y);
                bottom = bottom.max(y + 1);
            }
        }
    }
    (left < right).then_some((left, top, right, bottom))
}

/// Where a pet stands inside one cell of its own sheet: the sprite's height
/// and the empty rows under its feet.
pub fn footing(sheet: &RgbaImage, cell_w: u32, cell_h: u32) -> (u32, u32) {
    let cell = imageops::crop_imm(sheet, 0, 0, cell_w.min(sheet.width()), cell_h.min(sheet.height())).to_image();
    match bounds(&cell, 0, cell.width()) {
        Some((_, top, _, bottom)) => (bottom - top, cell_h.saturating_sub(bottom)),
        None => (cell_h * 86 / 100, cell_h / 20),
    }
}

/// Generated art sometimes arrives on a flat backdrop despite asking for
/// transparency: key out the colour the four corners share.
fn clear_backdrop(image: &mut RgbaImage) {
    let (w, h) = image.dimensions();
    if w < 24 || h < 24 {
        return;
    }
    // A thin frame drawn around the picture goes first: any outer row or
    // column that is (nearly) all paint, a few deep.
    let solid = |image: &RgbaImage, pixels: &mut dyn Iterator<Item = (u32, u32)>| {
        let (mut all, mut painted) = (0u32, 0u32);
        for (x, y) in pixels {
            all += 1;
            painted += u32::from(image.get_pixel(x, y).0[3] > SOLID);
        }
        painted * 10 >= all * 9
    };
    for depth in 0..4 {
        let (top, bottom) = (depth, h - 1 - depth);
        let (left, right) = (depth, w - 1 - depth);
        let rows = [top, bottom].into_iter().filter(|&y| solid(image, &mut (0..w).map(|x| (x, y)))).collect::<Vec<_>>();
        let columns = [left, right].into_iter().filter(|&x| solid(image, &mut (0..h).map(|y| (x, y)))).collect::<Vec<_>>();
        if rows.is_empty() && columns.is_empty() {
            break;
        }
        for y in rows {
            for x in 0..w {
                image.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            }
        }
        for x in columns {
            for y in 0..h {
                image.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            }
        }
    }
    // Then the backdrop, judged a little inside the corners.
    let inset = 8;
    let corners = [(inset, inset), (w - 1 - inset, inset), (inset, h - 1 - inset), (w - 1 - inset, h - 1 - inset)].map(|(x, y)| image.get_pixel(x, y).0);
    if corners.iter().any(|pixel| pixel[3] < 250) {
        return;
    }
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).map(|i| i32::from(a[i]).abs_diff(i32::from(b[i]))).sum::<u32>() < 36;
    if !corners.iter().all(|corner| close(*corner, corners[0])) {
        return;
    }
    let backdrop = corners[0];
    for pixel in image.pixels_mut() {
        if close(pixel.0, backdrop) {
            *pixel = Rgba([0, 0, 0, 0]);
        }
    }
}

/// Runs of columns that hold paint, as `(start, end)`.
fn column_runs(image: &RgbaImage) -> Vec<(u32, u32)> {
    let occupied: Vec<bool> = (0..image.width())
        .map(|x| (0..image.height()).any(|y| image.get_pixel(x, y).0[3] > SOLID))
        .collect();
    let mut runs = Vec::new();
    let mut start = None;
    for (x, filled) in occupied.iter().enumerate() {
        match (filled, start) {
            (true, None) => start = Some(x as u32),
            (false, Some(begin)) => {
                runs.push((begin, x as u32));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(begin) = start {
        runs.push((begin, image.width()));
    }
    runs
}

/// Merge stray specks and split limbs into whole poses: tiny runs join their
/// nearest neighbour until every run is plausibly one character, and the
/// count matches `expected` when the strip allows it.
fn poses(mut runs: Vec<(u32, u32)>, expected: usize) -> Vec<(u32, u32)> {
    let width = |run: &(u32, u32)| run.1 - run.0;
    loop {
        if runs.len() <= 1 {
            return runs;
        }
        let mut widths: Vec<u32> = runs.iter().map(width).collect();
        widths.sort_unstable();
        let typical = widths[widths.len() * 2 / 3];
        let smallest = (0..runs.len()).min_by_key(|index| width(&runs[*index])).unwrap();
        let too_many = expected > 0 && runs.len() > expected;
        if !too_many && width(&runs[smallest]) * 3 >= typical {
            return runs;
        }
        // Join the smallest run with whichever neighbour is closer.
        let gap_left = (smallest > 0).then(|| runs[smallest].0 - runs[smallest - 1].1);
        let gap_right = runs.get(smallest + 1).map(|next| next.0 - runs[smallest].1);
        let partner = match (gap_left, gap_right) {
            (Some(left), Some(right)) if left <= right => smallest - 1,
            (Some(_), None) => smallest - 1,
            _ => smallest + 1,
        };
        let (a, b) = (smallest.min(partner), smallest.max(partner));
        runs[a] = (runs[a].0, runs[b].1);
        runs.remove(b);
    }
}

/// How different two colours are (sum over channels).
fn distance(a: [u8; 4], b: [u8; 4]) -> u32 {
    (0..3).map(|i| u32::from(a[i].abs_diff(b[i]))).sum()
}

/// The commonest colour along a line of pixels (by coarse buckets) and how
/// many pixels have it. A guide line is one colour across most of the
/// picture, interrupted only where she overlaps it, whatever colour the image
/// model managed.
fn steady_run(pixels: impl Iterator<Item = [u8; 4]>) -> (u32, [u8; 4]) {
    let mut buckets: std::collections::HashMap<(u8, u8, u8), (u32, [u32; 3])> = std::collections::HashMap::new();
    for pixel in pixels.filter(|pixel| pixel[3] > SOLID) {
        let entry = buckets.entry((pixel[0] >> 5, pixel[1] >> 5, pixel[2] >> 5)).or_default();
        entry.0 += 1;
        for i in 0..3 {
            entry.1[i] += u32::from(pixel[i]);
        }
    }
    buckets.into_values().max_by_key(|(count, _)| *count).map_or((0, [0; 4]), |(count, sum)| {
        (count, [(sum[0] / count) as u8, (sum[1] / count) as u8, (sum[2] / count) as u8, 255])
    })
}

/// The colour the skill asks guide lines to be drawn in (#FF00FF).
fn guide_colour(colour: [u8; 4]) -> bool {
    colour[0] > 200 && colour[1] < 90 && colour[2] > 200
}

/// Bands of neighbouring lines (columns or rows) that each hold such a
/// stretch, as (first, last, colours): a guide line is a few pixels thick,
/// its core and soft edges each a steady colour. A line in the guide colour
/// counts even when she covers most of it (a seat line under four seated
/// poses); any other colour has to run across most of the picture.
fn line_bands(count: u32, length: u32, run: impl Fn(u32) -> (u32, [u8; 4])) -> Vec<(u32, u32, Vec<[u8; 4]>)> {
    let mut bands: Vec<(u32, u32, Vec<[u8; 4]>)> = Vec::new();
    for index in 0..count {
        let (stretch, colour) = run(index);
        let needed = if guide_colour(colour) { length / 5 } else { length / 2 };
        if stretch < needed {
            continue;
        }
        match bands.last_mut() {
            // One line drawn a little doubled reads as one.
            Some(band) if index <= band.1 + 8 => {
                band.1 = index;
                band.2.push(colour);
            }
            _ => bands.push((index, index, vec![colour])),
        }
    }
    // Wider than a line: part of the picture, not a guide.
    bands.retain(|(first, last, _)| last - first <= 16);
    bands
}

type Band = (u32, u32, Vec<[u8; 4]>);

/// Guides, and the edge lines of the wall the model drew beside them. When
/// some lines are in the guide colour, those are the guides and the other
/// steady lines are the edges of a wall the model added; otherwise every line
/// is a guide drawn in whatever colour the model managed.
fn split_guides(bands: Vec<Band>) -> (Vec<Band>, Vec<Band>) {
    let guide = |band: &Band| band.2.iter().any(|colour| guide_colour(*colour));
    if !bands.iter().any(guide) {
        return (bands, Vec::new());
    }
    bands.into_iter().partition(guide)
}

/// Paint a guide line out: its own colour, its soft edges, and the pale halo
/// a keyed-out backdrop leaves around it. What she draws over it (a hand on
/// the line) differs from all of those and stays.
fn erase_line(strip: &mut RgbaImage, colours: &[[u8; 4]], pixels: impl Iterator<Item = (u32, u32)>) {
    for (x, y) in pixels {
        let pixel = strip.get_pixel(x, y).0;
        let pale = pixel[..3].iter().all(|channel| *channel > 225);
        if pixel[3] < 90 || pale || colours.iter().any(|colour| distance(pixel, *colour) < 160) {
            strip.put_pixel(x, y, Rgba([0, 0, 0, 0]));
        }
    }
}

/// A seated or hanging pose is drawn on a horizontal guide line across the
/// whole strip: find it, paint it out, and return the row its top edge was on.
fn take_guide_line(strip: &mut RgbaImage) -> Option<u32> {
    let (w, h) = strip.dimensions();
    let (bands, wall) = split_guides(line_bands(h, w, |y| steady_run((0..w).map(|x| strip.get_pixel(x, y).0))));
    let (top, bottom, colours) = bands.first()?.clone();
    // A bench or shelf painted along the line reaches the picture's sides.
    // It goes first: the line can be what joins it to them.
    let reach = (h / 10).max(24);
    let area = (0, top.saturating_sub(reach), w, (bottom + reach).min(h));
    let side = (w * 3 / 100).max(2);
    erase_wall(strip, area, |_, y, pixel| on_wall_line(&wall, y, pixel), |x, _| x < side || x >= w - side);
    erase_line(strip, &colours, (top.saturating_sub(8)..(bottom + 9).min(h)).flat_map(|y| (0..w).map(move |x| (x, y))));
    Some(top)
}

/// A pose against a wall (pushing, climbing, peeking round a corner) is drawn
/// with one vertical guide line per frame where the wall's edge is: find the
/// lines, paint them out, and return their x centres.
fn take_edge_lines(strip: &mut RgbaImage) -> Vec<f32> {
    let (w, h) = strip.dimensions();
    let (bands, wall) = split_guides(line_bands(w, h, |x| steady_run((0..h).map(|y| strip.get_pixel(x, y).0))));
    // A wall painted beside a line reaches the top or bottom. Walls go
    // before the lines: a line can be what joins a wall to the edge.
    let (reach, end) = ((h / 10).max(24), (h * 8 / 100).max(2));
    for (first, last, _) in &bands {
        let area = (first.saturating_sub(reach), 0, (last + reach).min(w), h);
        erase_wall(strip, area, |x, _, pixel| on_wall_line(&wall, x, pixel), |_, y| y < end || y >= h - end);
    }
    for (first, last, colours) in &bands {
        let (first, last) = (*first, *last);
        erase_line(strip, colours, (first.saturating_sub(8)..(last + 9).min(w)).flat_map(|x| (0..h).map(move |y| (x, y))));
    }
    bands.iter().map(|(first, last, _)| (first + last) as f32 / 2.).collect()
}

/// Whether a pixel belongs to one of the wall's own edge lines (the steady
/// lines beside the guides): on the line, in its colour. `at` is the
/// position across the lines.
fn on_wall_line(wall: &[Band], at: u32, pixel: [u8; 4]) -> bool {
    wall.iter().any(|(first, last, colours)| {
        (first.saturating_sub(2)..=last + 2).contains(&at) && colours.iter().any(|colour| distance(pixel, *colour) < 32)
    })
}

/// Paint out a wall (a pole, slab, bench or shelf) the image model drew
/// although the skill asks for a bare line: the colourless paint (white or
/// grey) inside `area` connected to where the wall meets the picture's edge
/// (`seed`) or to the wall's own edge lines (`edge`), which run all along it
/// wherever she breaks them. Her dark outline and everything with colour
/// (skin, hair, clothes) stop the fill, so she stays whole.
fn erase_wall(
    strip: &mut RgbaImage,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
    edge: impl Fn(u32, u32, [u8; 4]) -> bool,
    seed: impl Fn(u32, u32) -> bool,
) {
    let grey = |pixel: [u8; 4]| {
        let (high, low) = (pixel[..3].iter().max().copied().unwrap_or(0), pixel[..3].iter().min().copied().unwrap_or(0));
        high - low <= 16 && low >= 90
    };
    let wall = |x: u32, y: u32, pixel: [u8; 4]| pixel[3] > SOLID && (grey(pixel) || edge(x, y, pixel));
    let inside = |x: u32, y: u32| (x0..x1).contains(&x) && (y0..y1).contains(&y);
    let mut stack: Vec<(u32, u32)> = (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let pixel = strip.get_pixel(x, y).0;
            wall(x, y, pixel) && (seed(x, y) || edge(x, y, pixel))
        })
        .collect();
    let mut erased = Vec::new();
    while let Some((x, y)) = stack.pop() {
        if !wall(x, y, strip.get_pixel(x, y).0) {
            continue;
        }
        strip.put_pixel(x, y, Rgba([0, 0, 0, 0]));
        erased.push((x, y));
        for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
            let (nx, ny) = (i64::from(x) + dx, i64::from(y) + dy);
            if nx >= 0 && ny >= 0 && inside(nx as u32, ny as u32) {
                stack.push((nx as u32, ny as u32));
            }
        }
    }
    // Its soft rim goes with it.
    for (x, y) in erased {
        for (dx, dy) in [(-1i64, -1i64), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
            let (nx, ny) = (i64::from(x) + dx, i64::from(y) + dy);
            if nx >= 0 && ny >= 0 && inside(nx as u32, ny as u32) && strip.get_pixel(nx as u32, ny as u32).0[3] < 160 {
                strip.put_pixel(nx as u32, ny as u32, Rgba([0, 0, 0, 0]));
            }
        }
    }
}

/// A broken wall guide can leave isolated dots beyond the head or feet.
/// Count fine details anywhere else, but require a few adjacent pixels to
/// distinguish a pose from a thin vertical trace alongside the wall.
fn wall_pose_bounds(strip: &RgbaImage, rect: (u32, u32, u32, u32), edges: &[f32]) -> (u32, u32, u32, u32) {
    let (left, top, right, bottom) = rect;
    let radius = ((right - left) as f32 / 8.).max(8.);
    let nearby: Vec<_> = edges.iter().copied()
        .filter(|edge| *edge >= left as f32 - radius && *edge <= right as f32 + radius)
        .collect();
    if nearby.is_empty() {
        return rect;
    }
    let has_pose = |y| {
        let mut run = 0;
        (left..right).any(|x| {
            if strip.get_pixel(x, y).0[3] <= SOLID {
                run = 0;
                return false;
            }
            run += 1;
            run >= 3 || nearby.iter().all(|edge| (x as f32 - edge).abs() > radius)
        })
    };
    let mut rows = (top..bottom).filter(|&y| has_pose(y));
    match rows.next() {
        Some(first) => (left, first, right, rows.next_back().unwrap_or(first) + 1),
        None => rect,
    }
}

/// Where a guide line put a fitted move's contact point.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Guides {
    /// Seat height above the cell bottom, as a fraction of the cell height.
    pub seat: Option<f32>,
    /// The wall's edge from the cell's left, as a fraction of the cell width
    /// (for the move as drawn, facing right).
    pub edge: Option<f32>,
    /// Where she is painted across the cell, `(left, right)` as fractions of
    /// its width (the median over the frames, as drawn).
    pub span: Option<(f32, f32)>,
}

/// Cut a strip of poses into `cell_w`×`cell_h` frames, scaled so the
/// character matches `height` and stands `foot` pixels above the cell's
/// bottom, like the pet's own frames. Returns one row of frames, plus where
/// any guide lines it was drawn with ended up.
pub fn fit_strip(
    bytes: &[u8],
    cell_w: u32,
    cell_h: u32,
    expected: u32,
    (height, foot): (u32, u32),
) -> Result<(RgbaImage, Guides)> {
    let mut strip = image::load_from_memory(bytes)
        .context("unreadable move image")?
        .into_rgba8();
    clear_backdrop(&mut strip);
    let edges = take_edge_lines(&mut strip);
    let line = take_guide_line(&mut strip);
    fit_poses(
        strip,
        (cell_w, cell_h),
        expected,
        (height, foot),
        (&edges, line),
        |crop, w, h| imageops::resize(crop, w, h, imageops::FilterType::CatmullRom),
    )
}

/// Companion strips have no contact guides. Their cream fur and white markings
/// can be identical in colour to a provider's flat backdrop.
pub fn fit_companion(bytes: &[u8], size: u32, frames: u32) -> Result<RgbaImage> {
    let mut strip = image::load_from_memory(bytes)?.into_rgba8();
    clear_outer_background(&mut strip);
    let (row, _) = fit_poses(
        strip,
        (size, size),
        frames,
        (size * 86 / 100, size * 4 / 100),
        (&[], None),
        resize_with_alpha,
    )?;
    if row.width() != size * frames {
        bail!("The drawing does not contain the requested number of frames");
    }
    Ok(row)
}

fn clear_outer_background(image: &mut RgbaImage) {
    let (w, h) = image.dimensions();
    let sample = image.get_pixel(0, 0).0;
    let similar = |p: [u8; 4]| (0..3).map(|i| u32::from(p[i].abs_diff(sample[i]))).sum::<u32>() < 45;
    if sample[3] < 250
        || [(w - 1, 0), (0, h - 1), (w - 1, h - 1)].iter().any(|&(x, y)| {
            let p = image.get_pixel(x, y).0;
            p[3] < 250 || !similar(p)
        })
    {
        return;
    }

    let mut queue = std::collections::VecDeque::new();
    let mut enqueue = |x: u32, y: u32, queue: &mut std::collections::VecDeque<(u32, u32)>| {
        let p = image.get_pixel_mut(x, y);
        if p.0[3] != 0 && similar(p.0) {
            *p = Rgba([0; 4]);
            queue.push_back((x, y));
        }
    };
    for x in 0..w {
        enqueue(x, 0, &mut queue);
        enqueue(x, h - 1, &mut queue);
    }
    for y in 0..h {
        enqueue(0, y, &mut queue);
        enqueue(w - 1, y, &mut queue);
    }
    while let Some((x, y)) = queue.pop_front() {
        if x > 0 {
            enqueue(x - 1, y, &mut queue)
        }
        if x + 1 < w {
            enqueue(x + 1, y, &mut queue)
        }
        if y > 0 {
            enqueue(x, y - 1, &mut queue)
        }
        if y + 1 < h {
            enqueue(x, y + 1, &mut queue)
        }
    }
}

fn resize_with_alpha(crop: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    // Transparent pixels must not bleed their RGB into the outline.
    let mut source = crop.clone();
    for pixel in source.pixels_mut() {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    let mut resized = imageops::resize(&source, w, h, imageops::FilterType::Lanczos3);
    for pixel in resized.pixels_mut().filter(|p| p[3] > 0) {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
    resized
}

fn fit_poses(
    strip: RgbaImage,
    (cell_w, cell_h): (u32, u32),
    expected: u32,
    (height, foot): (u32, u32),
    (edges, line): (&[f32], Option<u32>),
    resize: fn(&RgbaImage, u32, u32) -> RgbaImage,
) -> Result<(RgbaImage, Guides)> {
    let mut runs = poses(column_runs(&strip), expected as usize);
    if runs.is_empty() {
        bail!("the move image is empty");
    }
    // A strip the gutters didn't separate: fall back to even columns.
    if runs.len() == 1 && expected > 1 {
        let step = strip.width() / expected;
        runs = (0..expected).map(|index| (index * step, (index + 1) * step)).collect();
    }
    runs.truncate(MAX_FRAMES);
    let (mut feet, mut spans) = (Vec::new(), Vec::new());
    let crops: Vec<RgbaImage> = runs
        .iter()
        .filter_map(|(x0, x1)| {
            let rect = bounds(&strip, *x0, *x1)?;
            let (left, top, right, bottom) = wall_pose_bounds(&strip, rect, edges);
            feet.push(bottom);
            spans.push((left, right));
            Some(imageops::crop_imm(&strip, left, top, right - left, bottom - top).to_image())
        })
        .collect();
    if crops.is_empty() {
        bail!("no poses found in the move image");
    }
    // One scale for every frame, so the character doesn't pulse in size.
    let tallest = crops.iter().map(RgbaImage::height).max().unwrap_or(1) as f32;
    let widest = crops.iter().map(RgbaImage::width).max().unwrap_or(1) as f32;
    let scale = (height.max(8) as f32 / tallest).min(cell_w as f32 * 0.96 / widest);
    let mut row = RgbaImage::new(cell_w * crops.len() as u32, cell_h);
    for (index, crop) in crops.iter().enumerate() {
        let w = ((crop.width() as f32 * scale).round() as u32).clamp(1, cell_w);
        let h = ((crop.height() as f32 * scale).round() as u32).clamp(1, cell_h);
        let resized = resize(crop, w, h);
        let x = index as u32 * cell_w + (cell_w - w) / 2;
        let y = cell_h.saturating_sub(foot + h);
        imageops::overlay(&mut row, &resized, i64::from(x), i64::from(y));
    }
    // Every frame stands on the same footing, so the seat is the median
    // distance from feet to line, scaled like the frames.
    let seat = line.and_then(|line| {
        let mut above: Vec<u32> = feet
            .iter()
            .filter(|&&bottom| bottom > line)
            .map(|bottom| bottom - line)
            .collect();
        above.sort_unstable();
        let middle = *above.get(above.len() / 2)?;
        Some((foot as f32 + middle as f32 * scale) / cell_h as f32)
    });
    // Each frame's edge is the line nearest its right side (just past her
    // hands when pushing, through her when peeking), placed like the frame.
    let mut placed: Vec<f32> = spans
        .iter()
        .filter_map(|&(left, right)| {
            // Its own line, not the next frame's.
            let line = edges
                .iter()
                .copied()
                .filter(|line| *line >= left as f32 - 12. && *line <= right as f32 + 24.)
                .min_by(|a, b| (a - right as f32).abs().total_cmp(&(b - right as f32).abs()))?;
            let w = ((right - left) as f32 * scale).round().clamp(1., cell_w as f32);
            Some(((cell_w as f32 - w) / 2. + (line - left as f32) * scale) / cell_w as f32)
        })
        .collect();
    placed.sort_by(f32::total_cmp);
    let edge = placed.get(placed.len() / 2).copied();
    let (mut lefts, mut rights): (Vec<f32>, Vec<f32>) = (0..crops.len() as u32)
        .filter_map(|index| {
            let (mut left, mut right) = (cell_w, 0);
            for y in 0..cell_h {
                for x in 0..cell_w {
                    if row.get_pixel(index * cell_w + x, y).0[3] > SOLID {
                        (left, right) = (left.min(x), right.max(x + 1));
                    }
                }
            }
            (left < right).then(|| (left as f32 / cell_w as f32, right as f32 / cell_w as f32))
        })
        .unzip();
    lefts.sort_by(f32::total_cmp);
    rights.sort_by(f32::total_cmp);
    let span = lefts
        .get(lefts.len() / 2)
        .zip(rights.get(rights.len() / 2))
        .map(|(left, right)| (*left, *right));
    Ok((row, Guides { seat, edge, span }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(image: &RgbaImage) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    fn blob(image: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, color: [u8; 4]) {
        for py in y..y + h {
            for px in x..x + w {
                image.put_pixel(px, py, Rgba(color));
            }
        }
    }

    #[test]
    fn a_strip_becomes_frames_standing_on_the_pets_footing() {
        let mut strip = RgbaImage::new(600, 200);
        for index in 0..4 {
            blob(&mut strip, 20 + index * 150, 40, 80, 120, [200, 80, 60, 255]);
            // A loose speck (a sparkle) next to the second pose merges in.
            if index == 1 {
                blob(&mut strip, 20 + index * 150 + 88, 50, 3, 3, [255, 255, 0, 255]);
            }
        }
        let row = fit_strip(&png(&strip), 192, 208, 4, (150, 10)).unwrap().0;
        assert_eq!(row.dimensions(), (192 * 4, 208));
        let cell = imageops::crop_imm(&row, 192, 0, 192, 208).to_image();
        let (_, top, _, bottom) = bounds(&cell, 0, 192).unwrap();
        assert_eq!(208 - bottom, 10);
        assert!((148..=152).contains(&(bottom - top)), "{}", bottom - top);
    }

    #[test]
    fn a_broken_wall_guide_does_not_shrink_every_climbing_frame() {
        let mut strip = RgbaImage::new(240, 140);
        for offset in [0, 120] {
            blob(&mut strip, offset + 15, 45, 80, 50, [40, 70, 100, 255]);
            blob(&mut strip, offset + 95, 0, 2, 140, [240, 0, 240, 255]);
        }
        // One stray column outside the guide eraser, within the pose's span.
        let clean = fit_strip(&png(&strip), 120, 140, 2, (100, 7)).unwrap().0;
        for y in (3..137).step_by(4).filter(|y| !(45..95).contains(y)) {
            strip.put_pixel(86, y, Rgba([250, 215, 250, 180]));
        }
        let fitted = fit_strip(&png(&strip), 120, 140, 2, (100, 7)).unwrap().0;
        assert!(fitted == clean, "wall remnants changed the fitted frames");
    }

    #[test]
    fn a_flat_backdrop_is_keyed_out() {
        let mut strip = RgbaImage::from_pixel(300, 100, Rgba([250, 250, 250, 255]));
        blob(&mut strip, 30, 20, 40, 60, [30, 120, 200, 255]);
        blob(&mut strip, 180, 20, 40, 60, [30, 120, 200, 255]);
        let row = fit_strip(&png(&strip), 100, 120, 2, (80, 6)).unwrap().0;
        assert_eq!(row.width(), 200);
        assert_eq!(row.get_pixel(2, 2).0[3], 0);
    }

    #[test]
    fn an_unseparated_strip_splits_evenly() {
        let mut strip = RgbaImage::new(400, 100);
        blob(&mut strip, 0, 10, 400, 80, [90, 90, 200, 255]);
        let row = fit_strip(&png(&strip), 64, 64, 4, (50, 4)).unwrap().0;
        assert_eq!(row.width(), 64 * 4);
    }

    #[test]
    fn an_empty_image_is_rejected() {
        assert!(fit_strip(&png(&RgbaImage::new(50, 50)), 64, 64, 3, (50, 4)).is_err());
    }
}


