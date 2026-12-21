//! Outbound dependency and loop prevention.
//!
//! An outbound may depend on another outbound for its underlying transport
//! (for example a Mesh exit node reached through a local proxy). Cycles and
//! unbounded chains are rejected before any route or tunnel is activated.
//! Resolution never silently truncates a chain.

use std::collections::{BTreeMap, BTreeSet};

use meshvia_types::{ErrorCode, MeshError};

use crate::outbound::OutboundId;

pub const DEFAULT_MAX_HOPS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyError {
    SelfReference(OutboundId),
    Cycle(Vec<OutboundId>),
    TooManyHops {
        path: Vec<OutboundId>,
        max_hops: usize,
    },
}

impl std::fmt::Display for DependencyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SelfReference(id) => write!(formatter, "outbound {id} depends on itself"),
            Self::Cycle(path) => {
                let path: Vec<String> = path.iter().map(ToString::to_string).collect();
                write!(
                    formatter,
                    "outbound dependency cycle: {}",
                    path.join(" -> ")
                )
            }
            Self::TooManyHops { path, max_hops } => {
                let path: Vec<String> = path.iter().map(ToString::to_string).collect();
                write!(
                    formatter,
                    "outbound dependency chain exceeds {max_hops} hops: {}",
                    path.join(" -> ")
                )
            }
        }
    }
}

impl DependencyError {
    pub fn to_mesh_error(&self) -> MeshError {
        MeshError::with_context(ErrorCode::InvalidConfiguration, self.to_string())
    }
}

#[derive(Debug, Clone, Default)]
pub struct OutboundDependencyGraph {
    edges: BTreeMap<OutboundId, BTreeSet<OutboundId>>,
}

impl OutboundDependencyGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_node(&mut self, id: OutboundId) {
        self.edges.entry(id).or_default();
    }

    /// Record that traffic on `from` is carried via `to`.
    pub fn add_dependency(
        &mut self,
        from: OutboundId,
        to: OutboundId,
    ) -> Result<(), DependencyError> {
        if from == to {
            return Err(DependencyError::SelfReference(from));
        }
        self.edges
            .entry(from.clone())
            .or_default()
            .insert(to.clone());
        self.edges.entry(to.clone()).or_default();
        if let Err(error) = self.validate(DEFAULT_MAX_HOPS) {
            // Reject exactly the attempted edge instead of leaving an invalid
            // graph behind.
            if let Some(targets) = self.edges.get_mut(&from) {
                targets.remove(&to);
            }
            self.edges.retain(|_, targets| !targets.is_empty());
            return Err(error);
        }
        Ok(())
    }

    pub fn dependencies(&self, id: &OutboundId) -> impl Iterator<Item = &OutboundId> {
        self.edges.get(id).into_iter().flat_map(|set| set.iter())
    }

    pub fn validate(&self, max_hops: usize) -> Result<(), DependencyError> {
        if max_hops == 0 {
            return Err(DependencyError::TooManyHops {
                path: Vec::new(),
                max_hops,
            });
        }
        let mut state: BTreeMap<&OutboundId, u8> = BTreeMap::new();
        let mut stack = Vec::new();
        for node in self.edges.keys() {
            if state.get(node).copied().unwrap_or(0) == 0 {
                if let Some(error) = self.visit(node, &mut state, &mut stack, max_hops) {
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn visit<'a>(
        &'a self,
        node: &'a OutboundId,
        state: &mut BTreeMap<&'a OutboundId, u8>,
        stack: &mut Vec<&'a OutboundId>,
        max_hops: usize,
    ) -> Option<DependencyError> {
        state.insert(node, 1);
        stack.push(node);
        if stack.len() > max_hops + 1 {
            return Some(DependencyError::TooManyHops {
                path: stack.iter().map(|id| (*id).clone()).collect(),
                max_hops,
            });
        }
        if let Some(targets) = self.edges.get(node) {
            for target in targets {
                match state.get(target).copied().unwrap_or(0) {
                    1 => {
                        let start = stack.iter().position(|id| *id == target).unwrap_or(0);
                        let mut path: Vec<OutboundId> =
                            stack[start..].iter().map(|id| (*id).clone()).collect();
                        path.push(target.clone());
                        return Some(DependencyError::Cycle(path));
                    }
                    0 => {
                        if let Some(error) = self.visit(target, state, stack, max_hops) {
                            return Some(error);
                        }
                    }
                    _ => {}
                }
            }
        }
        stack.pop();
        state.insert(node, 2);
        None
    }

    pub fn check_new_edge(
        &self,
        from: &OutboundId,
        to: &OutboundId,
        max_hops: usize,
    ) -> Result<(), DependencyError> {
        if from == to {
            return Err(DependencyError::SelfReference(from.clone()));
        }
        let mut clone = self.clone();
        clone
            .edges
            .entry(from.clone())
            .or_default()
            .insert(to.clone());
        clone.edges.entry(to.clone()).or_default();
        clone.validate(max_hops)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> OutboundId {
        OutboundId::parse(value).unwrap()
    }

    #[test]
    fn self_reference_is_rejected() {
        let mut graph = OutboundDependencyGraph::new();
        assert_eq!(
            graph.add_dependency(id("a"), id("a")).unwrap_err(),
            DependencyError::SelfReference(id("a"))
        );
        assert_eq!(graph.dependencies(&id("a")).count(), 0);
    }

    #[test]
    fn direct_cycle_is_rejected_and_not_left_behind() {
        let mut graph = OutboundDependencyGraph::new();
        graph.add_dependency(id("a"), id("b")).unwrap();
        let error = graph.add_dependency(id("b"), id("a")).unwrap_err();
        assert!(matches!(error, DependencyError::Cycle(_)));
        assert_eq!(graph.dependencies(&id("b")).count(), 0);
    }

    #[test]
    fn acyclic_chain_is_accepted() {
        let mut graph = OutboundDependencyGraph::new();
        graph.add_dependency(id("mesh"), id("local-proxy")).unwrap();
        graph
            .add_dependency(id("local-proxy"), id("physical"))
            .unwrap();
        graph.validate(3).unwrap();
        assert_eq!(graph.dependencies(&id("mesh")).count(), 1);
    }

    #[test]
    fn chain_depth_is_bounded() {
        let mut graph = OutboundDependencyGraph::new();
        graph.add_dependency(id("a"), id("b")).unwrap();
        graph.add_dependency(id("b"), id("c")).unwrap();
        graph.add_dependency(id("c"), id("d")).unwrap();
        let error = graph.add_dependency(id("d"), id("e")).unwrap_err();
        assert!(matches!(error, DependencyError::TooManyHops { .. }));
        assert_eq!(graph.dependencies(&id("d")).count(), 0);
    }

    #[test]
    fn duplicate_edges_do_not_grow_the_graph() {
        let mut graph = OutboundDependencyGraph::new();
        graph.add_dependency(id("a"), id("b")).unwrap();
        graph.add_dependency(id("a"), id("b")).unwrap();
        assert_eq!(graph.dependencies(&id("a")).count(), 1);
    }

    #[test]
    fn check_new_edge_does_not_mutate_the_graph() {
        let mut graph = OutboundDependencyGraph::new();
        graph.add_dependency(id("a"), id("b")).unwrap();
        assert!(graph.check_new_edge(&id("b"), &id("a"), 3).is_err());
        assert_eq!(graph.dependencies(&id("b")).count(), 0);
    }
}
