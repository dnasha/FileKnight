//! Squarified treemap layout (Bruls, Huizing & van Wijk).

use egui::{pos2, Rect};

/// Lay out `values` (any order; non-positive values get empty rects) inside
/// `rect`. Returns one rect per value, in the input order.
pub fn squarify(values: &[f64], rect: Rect) -> Vec<Rect> {
    let mut out = vec![Rect::NOTHING; values.len()];
    let mut order: Vec<usize> = (0..values.len()).filter(|&i| values[i] > 0.0).collect();
    order.sort_by(|&a, &b| values[b].partial_cmp(&values[a]).unwrap_or(std::cmp::Ordering::Equal));
    let total: f64 = order.iter().map(|&i| values[i]).sum();
    if total <= 0.0 || rect.area() <= 0.0 {
        return out;
    }
    let scale = rect.area() as f64 / total;
    let areas: Vec<f64> = order.iter().map(|&i| values[i] * scale).collect();

    let mut free = rect;
    let mut start = 0;
    while start < areas.len() {
        let short = free.width().min(free.height()) as f64;
        // Grow the row while the worst aspect ratio improves.
        let mut end = start + 1;
        let mut best = worst(&areas[start..end], short);
        while end < areas.len() {
            let w = worst(&areas[start..end + 1], short);
            if w > best {
                break;
            }
            best = w;
            end += 1;
        }
        let row = &areas[start..end];
        let row_area: f64 = row.iter().sum();
        let horizontal = free.width() >= free.height(); // lay the row along the short side
        if horizontal {
            let w = (row_area / free.height() as f64) as f32;
            let mut y = free.top();
            for (k, a) in row.iter().enumerate() {
                let h = (*a / w as f64) as f32;
                out[order[start + k]] = Rect::from_min_max(pos2(free.left(), y), pos2(free.left() + w, y + h));
                y += h;
            }
            free.min.x += w;
        } else {
            let h = (row_area / free.width() as f64) as f32;
            let mut x = free.left();
            for (k, a) in row.iter().enumerate() {
                let w = (*a / h as f64) as f32;
                out[order[start + k]] = Rect::from_min_max(pos2(x, free.top()), pos2(x + w, free.top() + h));
                x += w;
            }
            free.min.y += h;
        }
        start = end;
    }
    out
}

fn worst(row: &[f64], short: f64) -> f64 {
    let sum: f64 = row.iter().sum();
    let (min, max) = row.iter().fold((f64::MAX, 0.0f64), |(lo, hi), &a| (lo.min(a), hi.max(a)));
    let s2 = sum * sum;
    let w2 = short * short;
    (w2 * max / s2).max(s2 / (w2 * min))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_are_proportional_and_inside() {
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(600.0, 400.0));
        let v = [6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0, 0.0];
        let out = squarify(&v, r);
        let total: f64 = v.iter().sum();
        for (i, rr) in out.iter().enumerate() {
            if v[i] == 0.0 {
                assert!(rr.area() <= 0.0);
                continue;
            }
            let expect = v[i] / total * r.area() as f64;
            assert!((rr.area() as f64 - expect).abs() < 1.0, "{i}: {} vs {expect}", rr.area());
            assert!(r.expand(0.01).contains_rect(*rr));
        }
    }
}
