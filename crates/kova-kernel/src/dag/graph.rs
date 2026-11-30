use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// Validates a directed dependency graph and produces parallel execution layers (Kahn's algorithm).
///
/// Each edge `(from, to)` means `to` depends on `from` (`from` must execute before `to`).
/// On cycle detection, returns `Err(shortest_cycle)` containing the shortest cycle path
/// (e.g., `["a", "b", "c", "a"]`).
pub fn topological_layers(
    nodes: &[String],
    edges: &[(String, String)],
) -> Result<Vec<Vec<String>>, Vec<String>> {
    let mut node_set: BTreeSet<String> = nodes.iter().cloned().collect();
    for (from, to) in edges {
        node_set.insert(from.clone());
        node_set.insert(to.clone());
    }

    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
    for n in &node_set {
        adj.entry(n.clone()).or_default();
        in_degree.entry(n.clone()).or_insert(0);
    }

    let mut unique_edges: BTreeSet<(String, String)> = BTreeSet::new();
    for (from, to) in edges {
        if unique_edges.insert((from.clone(), to.clone())) {
            adj.entry(from.clone()).or_default().push(to.clone());
            *in_degree.entry(to.clone()).or_insert(0) += 1;
        }
    }

    let mut current_layer: Vec<String> = in_degree
        .iter()
        .filter_map(|(n, &deg)| if deg == 0 { Some(n.clone()) } else { None })
        .collect();

    let mut layers = Vec::new();
    let mut visited = 0usize;

    while !current_layer.is_empty() {
        current_layer.sort();
        visited += current_layer.len();
        let mut next_layer = Vec::new();

        for node in &current_layer {
            if let Some(neighbors) = adj.get(node) {
                for nxt in neighbors {
                    if let Some(deg) = in_degree.get_mut(nxt) {
                        *deg -= 1;
                        if *deg == 0 {
                            next_layer.push(nxt.clone());
                        }
                    }
                }
            }
        }

        layers.push(current_layer);
        current_layer = next_layer;
    }

    if visited == node_set.len() {
        return Ok(layers);
    }

    // Graph has at least one cycle: compute the shortest cycle across remaining nodes using BFS.
    let remaining: BTreeSet<String> = in_degree
        .into_iter()
        .filter_map(|(n, deg)| if deg > 0 { Some(n) } else { None })
        .collect();

    let mut shortest: Option<Vec<String>> = None;
    for start in &remaining {
        if let Some(cycle) = bfs_shortest_cycle(start, &adj, &remaining) {
            let is_shorter = match &shortest {
                None => true,
                Some(best) => cycle.len() < best.len(),
            };
            if is_shorter {
                shortest = Some(cycle);
            }
        }
    }

    Err(shortest.unwrap_or_else(|| remaining.into_iter().collect()))
}

/// Computes reverse topological layers so dependents stop strictly before their dependencies.
pub fn reverse_topological_layers(
    nodes: &[String],
    edges: &[(String, String)],
) -> Result<Vec<Vec<String>>, Vec<String>> {
    let mut layers = topological_layers(nodes, edges)?;
    layers.reverse();
    Ok(layers)
}

fn bfs_shortest_cycle(
    start: &str,
    adj: &BTreeMap<String, Vec<String>>,
    allowed: &BTreeSet<String>,
) -> Option<Vec<String>> {
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut parent: HashMap<String, String> = HashMap::new();
    let mut visited: BTreeSet<String> = BTreeSet::new();

    if let Some(neighbors) = adj.get(start) {
        for nxt in neighbors {
            if nxt == start {
                return Some(vec![start.to_string(), start.to_string()]);
            }
            if allowed.contains(nxt) && visited.insert(nxt.clone()) {
                parent.insert(nxt.clone(), start.to_string());
                queue.push_back(nxt.clone());
            }
        }
    }

    while let Some(curr) = queue.pop_front() {
        if let Some(neighbors) = adj.get(&curr) {
            for nxt in neighbors {
                if nxt == start {
                    let mut path = vec![start.to_string()];
                    let mut trace = curr.clone();
                    while trace != start {
                        path.push(trace.clone());
                        trace = parent.get(&trace)?.clone();
                    }
                    path.push(start.to_string());
                    path.reverse();
                    return Some(path);
                }
                if allowed.contains(nxt) && visited.insert(nxt.clone()) {
                    parent.insert(nxt.clone(), curr.clone());
                    queue.push_back(nxt.clone());
                }
            }
        }
    }

    None
}
