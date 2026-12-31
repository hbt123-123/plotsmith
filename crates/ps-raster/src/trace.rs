//! 骨架追踪：把单像素宽骨架转成折线（替代 native `pathGenernal`）。
//!
//! 8 邻域建图，从端点（度 1）走到端点/ junction（度 ≥3），剩余未访问像素按环处理。

use ps_core::Point;

/// 追踪骨架为若干折线（px 坐标）。
pub fn trace_skeleton(mask: &[u8], width: usize, height: usize) -> Vec<Vec<Point>> {
    let idx = |x: usize, y: usize| y * width + x;
    let neighbors = |x: usize, y: usize| -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx < 0
                    || ny < 0
                    || (nx as usize) >= width
                    || (ny as usize) >= height
                    || mask[idx(nx as usize, ny as usize)] != 1
                {
                    continue;
                }
                // 对角邻接仅在两个正交「桥」像素都非墨迹时成立，
                // 避免 L 形拐角/环内角被对角线误判为 junction。
                if dx != 0 && dy != 0 {
                    let bx = (x as i32 + dx) as usize;
                    let by = (y as i32 + dy) as usize;
                    if mask[idx(bx, y)] == 1 || mask[idx(x, by)] == 1 {
                        continue;
                    }
                }
                out.push((nx as usize, ny as usize));
            }
        }
        out
    };

    let mut degree = vec![0u8; mask.len()];
    for y in 0..height {
        for x in 0..width {
            if mask[idx(x, y)] == 1 {
                degree[idx(x, y)] = neighbors(x, y).len() as u8;
            }
        }
    }

    // 已访问的无向边（用像素对的最小/最大索引编码）。
    let mut used_edges: std::collections::HashSet<(usize, usize)> =
        std::collections::HashSet::new();
    let edge_key = |a: usize, b: usize| if a < b { (a, b) } else { (b, a) };
    let mut paths: Vec<Vec<Point>> = Vec::new();

    let walk = |start: (usize, usize),
                used: &mut std::collections::HashSet<(usize, usize)>,
                degree: &[u8]|
     -> Vec<Point> {
        let mut path = vec![Point::new(start.0 as f64, start.1 as f64)];
        let mut cur = start;
        loop {
            let cur_i = idx(cur.0, cur.1);
            let next = neighbors(cur.0, cur.1).into_iter().find(|&(nx, ny)| {
                let ni = idx(nx, ny);
                // 检查“当前像素 → 候选邻点”这条边是否已走过（不能拿上一条边做判断）
                !used.contains(&edge_key(cur_i, ni))
            });
            match next {
                Some((nx, ny)) => {
                    let ni = idx(nx, ny);
                    used.insert(edge_key(cur_i, ni));
                    path.push(Point::new(nx as f64, ny as f64));
                    cur = (nx, ny);
                    // 到达端点或 junction 停止（junction 可被多条路径共享）
                    if degree[ni] != 2 {
                        break;
                    }
                }
                None => break,
            }
        }
        path
    };

    // 1) 从所有端点出发
    for y in 0..height {
        for x in 0..width {
            let i = idx(x, y);
            if mask[i] == 1 && degree[i] == 1 {
                let has_unused = neighbors(x, y)
                    .iter()
                    .any(|&(nx, ny)| !used_edges.contains(&edge_key(i, idx(nx, ny))));
                if has_unused {
                    let p = walk((x, y), &mut used_edges, &degree);
                    if p.len() >= 2 {
                        paths.push(p);
                    }
                }
            }
        }
    }
    // 2) 剩余未访问边构成环或 junction 间连线
    for y in 0..height {
        for x in 0..width {
            let i = idx(x, y);
            if mask[i] != 1 {
                continue;
            }
            let has_unused = neighbors(x, y)
                .iter()
                .any(|&(nx, ny)| !used_edges.contains(&edge_key(i, idx(nx, ny))));
            if has_unused {
                let p = walk((x, y), &mut used_edges, &degree);
                if p.len() >= 2 {
                    paths.push(p);
                }
            }
        }
    }
    stitch_paths(paths)
}

/// 把共享端点且连接唯一（恰有两条边相交于该像素，即度为 2）的折线首尾拼接，
/// 避免骨架阶梯/像素级追踪把一条连续笔画拆成大量 2 点碎片。
fn stitch_paths(mut paths: Vec<Vec<Point>>) -> Vec<Vec<Point>> {
    use std::collections::HashMap;
    let key = |p: &Point| (p.x.round() as i64, p.y.round() as i64);
    loop {
        let mut ends: HashMap<(i64, i64), Vec<(usize, bool)>> = HashMap::new();
        for (i, path) in paths.iter().enumerate() {
            if path.len() < 2 {
                continue;
            }
            let first = key(&path[0]);
            let last = key(path.last().unwrap());
            if first == last {
                continue; // 闭合环不参与端点拼接
            }
            ends.entry(first).or_default().push((i, false));
            ends.entry(last).or_default().push((i, true));
        }
        let mut merged_any = false;
        for list in ends.values() {
            if list.len() != 2 || list[0].0 == list[1].0 {
                continue;
            }
            let (mut ia, a_last) = list[0];
            let (mut ib, b_last) = list[1];
            if ia > ib {
                std::mem::swap(&mut ia, &mut ib);
                let _ = a_last;
            }
            // 按方向把 b 接到 a 后面
            let a = paths[ia].clone();
            let b = paths[ib].clone();
            let joined = if !a_last && !b_last {
                // a.first == b.first：b 反向后接 a
                if a.last() == Some(&b[1]) {
                    None
                } else {
                    let mut out: Vec<Point> = b.iter().rev().cloned().collect();
                    out.extend(a.iter().skip(1).cloned());
                    Some(out)
                }
            } else {
                connect(a, b, a_last, b_last)
            };
            let Some(out) = joined else { continue };
            paths[ia] = out;
            paths.remove(ib);
            merged_any = true;
            break;
        }
        if !merged_any {
            break;
        }
    }
    paths
}

fn connect(a: Vec<Point>, b: Vec<Point>, a_last: bool, b_last: bool) -> Option<Vec<Point>> {
    let same = |p: &Point, q: &Point| (p.x - q.x).abs() < 1e-9 && (p.y - q.y).abs() < 1e-9;
    let (left, mut right) = if a_last {
        (a, b)
    } else {
        let mut r = a;
        r.reverse();
        (r, b)
    };
    if b_last {
        right.reverse();
    }
    // 现在 left 的末端应等于 right 的起点，否则尝试反向
    if !same(left.last().unwrap(), &right[0]) {
        right.reverse();
        if !same(left.last().unwrap(), &right[0]) {
            return None;
        }
    }
    let mut out = left;
    out.extend(right.into_iter().skip(1));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traces_l_shape_as_one_path() {
        let (w, h) = (8, 8);
        let mut mask = vec![0u8; w * h];
        for x in 1..6 {
            mask[2 * w + x] = 1;
        }
        for y in 2..6 {
            mask[y * w + 5] = 1;
        }
        let paths = trace_skeleton(&mask, w, h);
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].len(), 8);
    }

    #[test]
    fn traces_ring() {
        let (w, h) = (7, 7);
        let mut mask = vec![0u8; w * h];
        for x in 2..5 {
            mask[2 * w + x] = 1;
            mask[4 * w + x] = 1;
        }
        for y in 2..5 {
            mask[y * w + 2] = 1;
            mask[y * w + 4] = 1;
        }
        let paths = trace_skeleton(&mask, w, h);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].len() >= 8);
    }
}
