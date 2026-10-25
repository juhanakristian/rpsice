//! Net connectivity: union-find over wire segments and component pins.
//!
//! Connection rules:
//! - collinear wires with overlapping spans connect,
//! - perpendicular wires connect only if their crossing point is an
//!   endpoint of at least one of them (T-junctions connect, plain
//!   crossings do not),
//! - a pin connects to any wire segment containing its position (including
//!   mid-segment), and to any other pin at the same grid point,
//! - all ground-symbol pins are implicitly one net.

use std::collections::{HashMap, HashSet};

use super::{ComponentKind, GridPos, Schematic, Wire};

#[derive(Debug, Default)]
pub struct Net {
    pub wires: Vec<u64>,
    /// (component id, pin index).
    pub pins: Vec<(u64, usize)>,
    /// Label ids attached to this net.
    pub labels: Vec<u64>,
}

#[derive(Debug, Default)]
pub struct NetMap {
    pub nets: Vec<Net>,
    /// Points where wires join and a junction dot should be drawn.
    pub junctions: Vec<GridPos>,
    /// (component id, pin index, position) of pins on no wire and no other
    /// pin.
    pub unconnected_pins: Vec<(u64, usize, GridPos)>,
    /// Label names that join geometrically separate nets:
    /// (name as first typed, number of groups joined).
    pub merged_label_groups: Vec<(String, usize)>,
}

pub fn compute_nets(s: &Schematic) -> NetMap {
    let wires = s.wires();
    let labels = s.labels();
    let mut pins: Vec<(u64, usize, GridPos)> = Vec::new();
    for c in s.components() {
        for (i, p) in c.pin_positions().iter().enumerate() {
            pins.push((c.id, i, *p));
        }
    }

    let pin_item = |pi: usize| wires.len() + pi;
    let label_item = |li: usize| wires.len() + pins.len() + li;
    let mut uf = UnionFind::new(wires.len() + pins.len() + labels.len());

    // wire ↔ wire
    for i in 0..wires.len() {
        for j in (i + 1)..wires.len() {
            if wires_connect(&wires[i], &wires[j]) {
                uf.union(i, j);
            }
        }
    }
    // pin ↔ wire
    for (pi, &(_, _, pos)) in pins.iter().enumerate() {
        for (wi, w) in wires.iter().enumerate() {
            if w.contains_point(pos) {
                uf.union(pin_item(pi), wi);
            }
        }
    }
    // pin ↔ pin at the same grid point
    {
        let mut first_at: HashMap<GridPos, usize> = HashMap::new();
        for (pi, &(_, _, pos)) in pins.iter().enumerate() {
            match first_at.get(&pos) {
                Some(&first) => uf.union(pin_item(first), pin_item(pi)),
                None => {
                    first_at.insert(pos, pi);
                }
            }
        }
    }
    // all ground pins form one net
    {
        let mut first_ground = None;
        for (pi, &(cid, _, _)) in pins.iter().enumerate() {
            if s.component(cid)
                .is_some_and(|c| c.kind == ComponentKind::Ground)
            {
                match first_ground {
                    None => first_ground = Some(pi),
                    Some(first) => uf.union(pin_item(first), pin_item(pi)),
                }
            }
        }
    }
    // label ↔ wire / label ↔ pin at the label's anchor point
    let mut attached = vec![false; labels.len()];
    for (li, label) in labels.iter().enumerate() {
        for (wi, w) in wires.iter().enumerate() {
            if w.contains_point(label.pos) {
                uf.union(label_item(li), wi);
                attached[li] = true;
            }
        }
        for (pi, &(_, _, pos)) in pins.iter().enumerate() {
            if pos == label.pos {
                uf.union(label_item(li), pin_item(pi));
                attached[li] = true;
            }
        }
    }
    // Equal label names merge their nets (case-insensitive). Detached
    // labels are ignored until they touch a wire or pin.
    let mut merged_label_groups = Vec::new();
    {
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (li, label) in labels.iter().enumerate() {
            if attached[li] {
                by_name
                    .entry(label.name.to_ascii_lowercase())
                    .or_default()
                    .push(li);
            }
        }
        for indices in by_name.values() {
            if indices.len() < 2 {
                continue;
            }
            let mut roots: Vec<usize> = indices.iter().map(|&li| uf.find(label_item(li))).collect();
            roots.sort_unstable();
            roots.dedup();
            if roots.len() > 1 {
                let first = indices
                    .iter()
                    .map(|&li| &labels[li])
                    .min_by_key(|l| l.id)
                    .expect("non-empty");
                merged_label_groups.push((first.name.clone(), roots.len()));
            }
            let first = label_item(indices[0]);
            for &li in &indices[1..] {
                uf.union(first, label_item(li));
            }
        }
    }
    merged_label_groups.sort();

    // Group items into nets.
    let mut root_to_net: HashMap<usize, usize> = HashMap::new();
    let mut nets: Vec<Net> = Vec::new();
    let mut net_for = |uf: &mut UnionFind, item: usize, nets: &mut Vec<Net>| {
        let root = uf.find(item);
        *root_to_net.entry(root).or_insert_with(|| {
            nets.push(Net::default());
            nets.len() - 1
        })
    };
    for (wi, w) in wires.iter().enumerate() {
        let n = net_for(&mut uf, wi, &mut nets);
        nets[n].wires.push(w.id);
    }
    for (pi, &(cid, pidx, _)) in pins.iter().enumerate() {
        let n = net_for(&mut uf, pin_item(pi), &mut nets);
        nets[n].pins.push((cid, pidx));
    }
    for (li, label) in labels.iter().enumerate() {
        let n = net_for(&mut uf, label_item(li), &mut nets);
        nets[n].labels.push(label.id);
    }

    let unconnected_pins = nets
        .iter()
        .filter(|n| n.wires.is_empty() && n.pins.len() == 1)
        .map(|n| {
            let (cid, pidx) = n.pins[0];
            let pos = pins
                .iter()
                .find(|&&(c, i, _)| (c, i) == (cid, pidx))
                .map(|&(_, _, pos)| pos)
                .expect("pin position recorded");
            (cid, pidx, pos)
        })
        .collect();

    NetMap {
        nets,
        junctions: junction_points(wires),
        unconnected_pins,
        merged_label_groups,
    }
}

