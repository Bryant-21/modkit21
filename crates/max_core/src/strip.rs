//! Quad strips between two sides with different numbers of segments.
//!
//! Both sides run from the same first edge to the same last edge. The longer one has an even number of segments
//! more, taken up by 3-to-1 transitions: one segment of the short side faces three of the long one through two
//! interior points and four quads, so the strip is quads only.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Corner {
    Left(usize),
    Right(usize),
    Mid(usize),
}

/// A transition's interior point: halfway between `along` of the way up the short segment and the long-side point.
#[derive(Clone, Copy, Debug)]
pub struct Mid {
    pub short: [Corner; 2],
    pub long: Corner,
    pub along: f64,
}

pub struct Strip {
    /// Counter-clockwise with the left side on the left and both sides rising.
    pub quads: Vec<[Corner; 4]>,
    pub mids: Vec<Mid>,
}

/// The strip between a left side of `left` segments and a right side of `right`; None when the counts differ by an
/// odd number or the short side has fewer segments than the transitions it needs.
pub fn fill(left: usize, right: usize) -> Option<Strip> {
    let (short, long, swapped) = if left <= right { (left, right, false) } else { (right, left, true) };
    let t = (long - short) / 2;
    if (long - short) % 2 != 0 || short < t || (short == 0 && long > 0) {
        return None;
    }
    let s = |i: usize| if swapped { Corner::Right(i) } else { Corner::Left(i) };
    let l = |i: usize| if swapped { Corner::Left(i) } else { Corner::Right(i) };
    let transitions = transitions(short, t);
    let (mut quads, mut mids) = (Vec::new(), Vec::new());
    let mut r = 0;
    for i in 0..short {
        if transitions.contains(&i) {
            let m1 = Corner::Mid(mids.len());
            mids.push(Mid { short: [s(i), s(i + 1)], long: l(r + 1), along: 1.0 / 3.0 });
            let m2 = Corner::Mid(mids.len());
            mids.push(Mid { short: [s(i), s(i + 1)], long: l(r + 2), along: 2.0 / 3.0 });
            quads.push([l(r), l(r + 1), m1, s(i)]);
            quads.push([l(r + 1), l(r + 2), m2, m1]);
            quads.push([l(r + 2), l(r + 3), s(i + 1), m2]);
            quads.push([m1, m2, s(i + 1), s(i)]);
            r += 3;
        } else {
            quads.push([s(i), l(r), l(r + 1), s(i + 1)]);
            r += 1;
        }
    }
    // The pattern above is drawn with the short side on the left; mirrored, its quads turn the other way.
    if swapped {
        for q in &mut quads {
            q.reverse();
        }
    }
    Some(Strip { quads, mids })
}

fn transitions(short: usize, t: usize) -> Vec<usize> {
    (0..t).map(|q| (2 * q + 1) * short / (2 * t)).collect()
}

/// The long-side point each short-side point 0..=short shares an edge with in the strip `fill` makes.
pub fn rungs(short: usize, long: usize) -> Vec<usize> {
    let ts = transitions(short, (long - short) / 2);
    let mut r = vec![0];
    for i in 0..short {
        r.push(r[i] + if ts.contains(&i) { 3 } else { 1 });
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Lays a strip out flat (left at x 0, right at x 1, sides rising evenly) and checks every quad is
    /// counter-clockwise and every inner edge is shared once each way.
    fn check(left: usize, right: usize) {
        let strip = fill(left, right).unwrap();
        let at = |c: Corner, strip: &Strip| -> [f64; 2] {
            match c {
                Corner::Left(i) => [0.0, i as f64 / left.max(1) as f64],
                Corner::Right(i) => [1.0, i as f64 / right.max(1) as f64],
                Corner::Mid(m) => {
                    let mid = strip.mids[m];
                    let f = |c: Corner| match c {
                        Corner::Left(i) => [0.0, i as f64 / left.max(1) as f64],
                        Corner::Right(i) => [1.0, i as f64 / right.max(1) as f64],
                        Corner::Mid(_) => unreachable!(),
                    };
                    let (a, b, c) = (f(mid.short[0]), f(mid.short[1]), f(mid.long));
                    let s = [a[0] + (b[0] - a[0]) * mid.along, a[1] + (b[1] - a[1]) * mid.along];
                    [(s[0] + c[0]) / 2.0, (s[1] + c[1]) / 2.0]
                }
            }
        };
        let mut edges: HashMap<(Corner, Corner), i32> = HashMap::new();
        for q in &strip.quads {
            let p: Vec<[f64; 2]> = q.iter().map(|&c| at(c, &strip)).collect();
            let area: f64 = (0..4).map(|i| p[i][0] * p[(i + 1) % 4][1] - p[(i + 1) % 4][0] * p[i][1]).sum();
            assert!(area > 0.0, "{left}/{right}: quad {q:?} turns clockwise");
            for i in 0..4 {
                *edges.entry((q[i], q[(i + 1) % 4])).or_default() += 1;
            }
        }
        let outline = |a: Corner, b: Corner| match (a, b) {
            (Corner::Left(_), Corner::Left(_)) | (Corner::Right(_), Corner::Right(_)) => true,
            (Corner::Left(i), Corner::Right(j)) | (Corner::Right(j), Corner::Left(i)) => (i == 0 && j == 0) || (i == left && j == right),
            _ => false,
        };
        for (&(a, b), &n) in &edges {
            assert_eq!(n, 1);
            if !outline(a, b) {
                assert!(edges.contains_key(&(b, a)), "{left}/{right}: inner edge {a:?}-{b:?} is open");
            }
        }
        assert_eq!(strip.quads.len(), left.min(right) + 3 * (left.max(right) - left.min(right)) / 2);
        assert_eq!(rungs(left.min(right), left.max(right)).last(), Some(&left.max(right)));
    }

    #[test]
    fn strips_are_counter_clockwise_and_closed_inside() {
        for (l, r) in [(1, 1), (3, 3), (1, 3), (3, 1), (2, 6), (6, 2), (4, 10), (10, 4), (5, 7), (7, 13)] {
            check(l, r);
        }
    }

    #[test]
    fn impossible_strips_are_refused() {
        assert!(fill(2, 5).is_none());
        assert!(fill(1, 5).is_none());
        assert!(fill(0, 2).is_none());
        assert!(fill(0, 0).is_some());
    }
}
