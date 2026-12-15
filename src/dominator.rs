//! Pure Tarjan SCC and Cooper-Harvey-Kennedy immediate dominator tree.

use std::collections::{BTreeMap, BTreeSet};

/// Deterministic Tarjan's SCC over adjacency lists (`nodes` sorted).
/// Returns all strongly connected components with `len > 1` (or self-loops).
pub fn tarjan_sccs(
    nodes: &BTreeSet<String>,
    adj: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<Vec<String>> {
    struct State<'a> {
        adj: &'a BTreeMap<String, BTreeSet<String>>,
        index: usize,
        indices: BTreeMap<String, usize>,
        lowlink: BTreeMap<String, usize>,
        on_stack: BTreeSet<String>,
        stack: Vec<String>,
        sccs: Vec<Vec<String>>,
    }

    fn strongconnect(v: &str, st: &mut State<'_>) {
        let v_idx = st.index;
        st.indices.insert(v.to_string(), v_idx);
        st.lowlink.insert(v.to_string(), v_idx);
        st.index += 1;
        st.stack.push(v.to_string());
        st.on_stack.insert(v.to_string());

        if let Some(neighbors) = st.adj.get(v) {
            for w in neighbors {
                if !st.indices.contains_key(w) {
                    strongconnect(w, st);
                    let w_low = st.lowlink[w];
                    if let Some(v_low) = st.lowlink.get_mut(v) {
                        *v_low = (*v_low).min(w_low);
                    }
                } else if st.on_stack.contains(w) {
                    let w_idx = st.indices[w];
                    if let Some(v_low) = st.lowlink.get_mut(v) {
                        *v_low = (*v_low).min(w_idx);
                    }
                }
            }
        }

        if st.lowlink[v] == st.indices[v] {
            let mut comp = Vec::new();
            while let Some(w) = st.stack.pop() {
                st.on_stack.remove(&w);
                let done = w == v;
                comp.push(w);
                if done {
                    break;
                }
            }
            comp.sort();
            if comp.len() > 1 {
                st.sccs.push(comp);
            }
        }
    }

    let mut st = State {
        adj,
        index: 0,
        indices: BTreeMap::new(),
        lowlink: BTreeMap::new(),
        on_stack: BTreeSet::new(),
        stack: Vec::new(),
        sccs: Vec::new(),
    };

    for node in nodes {
        if !st.indices.contains_key(node) {
            strongconnect(node, &mut st);
        }
    }
    st.sccs.sort();
    st.sccs
}

/// Cooper-Harvey-Kennedy iterative dominator algorithm from `root`.
/// Returns `idom: child -> immediate dominator` for every reachable node except `root`.
pub fn immediate_dominators(
    root: &str,
    adj: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, String> {
    let mut visited = BTreeSet::new();
    let mut postorder = Vec::new();

    fn dfs(
        u: &str,
        adj: &BTreeMap<String, BTreeSet<String>>,
        visited: &mut BTreeSet<String>,
        postorder: &mut Vec<String>,
    ) {
        visited.insert(u.to_string());
        if let Some(nexts) = adj.get(u) {
            for v in nexts {
                if !visited.contains(v) {
                    dfs(v, adj, visited, postorder);
                }
            }
        }
        postorder.push(u.to_string());
    }

    dfs(root, adj, &mut visited, &mut postorder);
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
}
