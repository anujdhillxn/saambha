//! Agents that main Saambha hands tasks to: each a role (its AGENT.md, in the skills repo's agents/)
//! working on a project (its .saambha/project.toml says which of its paths make up which area) in a
//! workspace of its own, a copy of the project that holds only the areas the agent may see.

pub mod definition;
pub mod project;
pub mod workspace;
