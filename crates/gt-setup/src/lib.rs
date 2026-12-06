//! GPUTuner's setup program (`GPUTuner-Setup.exe`), its preview and the
//! developer's tool that packs a build into it. The design is "The setup
//! program" in docs/ARCHITECTURE.md.
//!
//! The setup unpacks the build compiled into its own image into a new
//! folder beside the program folder that only administrators can change,
//! runs `gputuner.exe service install` from there, and removes the folder
//! afterwards. It adds nothing of its own to the machine.
//!
//! Everything that can be tested lives here: the payload's format
//! ([`payload`]), SHA-256 ([`sha256`]), the steps ([`steps`], with the
//! folder work in [`unpack`]) and the dialog's words ([`words`]).
//! What touches the machine is behind the traits of [`steps`]; the real
//! implementations are [`real`], [`process`] and [`dialog`]. The dialog's
//! library (`comctl32.dll`) and the decompression library (`cabinet.dll`)
//! are loaded at run time by name ([`loader`], [`codec`]), never named in
//! an import table.

pub mod app;
pub mod codec;
pub mod dialog;
pub mod dialog_state;
pub mod loader;
pub mod pack;
pub mod payload;
pub mod process;
pub mod real;
pub mod sha256;
pub mod steps;
pub mod unpack;
pub mod words;

#[cfg(test)]
mod tests;