/// Net names index-aligned with `map.nets`: a label wins (as typed), the
/// ground net is `0`, and remaining nets get stable `net0`, `net1`, …
/// skipping names used by labels.
pub fn net_names(s: &Schematic, map: &NetMap) -> Vec<String> {
    let used: HashSet<String> = s
        .labels()
        .iter()
        .map(|l| l.name.to_ascii_lowercase())
        .collect();
    let mut names = vec![String::new(); map.nets.len()];
    let mut rest = Vec::new();

    for (i, net) in map.nets.iter().enumerate() {
        let is_ground = net.pins.iter().any(|&(cid, _)| {
            s.component(cid)
                .is_some_and(|c| c.kind == ComponentKind::Ground)
        });
        if is_ground {
            names[i] = "0".to_string();
        } else if let Some(label) = net
            .labels
            .iter()
            .filter_map(|&id| s.label(id))
            .min_by_key(|l| l.id)
        {
            names[i] = label.name.clone();
        } else if !net.wires.is_empty() || !net.pins.is_empty() {
            rest.push((i, net_point(s, net).unwrap_or((0, 0))));
        }
    }

    rest.sort_by_key(|&(i, key)| (key, i));
    let mut next = 0;
    for (i, _) in rest {
        loop {
            let candidate = format!("net{next}");
            next += 1;
            if !used.contains(&candidate) {
                names[i] = candidate;
                break;
            }
        }
    }
    names
}

