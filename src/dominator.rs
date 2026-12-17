//! Pure Tarjan SCC and Cooper-Harvey-Kennedy immediate dominator tree.

use std::collections::{BTreeMap, BTreeSet};

/// Deterministic Tarjan's SCC over adjacency lists (`nodes` sorted).
/// Returns all strongly connected components with `len > 1` (or self-loops).
pub fn tarjan_sccs(
    nodes: &BTreeSet<String>,
    adj: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<Vec<String>> {
    let mut all_nodes: BTreeSet<&str> = nodes.iter().map(String::as_str).collect();
    for (u, vs) in adj {
        all_nodes.insert(u.as_str());
        for v in vs {
            all_nodes.insert(v.as_str());
        }
    }
    let node_list: Vec<&str> = all_nodes.into_iter().collect();
    let n = node_list.len();
    let idx_of: BTreeMap<&str, usize> = node_list
        .iter()
        .enumerate()
        .map(|(i, &name)| (name, i))
        .collect();
    let mut adj_idx: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (u, vs) in adj {
        if let Some(&u_idx) = idx_of.get(u.as_str()) {
            adj_idx[u_idx] = vs
                .iter()
                .filter_map(|v| idx_of.get(v.as_str()).copied())
                .collect();
        }
    }

    let mut index = 0usize;
    let mut indices: Vec<Option<usize>> = vec![None; n];
    let mut lowlink: Vec<usize> = vec![0; n];
    let mut on_stack: Vec<bool> = vec![false; n];
    let mut tarjan_stack: Vec<usize> = Vec::new();
    let mut call_stack: Vec<(usize, usize)> = Vec::new();
    let mut sccs: Vec<Vec<String>> = Vec::new();

    for start in nodes
        .iter()
        .filter_map(|name| idx_of.get(name.as_str()).copied())
    {
        if indices[start].is_some() {
            continue;
        }
        indices[start] = Some(index);
        lowlink[start] = index;
        index += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, 0));

        while let Some(&(v, next_edge)) = call_stack.last() {
            if next_edge < adj_idx[v].len() {
                let w = adj_idx[v][next_edge];
                call_stack.last_mut().expect("frame").1 += 1;
                if indices[w].is_none() {
                    indices[w] = Some(index);
                    lowlink[w] = index;
                    index += 1;
                    tarjan_stack.push(w);
                    on_stack[w] = true;
                    call_stack.push((w, 0));
                } else if on_stack[w] {
                    lowlink[v] = lowlink[v].min(indices[w].expect("indexed"));
                }
            } else {
                call_stack.pop();
                if lowlink[v] == indices[v].expect("indexed") {
                    let mut comp = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        comp.push(node_list[w].to_string());
                        if w == v {
                            break;
                        }
                    }
                    comp.sort();
                    if comp.len() > 1 {
                        sccs.push(comp);
                    }
                }
                if let Some(&(parent, _)) = call_stack.last() {
                    lowlink[parent] = lowlink[parent].min(lowlink[v]);
                }
            }
        }
    }

    sccs.sort();
    sccs
}

