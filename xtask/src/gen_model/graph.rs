//! Reference graph between object schemas, used to find fields that must be
//! boxed because they point back into their own strongly connected component.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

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

/// A node being visited, with the successors not yet explored.
struct Frame<'a> {
    node: &'a str,
    pending: Vec<&'a str>,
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
    /// Visit `root` with an explicit stack of frames instead of recursion.
    fn visit(&mut self, graph: &Graph<'a>, root: &'a str) {
        let mut work: Vec<Frame<'a>> = Vec::new();
        self.open(graph, root, &mut work);
        while let Some(frame) = work.last_mut() {
            let node = frame.node;
            if let Some(next) = frame.pending.pop() {
                if !self.index.contains_key(next) {
                    self.open(graph, next, &mut work);
                } else if self.on_stack.contains(next) {
                    self.lower(node, self.index[next]);
                }
                continue;
            }
            work.pop();
            if let Some(parent) = work.last() {
                let low = self.low[node];
                self.lower(parent.node, low);
            }
            if self.low[node] == self.index[node] {
                self.close(node);
            }
        }
    }

    fn open(&mut self, graph: &Graph<'a>, node: &'a str, work: &mut Vec<Frame<'a>>) {
        self.index.insert(node, self.next);
        self.low.insert(node, self.next);
        self.next += 1;
        self.stack.push(node);
        self.on_stack.insert(node);
        // Reversed so that `pop` explores successors in sorted order.
        let pending = graph
            .get(node)
            .map(|successors| successors.iter().rev().copied().collect())
            .unwrap_or_default();
        work.push(Frame { node, pending });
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
    use super::Graph;
    use super::components;

    fn graph<'a>(edges: &[(&'a str, &'a str)], nodes: &[&'a str]) -> Graph<'a> {
        let mut graph = Graph::new();
        for &node in nodes {
            graph.entry(node).or_default();
        }
        for &(from, to) in edges {
            graph.entry(from).or_default().insert(to);
        }
        graph
    }

    #[test]
    fn finds_cycles_and_singletons() {
        let graph = graph(
            &[("A", "B"), ("B", "C"), ("C", "A"), ("C", "D"), ("E", "E")],
            &["A", "B", "C", "D", "E"],
        );
        let c = components(&graph);
        assert_eq!(c["A"], c["B"]);
        assert_eq!(c["B"], c["C"]);
        assert_ne!(c["A"], c["D"]);
        assert_ne!(c["D"], c["E"]);
        assert_eq!(c.len(), 5);
    }
}
