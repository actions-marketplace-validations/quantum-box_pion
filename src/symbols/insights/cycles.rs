//! Collapse mutual dependencies into groups, retaining a verifiable example
//! rather than trying to enumerate the exponentially many simple cycles.

use std::collections::{BTreeMap, VecDeque};

use super::{Cycle, Edge, File};

pub(super) fn find(files: &[File], edges: &[BTreeMap<usize, Edge>]) -> Vec<Cycle> {
    let graph: Vec<Vec<_>> = edges
        .iter()
        .map(|out| out.keys().copied().collect())
        .collect();
    let (groups, membership) = components(&graph);
    let mut previous = vec![None; files.len()];
    let mut cycles = Vec::new();
    for members in groups.iter().filter(|members| members.len() > 1) {
        let path = closed_path(&graph, &membership, &mut previous, members[0]);
        cycles.push(Cycle {
            files: members.iter().map(|&i| files[i].path.clone()).collect(),
            example: path
                .windows(2)
                .map(|pair| edges[pair[0]][&pair[1]].clone())
                .collect(),
        });
    }
    cycles.sort_by(|a, b| {
        b.files
            .len()
            .cmp(&a.files.len())
            .then_with(|| a.files.cmp(&b.files))
    });
    cycles
}

/// Kosaraju's two passes use explicit stacks: long chains of generated files
/// must not consume the process stack. Vertices are numbered in path order.
fn components(graph: &[Vec<usize>]) -> (Vec<Vec<usize>>, Vec<usize>) {
    let mut reverse = vec![Vec::new(); graph.len()];
    for (from, targets) in graph.iter().enumerate() {
        for &to in targets {
            reverse[to].push(from);
        }
    }
    let mut seen = vec![false; graph.len()];
    let mut order = Vec::with_capacity(graph.len());
    for start in 0..graph.len() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut stack = vec![(start, graph[start].iter())];
        while let Some((current, remaining)) = stack.last_mut() {
            if let Some(&next) = remaining.next() {
                if !seen[next] {
                    seen[next] = true;
                    stack.push((next, graph[next].iter()));
                }
            } else {
                order.push(*current);
                stack.pop();
            }
        }
    }
    let mut groups = Vec::new();
    let mut membership = vec![usize::MAX; graph.len()];
    for start in order.into_iter().rev() {
        if membership[start] != usize::MAX {
            continue;
        }
        membership[start] = groups.len();
        let mut stack = vec![start];
        let mut members = Vec::new();
        while let Some(current) = stack.pop() {
            members.push(current);
            for &next in &reverse[current] {
                if membership[next] == usize::MAX {
                    membership[next] = groups.len();
                    stack.push(next);
                }
            }
        }
        members.sort_unstable();
        groups.push(members);
    }
    (groups, membership)
}

/// Find a shortest return path through the group's first file. Components
/// are disjoint, so all the searches together visit each edge at most once.
fn closed_path(
    graph: &[Vec<usize>],
    membership: &[usize],
    previous: &mut [Option<usize>],
    start: usize,
) -> Vec<usize> {
    let mut queue = VecDeque::from([start]);
    while let Some(current) = queue.pop_front() {
        for &next in &graph[current] {
            if membership[next] != membership[start] {
                continue;
            }
            if next == start {
                let mut path = vec![start, current];
                let mut step = current;
                while let Some(parent) = previous[step] {
                    path.push(parent);
                    step = parent;
                }
                path.reverse();
                return path;
            }
            if previous[next].is_none() {
                previous[next] = Some(current);
                queue.push_back(next);
            }
        }
    }
    unreachable!("every member of a nontrivial strongly connected component is on a cycle")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_are_disjoint_and_the_example_follows_real_edges_in_order() {
        // The lexicographic order of a group is not necessarily a path.
        let graph = [
            vec![2, 3],
            vec![0, 4],
            vec![1],
            vec![0],
            vec![5],
            vec![4],
            vec![3],
        ];
        let (groups, membership) = components(&graph);
        assert_eq!(groups[membership[0]], [0, 1, 2, 3]);
        assert_eq!(groups[membership[4]], [4, 5]);
        assert_eq!(groups[membership[6]], [6]);
        let mut previous = vec![None; graph.len()];
        assert_eq!(
            closed_path(&graph, &membership, &mut previous, 0),
            [0, 3, 0]
        );
        assert_eq!(
            closed_path(&graph, &membership, &mut previous, 4),
            [4, 5, 4]
        );
    }

    #[test]
    fn every_four_file_graph_agrees_with_mutual_reachability() {
        // Check all 2^12 directed graphs without self edges against an
        // independent all-pairs shortest-path calculation.
        let pairs: Vec<_> = (0..4)
            .flat_map(|a| (0..4).filter(move |&b| b != a).map(move |b| (a, b)))
            .collect();
        for mask in 0..1 << pairs.len() {
            let mut graph = vec![Vec::new(); 4];
            let mut distance = [[usize::MAX; 4]; 4];
            for (bit, &(a, b)) in pairs.iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    graph[a].push(b);
                    distance[a][b] = 1;
                }
            }
            for via in 0..4 {
                for a in 0..4 {
                    for b in 0..4 {
                        distance[a][b] =
                            distance[a][b].min(distance[a][via].saturating_add(distance[via][b]));
                    }
                }
            }
            let (groups, membership) = components(&graph);
            for &(a, b) in &pairs {
                assert_eq!(
                    membership[a] == membership[b],
                    distance[a][b] < usize::MAX && distance[b][a] < usize::MAX,
                    "graph {mask}, {a} and {b}"
                );
            }
            let mut previous = [None; 4];
            for group in groups.iter().filter(|group| group.len() > 1) {
                let start = group[0];
                let path = closed_path(&graph, &membership, &mut previous, start);
                assert_eq!(path.first(), path.last());
                assert_eq!(path.len() - 1, distance[start][start]);
                assert!(
                    path.windows(2)
                        .all(|pair| graph[pair[0]].contains(&pair[1]))
                );
            }
        }
    }

    #[test]
    fn a_long_acyclic_chain_does_not_recurse() {
        let mut graph: Vec<_> = (1..20_000).map(|id| vec![id]).collect();
        graph.push(Vec::new());
        assert_eq!(components(&graph).0.len(), graph.len());
    }
}
