//! What playing music has to decide: how loud, in what format, from where, and what comes next when a song won't play.
//! The engine's `sound` does the playing.

pub mod fade;
pub mod loudness;
pub mod next;
pub mod outputs;
pub mod quality;
pub mod source;

#[cfg(test)]
mod tests;