/// Topmost-leftmost point in the net; used for stable auto names and for
/// placing operating-point annotations.
pub fn net_point(s: &Schematic, net: &Net) -> Option<GridPos> {
    let mut key: Option<GridPos> = None;
    let mut visit = |p: GridPos| {
        key = Some(match key {
            Some(k) if (k.1, k.0) <= (p.1, p.0) => k,
            _ => p,
        });
    };
    for &(cid, pidx) in &net.pins {
        if let Some(c) = s.component(cid)
            && let Some(&p) = c.pin_positions().get(pidx)
        {
            visit(p);
        }
    }
    for &wid in &net.wires {
        if let Some(w) = s.wire(wid) {
            visit(w.start);
            visit(w.end);
        }
    }
    key
}

/// Do two wire segments electrically connect? See module docs for the rules.
pub fn wires_connect(a: &Wire, b: &Wire) -> bool {
    use super::Orientation::*;
    match (a.orientation(), b.orientation()) {
        (Horizontal, Horizontal) => {
            a.start.1 == b.start.1 && ranges_overlap(a.start.0, a.end.0, b.start.0, b.end.0)
        }
        (Vertical, Vertical) => {
            a.start.0 == b.start.0 && ranges_overlap(a.start.1, a.end.1, b.start.1, b.end.1)
        }
        (Horizontal, Vertical) => cross_connects(a, b),
        (Vertical, Horizontal) => cross_connects(b, a),
    }
}

/// Perpendicular wires connect only when one's endpoint lies on the other.
fn cross_connects(h: &Wire, v: &Wire) -> bool {
    let crossing = (v.start.0, h.start.1);
    h.contains_point(crossing)
        && v.contains_point(crossing)
        && (h.is_endpoint(crossing) || v.is_endpoint(crossing))
}

fn ranges_overlap(a1: i32, a2: i32, b1: i32, b2: i32) -> bool {
    let (alo, ahi) = if a1 <= a2 { (a1, a2) } else { (a2, a1) };
    let (blo, bhi) = if b1 <= b2 { (b1, b2) } else { (b2, b1) };
    alo <= bhi && blo <= ahi
}

/// Junction-dot points: an endpoint of some wire where a connection to
/// another wire happens — a T (endpoint on another wire's interior) or a
/// meeting of 3+ wire endpoints. Plain crossings and simple two-wire
/// corners get no dot.
pub fn junction_points(wires: &[Wire]) -> Vec<GridPos> {
    let mut endpoint_count: HashMap<GridPos, usize> = HashMap::new();
    for w in wires {
        *endpoint_count.entry(w.start).or_default() += 1;
        *endpoint_count.entry(w.end).or_default() += 1;
    }
    let mut dots = HashSet::new();
    for (&p, &count) in &endpoint_count {
        if count >= 3 {
            dots.insert(p);
            continue;
        }
        let through = wires
            .iter()
            .any(|w| w.contains_point(p) && !w.is_endpoint(p));
        if through {
            dots.insert(p);
        }
    }
    dots.into_iter().collect()
}

