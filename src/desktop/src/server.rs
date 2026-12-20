//! The HTTPS API the phone, watch and hotkey use: its routes, the commands run in the background, how it is served, the devices allowed to use them, and the
//! virtual mouse the apps' touchpad moves.

pub mod api;
pub mod auth;
pub mod commands;
pub mod https;
pub mod mouse;
pub mod touchpad;
