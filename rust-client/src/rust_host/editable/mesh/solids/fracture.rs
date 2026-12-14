//! Voronoi cells are intersections of the original solid with half spaces.
//! Keep the bisector's neighbor on every cut face until groups are merged.
use super::*;
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_SITES: usize = 256;
const MAX_VISITS: usize = 8_000_000;

fn seed() -> impl FnMut() -> f64 {
    static SERIAL: AtomicU64 = AtomicU64::new(1);
    let mut value = SERIAL
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_mul(0x9e3779b97f4a7c15);
    move || {
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        ((value >> 11) as f64 / 9007199254740992.) - 0.5
    }
}
pub(super) fn sites(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<MultiValue> {
    let part = Input::from_arg(ctx, &args)?;
    let opts = options(args.get(1))?;
    let (origin, radius) = match (option(opts, "Origin")?, option(opts, "Radius")?) {
        (Value::Nil, Value::Nil) => ([0.; 3], None),
        (Value::Nil, _) | (_, Value::Nil) => {
            return Err(err("Origin and Radius must be supplied together"))
        }
        (v, r) => {
            let radius = number(Some(&r))?;
            if !(1e-5..=1e6).contains(&radius) {
                return Err(err("Invalid fragment radius"));
            }
            let origin = transform(
                &movement::inverse(&part.cf),
                point(Some(&v))?.map(f64::from),
            );
            (origin, Some(radius))
        }
    };
    let half = mul(part.size, 0.5);
    let size = part.size;
    let mut spacing = match option(opts, "SiteSpacing")? {
        Value::Nil => radius.map_or_else(|| size.into_iter().fold(0., f64::max) / 4., |r| r * 0.55),
        n => number(Some(&n))?,
    };
    if spacing < 1e-6 || spacing > 1e7 {
        return Err(err("Invalid SiteSpacing"));
    }
    let mut low = mul(half, -1.);
    let mut high = half;
    if let Some(r) = radius {
        for i in 0..3 {
            low[i] = low[i].max(origin[i] - r - spacing);
            high[i] = high[i].min(origin[i] + r + spacing);
        }
    }
    let outer = lua.create_table()?;
    let result = lua.create_table()?;
    if radius.is_some() {
        result.raw_push(outer.clone())?;
    }
    let span = sub(high, low);
    if span.iter().any(|v| *v <= 0.) {
        outer.raw_push(vector64(part.cf.position))?;
        return Ok(MultiValue::from_vec(vec![Value::Table(result)]));
    }
    let counts = loop {
        let dims = span.map(|v| (v / spacing).round().clamp(1., 257.) as usize);
        if dims.iter().product::<usize>() <= MAX_SITES - 2 {
            break dims;
        }
        spacing *= 1.15;
    };
    let mut random = seed();
    let mut occupied = HashSet::new();
    let mut inner = 0;
    for i in 0..counts[0] {
        for j in 0..counts[1] {
            for k in 0..counts[2] {
                let pos = std::array::from_fn(|axis| {
                    let cell = span[axis] / counts[axis] as f64;
                    low[axis] + cell * ([i, j, k][axis] as f64 + 0.5 + 0.6 * random())
                });
                let wp = transform(&part.cf, pos).map(|v| v as f32 as f64);
                if !occupied.insert(key(wp)) {
                    continue;
                }
                if radius.is_some_and(|r| length(sub(pos, origin)) > r) {
                    outer.raw_push(vector64(wp))?;
                } else {
                    result.raw_push(vector64(wp))?;
                    inner += 1;
                }
            }
        }
    }
    if let Some(radius) = radius {
        if inner == 0 {
            let nearest = std::array::from_fn(|i| origin[i].clamp(-half[i], half[i]));
            if length(sub(nearest, origin)) <= radius {
                result.raw_push(vector64(transform(&part.cf, nearest)))?;
            }
        }
        if outer.raw_len() == 0 {
            // If the localized sphere contains the whole part, there is no
            // exterior group to return.
            result.raw_remove(1)?;
        }
    }
    Ok(MultiValue::from_vec(vec![Value::Table(result)]))
}

struct Patch {
    points: Polygon,
    opp: Option<usize>,
}
fn simplify(points: &mut Polygon) {
    points.dedup_by(|a, b| length(sub(*a, *b)) < EPS);
    if points.len() > 1 && length(sub(points[0], *points.last().unwrap())) < EPS {
        points.pop();
    }
    let mut i = 0;
    while i < points.len() && points.len() >= 3 {
        let before = points[(i + points.len() - 1) % points.len()];
        let p = points[i];
        let after = points[(i + 1) % points.len()];
        if length(cross(sub(before, p), sub(after, p))) < EPS * length(sub(after, before)) {
            points.remove(i);
        } else {
            i += 1;
        }
    }
}
fn cap(mut points: Polygon, axis: V) -> Polygon {
    let center = mul(
        points.iter().copied().fold([0.; 3], add),
        1. / points.len() as f64,
    );
    let basis = if axis[0].abs() < 0.9 {
        [1., 0., 0.]
    } else {
        [0., 1., 0.]
    };
    let u = unit(cross(axis, basis));
    let v = cross(axis, u);
    let angle = |p: V| {
        let d = sub(p, center);
        dot(d, v).atan2(dot(d, u))
    };
    points.sort_by(|a, b| angle(*a).total_cmp(&angle(*b)));
    simplify(&mut points);
    points
}
fn split(
    cell: &mut Vec<Patch>,
    axis: V,
    offset: f64,
    other: usize,
    work: &mut usize,
) -> Result<()> {
    let mut inside = false;
    let mut outside = false;
    for patch in cell.iter() {
        *work += patch.points.len();
        if *work > MAX_VISITS {
            return Err(err("Fragment operation exceeds work budget"));
        }
        for p in &patch.points {
            let d = dot(*p, axis) - offset;
            inside |= d < -EPS;
            outside |= d > EPS;
        }
    }
    if !outside {
        return Ok(());
    }
    if !inside {
        cell.clear();
        return Ok(());
    }

    let mut rim = HashMap::new();
    cell.retain_mut(|face| {
        let mut next = Vec::with_capacity(face.points.len() + 1);
        let mut a = *face.points.last().unwrap();
        let mut da = dot(a, axis) - offset;
        for &b in &face.points {
            let db = dot(b, axis) - offset;
            if (da > EPS && db < -EPS) || (da < -EPS && db > EPS) {
                let cut = add(a, mul(sub(b, a), da / (da - db)));
                rim.insert(key(cut), cut);
                next.push(cut);
            }
            if db.abs() <= EPS {
                rim.insert(key(b), b);
            }
            if db <= EPS {
                next.push(b);
            }
            a = b;
            da = db;
        }
        simplify(&mut next);
        face.points = next;
        face.points.len() >= 3
    });
    if rim.len() >= 3 {
        let points = cap(rim.into_values().collect(), axis);
        if points.len() >= 3 {
            cell.push(Patch {
                points,
                opp: Some(other),
            })
        }
    }
    Ok(())
}
fn cell(
    surface: &Surface,
    sites: &[(usize, V)],
    index: usize,
    work: &mut usize,
) -> Result<Vec<Patch>> {
    let center = sites[index].1;
    let mut patches = surface
        .iter()
        .filter(|poly| poly.len() >= 3)
        .map(|p| Patch {
            points: p.clone(),
            opp: None,
        })
        .collect::<Vec<_>>();
    let mut planes = Vec::new();
    for (i, (_, q)) in sites.iter().enumerate() {
        if i == index {
            continue;
        }
        let axis = sub(*q, center);
        let distance = length(axis);
        if distance < EPS {
            return Err(err("Fragment sites must be distinct"));
        }
        let n = mul(axis, 1. / distance);
        planes.push((i, n, dot(center, n) + distance * 0.5, distance));
    }
    planes.sort_by(|a, b| a.3.total_cmp(&b.3));
    for (i, axis, offset, _) in planes {
        split(&mut patches, axis, offset, i, work)?;
        if patches.is_empty() {
            break;
        }
    }
    Ok(patches)
}

pub(super) fn pieces(
    surface: &Surface,
    sites: &[(usize, V)],
    split_apart: bool,
) -> Result<Vec<(usize, Surface)>> {
    let mut work = 0;
    if surface.len().saturating_mul(sites.len()) > 150000 {
        return Err(err("Too many faces for fragment count"));
    }
    let mut cells = Vec::new();
    let mut adjacent = vec![Vec::new(); sites.len()];
    for i in 0..sites.len() {
        let mut poly = cell(surface, sites, i, &mut work)?;
        poly.retain(|face| {
            if let Some(j) = face.opp.filter(|&j| sites[j].0 == sites[i].0) {
                adjacent[i].push(j);
                adjacent[j].push(i);
                false
            } else {
                true
            }
        });
        cells.push(poly);
    }
    let mut result = Vec::new();
    let mut seen = vec![false; sites.len()];
    for (i, &(group, _)) in sites.iter().enumerate() {
        if seen[i] {
            continue;
        }
        let mut surface = Vec::new();
        let mut stack = vec![i];
        if !split_apart {
            stack.extend((i + 1..sites.len()).filter(|&j| sites[j].0 == group));
        }
        while let Some(j) = stack.pop() {
            if std::mem::replace(&mut seen[j], true) {
                continue;
            }
            surface.extend(cells[j].drain(..).map(|face| face.points));
            stack.extend(adjacent[j].iter().copied());
        }
        if !surface.is_empty() {
            result.push((group, surface));
        }
    }
    Ok(result)
}

fn parse(sites: &Table, inverse: &CFrameValue) -> Result<Vec<(usize, V)>> {
    let mut all = Vec::new();
    if sites.raw_len() > MAX_SITES {
        return Err(err("Too many fragment sites"));
    }
    let mut add = |group: usize, v: Value| -> Result<()> {
        let position = transform(inverse, point(Some(&v))?.map(f64::from));
        if all.len() >= MAX_SITES || position.iter().any(|v| v.abs() > 1e9) {
            return Err(err("Fragment sites out of bounds"));
        }
        all.push((group, position));
        Ok(())
    };
    for i in 1..=sites.raw_len() {
        match sites.raw_get::<Value>(i)? {
            Value::Table(group) => {
                if group.raw_len() == 0 || group.raw_len() > MAX_SITES {
                    return Err(err("Expected non-empty fragment group"));
                }
                for row in group.sequence_values::<Value>() {
                    add(i, row?)?;
                }
            }
            v => add(i, v)?,
        }
    }
    if all.is_empty() {
        return Err(err("Expected at least one site"));
    }
    Ok(all)
}

pub(super) fn fragment(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<MultiValue> {
    let input = Input::from_arg(ctx, &args)?;
    let sites = parse(table(args.get(1))?, &movement::inverse(&input.cf))?;
    let opts = options(args.get(2))?;
    let split = match option(opts, "SplitApart")? {
        Value::Nil => true,
        Value::Boolean(v) => v,
        _ => return Err(err("Expected a boolean for SplitApart")),
    };
    let mut counts = BTreeMap::new();
    for &(id, _) in &sites {
        *counts.entry(id).or_insert(0usize) += 1;
    }
    let jagged = counts.len() != sites.len();
    let groups = pieces(&input.surface(ctx)?, &sites, split)?;
    let mut created = Vec::<String>::new();
    let result = (|| {
        let out = lua.create_table_with_capacity(groups.len(), 0)?;
        for (index, surface) in groups {
            let part = bake_surface(
                lua,
                ctx,
                Some(&input),
                surface,
                opts,
                jagged && counts[&index] == 1,
            )?;
            if let Some(id) = world::instance_id(&part) {
                created.push(id);
            }
            let row = lua.create_table_with_capacity(0, 2)?;
            row.raw_set("Instance", part)?;
            row.raw_set("Index", index)?;
            out.raw_push(row)?;
        }
        Ok(MultiValue::from_vec(vec![Value::Table(out)]))
    })();
    if result.is_err() {
        for id in created {
            let _ = world::destroy_instance(lua, ctx, &id);
        }
    }
    result
}