struct UnionFind {
    parent: Vec<usize>,
    rank: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
            rank: vec![0; n],
        }
    }

    fn find(&mut self, x: usize) -> usize {
        if self.parent[x] != x {
            self.parent[x] = self.find(self.parent[x]);
        }
        self.parent[x]
    }

    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return;
        }
        match self.rank[ra].cmp(&self.rank[rb]) {
            std::cmp::Ordering::Less => self.parent[ra] = rb,
            std::cmp::Ordering::Greater => self.parent[rb] = ra,
            std::cmp::Ordering::Equal => {
                self.parent[rb] = ra;
                self.rank[ra] += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::ComponentKind;

    fn wire(s: &mut Schematic, a: GridPos, b: GridPos) {
        assert!(s.add_wire(a, b).is_some(), "wire {a:?}-{b:?} rejected");
    }

    /// A voltage divider on three nets (in / out / ground), with the two
    /// grounds joined only implicitly via their symbols.
    fn divider() -> Schematic {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::VoltageSource, (0, 0)); // pins (0,-3) (0,3)
        s.add_component(ComponentKind::Resistor, (10, -8)); // pins (7,-8) (13,-8)
        s.add_component(ComponentKind::Resistor, (10, 8)); // pins (7,8) (13,8)
        s.add_component(ComponentKind::Ground, (0, 8)); // pin (0,8)
        s.add_component(ComponentKind::Ground, (7, 12)); // pin (7,12)
        wire(&mut s, (0, -3), (0, -8)); // V+ up
        wire(&mut s, (0, -8), (7, -8)); // to R1 left      → net "in"
        wire(&mut s, (13, -8), (20, -8));
        wire(&mut s, (20, -8), (20, 8));
        wire(&mut s, (20, 8), (13, 8)); // R1 right → R2 right → net "out"
        wire(&mut s, (0, 3), (0, 8)); // V− to G1        → net "gnd"
        wire(&mut s, (7, 8), (7, 12)); // R2 left to G2   → net "gnd"
        s
    }

    #[test]
    fn voltage_divider_has_exactly_three_nets() {
        let map = compute_nets(&divider());
        assert_eq!(map.nets.len(), 3, "nets: {:?}", map.nets);
        assert!(map.unconnected_pins.is_empty());
        // All corners are plain two-wire corners: no junction dots.
        assert!(map.junctions.is_empty());
        // The ground net joins 4 pins (V−, R2 left, both grounds).
        let gnd = map
            .nets
            .iter()
            .find(|n| n.pins.len() == 4)
            .expect("a 4-pin ground net");
        assert_eq!(gnd.wires.len(), 2);
    }

    #[test]
    fn perpendicular_crossing_without_endpoint_is_not_connected() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (10, 0));
        wire(&mut s, (5, -5), (5, 5));
        let map = compute_nets(&s);
        assert_eq!(map.nets.len(), 2);
        assert!(map.junctions.is_empty());
    }

    #[test]
    fn t_junction_connects_and_gets_a_dot() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (10, 0));
        wire(&mut s, (5, 0), (5, 5));
        let map = compute_nets(&s);
        assert_eq!(map.nets.len(), 1);
        assert_eq!(map.junctions, vec![(5, 0)]);
    }

    #[test]
    fn collinear_overlap_connects() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (10, 0));
        wire(&mut s, (5, 0), (15, 0));
        assert_eq!(compute_nets(&s).nets.len(), 1);
    }

    #[test]
    fn plain_corner_connects_without_dot() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (5, 0));
        wire(&mut s, (5, 0), (5, 5));
        let map = compute_nets(&s);
        assert_eq!(map.nets.len(), 1);
        assert!(map.junctions.is_empty());
    }

    #[test]
    fn three_wire_endpoints_get_a_dot() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (5, 0));
        wire(&mut s, (5, 0), (10, 0));
        wire(&mut s, (5, 0), (5, 5));
        assert_eq!(compute_nets(&s).junctions, vec![(5, 0)]);
    }

    #[test]
    fn pin_mid_wire_connects() {
        let mut s = Schematic::new();
        let r = s.add_component(ComponentKind::Resistor, (8, 0)); // left pin (5,0)
        wire(&mut s, (0, 0), (10, 0)); // passes through (5,0)
        let map = compute_nets(&s);
        // One net containing the wire and the left pin; right pin is alone.
        assert_eq!(map.nets.len(), 2);
        assert_eq!(map.unconnected_pins.len(), 1);
        assert_eq!(map.unconnected_pins[0].0, r);
        assert_eq!(map.unconnected_pins[0].2, (11, 0));
    }

    #[test]
    fn pins_touching_without_wire_connect() {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::Resistor, (3, 0)); // right pin (6,0)
        s.add_component(ComponentKind::Resistor, (9, 0)); // left pin (6,0)
        let map = compute_nets(&s);
        // Shared-point net + the two outer pins alone.
        assert_eq!(map.nets.len(), 3);
        assert_eq!(map.unconnected_pins.len(), 2);
    }

    #[test]
    fn dangling_wire_end_is_not_a_junction() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (10, 0));
        let map = compute_nets(&s);
        assert_eq!(map.nets.len(), 1);
        assert!(map.junctions.is_empty());
    }

    #[test]
    fn label_on_wire_midpoint_attaches() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (10, 0));
        let id = s.add_label("out", (5, 0));
        let map = compute_nets(&s);
        assert_eq!(map.nets.len(), 1);
        assert_eq!(map.nets[0].labels, vec![id]);
    }

    #[test]
    fn label_at_pin_attaches() {
        let mut s = Schematic::new();
        let r = s.add_component(ComponentKind::Resistor, (0, 0)); // pins (-3,0),(3,0)
        let id = s.add_label("in", (-3, 0));
        let map = compute_nets(&s);
        let net = map
            .nets
            .iter()
            .find(|n| n.labels == vec![id])
            .expect("label net");
        assert!(
            net.pins.iter().any(|&(cid, pidx)| cid == r && pidx == 0),
            "{:?}",
            net.pins
        );
    }

    #[test]
    fn equal_labels_merge_case_insensitively() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (5, 0));
        wire(&mut s, (0, 10), (5, 10));
        s.add_label("OUT", (2, 0));
        s.add_label("out", (2, 10));
        let map = compute_nets(&s);
        assert_eq!(map.nets.len(), 1);
        assert_eq!(map.merged_label_groups, vec![("OUT".to_string(), 2)]);
        assert_eq!(net_names(&s, &map), vec!["OUT".to_string()]);
    }

    #[test]
    fn detached_labels_are_ignored_and_get_no_auto_name() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (5, 0));
        s.add_label("a", (50, 50));
        s.add_label("a", (60, 60));
        let map = compute_nets(&s);
        assert_eq!(map.nets.len(), 3, "wire net + two detached labels");
        assert!(map.merged_label_groups.is_empty());
        let names = net_names(&s, &map);
        let wire_net = map.nets.iter().position(|n| !n.wires.is_empty()).unwrap();
        assert_eq!(names[wire_net], "net0");
        assert_eq!(names.iter().filter(|n| *n == "a").count(), 2);
        assert!(!names.contains(&"net1".to_string()));
    }

    #[test]
    fn auto_names_skip_label_names() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (5, 0));
        wire(&mut s, (0, 10), (5, 10));
        s.add_label("net0", (2, 0));
        let map = compute_nets(&s);
        // First wire's net is labelled `net0`; the second must skip it.
        assert_eq!(net_names(&s, &map), vec!["net0", "net1"]);
    }

    #[test]
    fn ground_name_beats_a_label() {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::Ground, (0, 0));
        wire(&mut s, (0, 0), (5, 0));
        s.add_label("gnd", (2, 0));
        let map = compute_nets(&s);
        assert_eq!(map.nets.len(), 1);
        assert_eq!(net_names(&s, &map), vec!["0".to_string()]);
    }

    #[test]
    fn move_label_reattaches_to_another_wire() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (5, 0));
        wire(&mut s, (0, 10), (5, 10));
        let id = s.add_label("out", (2, 0));
        assert!(s.move_label(id, (2, 10)));
        let map = compute_nets(&s);
        let net = map
            .nets
            .iter()
            .find(|n| n.labels.contains(&id))
            .expect("label net");
        assert_eq!(net.wires.len(), 1);
        assert_eq!(s.wire(net.wires[0]).unwrap().start.1, 10);
    }

    #[test]
    fn add_wire_rejects_bad_spans() {
        let mut s = Schematic::new();
        assert!(s.add_wire((1, 1), (1, 1)).is_none(), "zero length");
        assert!(s.add_wire((0, 0), (2, 2)).is_none(), "diagonal");
        assert!(s.add_wire((0, 0), (5, 0)).is_some());
        assert!(s.add_wire((5, 0), (0, 0)).is_none(), "duplicate span");
        assert_eq!(s.wires().len(), 1);
    }
}
