//! Reference graph between object schemas, used to find fields that must be
//! boxed because they point back into their own strongly connected component.

use std::collections::{BTreeMap, BTreeSet};

/// Directed graph: schema name → the object schemas it references.
pub type Graph<'a> = BTreeMap<&'a str, BTreeSet<&'a str>>;

/// Strongly connected component id for every node (Tarjan, iterative).
pub fn components<'a>(graph: &Graph<'a>) -> BTreeMap<&'a str, usize> {
    let mut state = Tarjan::default();
    for &node in graph.keys() {
        if !state.index.contains_key(node) {
            state.visit(graph, node);
        }
    }
    state.component
}

#[derive(Default)]
struct Tarjan<'a> {
    next: usize,
    index: BTreeMap<&'a str, usize>,
    low: BTreeMap<&'a str, usize>,
    stack: Vec<&'a str>,
    on_stack: BTreeSet<&'a str>,
    component: BTreeMap<&'a str, usize>,
    components: usize,
}

impl<'a> Tarjan<'a> {
    /// Visit `root` with an explicit stack of (node, remaining successors).
    fn visit(&mut self, graph: &Graph<'a>, root: &'a str) {
        let mut work: Vec<(&'a str, Vec<&'a str>)> = Vec::new();
        self.open(graph, root, &mut work);
        while let Some((node, pending)) = work.last_mut() {
            let node = *node;
            if let Some(next) = pending.pop() {
                if !self.index.contains_key(next) {
                    self.open(graph, next, &mut work);
                } else if self.on_stack.contains(next) {
                    self.lower(node, self.index[next]);
                }
                continue;
            }
            work.pop();
            if let Some((parent, _)) = work.last() {
                let low = self.low[node];
                self.lower(parent, low);
            }
            if self.low[node] == self.index[node] {
                self.close(node);
            }
        }
    }

    fn open(&mut self, graph: &Graph<'a>, node: &'a str, work: &mut Vec<(&'a str, Vec<&'a str>)>) {
        self.index.insert(node, self.next);
        self.low.insert(node, self.next);
        self.next += 1;
        self.stack.push(node);
        self.on_stack.insert(node);
        let succ = graph
            .get(node)
            .map(|s| s.iter().rev().copied().collect())
            .unwrap_or_default();
        work.push((node, succ));
    }

    fn lower(&mut self, node: &'a str, value: usize) {
        if let Some(low) = self.low.get_mut(node) {
            *low = (*low).min(value);
        }
    }

    /// Pop the finished component rooted at `root` off the stack.
    fn close(&mut self, root: &'a str) {
        while let Some(member) = self.stack.pop() {
            self.on_stack.remove(member);
            self.component.insert(member, self.components);
            if member == root {
                break;
            }
        }
        self.components += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::{Graph, components};

    fn graph<'a>(edges: &[(&'a str, &'a str)], nodes: &[&'a str]) -> Graph<'a> {
        let mut g = Graph::new();
        for n in nodes {
            g.entry(*n).or_default();
        }
        for (a, b) in edges {
            g.entry(*a).or_default().insert(*b);
        }
        g
    }

    #[test]
    fn finds_cycles_and_singletons() {
        let g = graph(
            &[("A", "B"), ("B", "C"), ("C", "A"), ("C", "D"), ("E", "E")],
            &["A", "B", "C", "D", "E"],
        );
        let c = components(&g);
        assert_eq!(c["A"], c["B"]);
        assert_eq!(c["B"], c["C"]);
        assert_ne!(c["A"], c["D"]);
        assert_ne!(c["D"], c["E"]);
        assert_eq!(c.len(), 5);
    }
}