/// Cooper-Harvey-Kennedy iterative dominator algorithm from `root`.
/// Returns `idom: child -> immediate dominator` for every reachable node except `root`.
pub fn immediate_dominators(
    root: &str,
    adj: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, String> {
    let mut visited = BTreeSet::new();
    let mut postorder = Vec::new();
    let mut dfs_stack: Vec<(&str, Vec<&str>, usize)> = Vec::new();

    visited.insert(root);
    let root_nexts = adj
        .get(root)
        .map(|s| s.iter().map(String::as_str).collect())
        .unwrap_or_default();
    dfs_stack.push((root, root_nexts, 0));

    while let Some(frame) = dfs_stack.last_mut() {
        let mut pushed_child: Option<&str> = None;
        while frame.2 < frame.1.len() {
            let v = frame.1[frame.2];
            frame.2 += 1;
            if visited.insert(v) {
                pushed_child = Some(v);
                break;
            }
        }
        if let Some(child) = pushed_child {
            let nexts = adj
                .get(child)
                .map(|s| s.iter().map(String::as_str).collect())
                .unwrap_or_default();
            dfs_stack.push((child, nexts, 0));
        } else {
            let (u, _, _) = dfs_stack.pop().expect("frame");
            postorder.push(u.to_string());
        }
    }
    let rpo: Vec<String> = postorder.into_iter().rev().collect();
    let n = rpo.len();
    let mut idx_of: BTreeMap<String, usize> = BTreeMap::new();
    for (i, name) in rpo.iter().enumerate() {
        idx_of.insert(name.clone(), i);
    }

    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (u_idx, u) in rpo.iter().enumerate() {
        if let Some(nexts) = adj.get(u) {
            for v in nexts {
                if let Some(&v_idx) = idx_of.get(v) {
                    preds[v_idx].push(u_idx);
                }
            }
        }
    }

    let mut idom: Vec<Option<usize>> = vec![None; n];
    idom[0] = Some(0);

    fn intersect(mut b1: usize, mut b2: usize, idom: &[Option<usize>]) -> usize {
        while b1 != b2 {
            while b1 > b2 {
                b1 = idom[b1].unwrap_or(0);
            }
            while b2 > b1 {
                b2 = idom[b2].unwrap_or(0);
            }
        }
        b1
    }

    let mut changed = true;
    while changed {
        changed = false;
        for b in 1..n {
            let mut new_idom: Option<usize> = None;
            for &p in &preds[b] {
                if idom[p].is_some() {
                    new_idom = Some(match new_idom {
                        None => p,
                        Some(cur) => intersect(p, cur, &idom),
                    });
                }
            }
            if new_idom.is_some() && idom[b] != new_idom {
                idom[b] = new_idom;
                changed = true;
            }
        }
    }

    let mut result = BTreeMap::new();
    for i in 1..n {
        if let Some(d) = idom[i] {
            result.insert(rpo[i].clone(), rpo[d].clone());
        }
    }
    result
}

/// Check if `ancestor` dominates `node` using the immediate dominator map.
pub fn dominates(root: &str, idom: &BTreeMap<String, String>, ancestor: &str, node: &str) -> bool {
    if ancestor == node {
        return true;
    }
    let mut cur = node;
    while cur != root {
        let Some(parent) = idom.get(cur) else {
            return false;
        };
        if parent == ancestor {
            return true;
        }
        if parent == cur {
            return false;
        }
        cur = parent;
    }
    ancestor == root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sccs_and_dominators() {
        let nodes: BTreeSet<String> = ["A", "B", "C", "D"]
            .into_iter()
            .map(str::to_string)
            .collect();
        let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        adj.entry("A".into()).or_default().insert("B".into());
        adj.entry("A".into()).or_default().insert("C".into());
        adj.entry("B".into()).or_default().insert("D".into());
        adj.entry("C".into()).or_default().insert("D".into());
        adj.entry("D".into()).or_default().insert("B".into());

        let sccs = tarjan_sccs(&nodes, &adj);
        assert_eq!(sccs, vec![vec!["B".to_string(), "D".to_string()]]);

        let idom = immediate_dominators("A", &adj);
        assert_eq!(idom.get("B").map(String::as_str), Some("A"));
        assert_eq!(idom.get("C").map(String::as_str), Some("A"));
        assert_eq!(idom.get("D").map(String::as_str), Some("A"));
        assert!(dominates("A", &idom, "A", "D"));
    }

    #[test]
    fn test_10000_node_chain_does_not_overflow_stack() {
        let n = 10_000usize;
        let mut nodes = BTreeSet::new();
        let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for i in 0..n {
            let cur = format!("node_{i:05}");
            nodes.insert(cur.clone());
            if i + 1 < n {
                adj.entry(cur)
                    .or_default()
                    .insert(format!("node_{:05}", i + 1));
            }
        }
        let sccs = tarjan_sccs(&nodes, &adj);
        assert!(sccs.is_empty());
        let idom = immediate_dominators("node_00000", &adj);
        assert_eq!(idom.len(), n - 1);
        assert_eq!(
            idom.get("node_09999").map(String::as_str),
            Some("node_09998")
        );
    }
}
