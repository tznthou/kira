pub mod branch;
pub mod clone;
pub mod clone_registry;
pub mod diff;
pub mod graph;
mod local_files;
pub mod remote;
pub mod stage;
mod worktree;

#[cfg(test)]
mod fidelity_dump;
