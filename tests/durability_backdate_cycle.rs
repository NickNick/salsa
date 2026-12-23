#![cfg(feature = "inventory")]

//! Durability drops in inputs read by queries that form cycles.

use salsa::{Database, Durability, Setter};

#[salsa::input]
struct Node {
    /// The nodes it leads to, as bits.
    #[returns(copy)]
    to: u32,
}

#[salsa::input]
struct Graph {
    #[returns(ref)]
    nodes: Vec<Node>,
}

/// Every node reachable from `i`, as bits: the least fixpoint, whatever order it is computed in.
#[salsa::tracked(returns(copy), cycle_initial = |_, _, _, _, _| 0)]
fn reached(db: &dyn Database, graph: Graph, i: usize) -> u32 {
    let to = half(db, graph, i);
    (0..graph.nodes(db).len())
        .filter(|j| to & (1 << j) != 0)
        .fold(1 << i, |all, j| all | reached(db, graph, j))
}

/// Leaves out the top bit, so some writes change no answer.
#[salsa::tracked(returns(copy))]
fn half(db: &dyn Database, graph: Graph, i: usize) -> u32 {
    graph.nodes(db)[i].to(db) & 0xFF
}

#[salsa::tracked(returns(copy))]
fn count(db: &dyn Database, graph: Graph, i: usize) -> u32 {
    reached(db, graph, i).count_ones() + reached(db, graph, (i + 3) % 8)
}

#[test]
fn random_writes_to_cyclic_queries_answer_as_a_fresh_database() {
    let levels = [Durability::LOW, Durability::MEDIUM, Durability::HIGH];
    for seed in 0..1500u64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % below
        };
        let mut db = salsa::DatabaseImpl::new();
        let mut edges = [0u32; 8];
        let nodes: Vec<Node> = (0..8)
            .map(|_| Node::builder(0).to_durability(levels[random(3)]).new(&db))
            .collect();
        let graph = Graph::builder(nodes.clone())
            .nodes_durability(Durability::HIGH)
            .new(&db);
        for step in 0..40 {
            let at = random(8);
            edges[at] = ((1 << random(9)) | (1 << random(9))) as u32;
            let setter = nodes[at].set_to(&mut db);
            if random(2) == 0 {
                setter.with_durability(levels[random(3)]).to(edges[at]);
            } else {
                setter.to(edges[at]);
            }
            let fresh = salsa::DatabaseImpl::new();
            let anew = Graph::new(
                &fresh,
                edges.iter().map(|to| Node::new(&fresh, *to)).collect(),
            );
            for _ in 0..random(4) {
                let i = random(8);
                assert_eq!(
                    count(&db, graph, i),
                    count(&fresh, anew, i),
                    "seed {seed}, step {step}, node {i}"
                );
            }
        }
    }
}
