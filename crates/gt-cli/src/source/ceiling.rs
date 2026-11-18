//! The power-ceiling override in direct mode. The in-process engine has no
//! data folder it writes: a firmware image handed to it is held in memory
//! for this command and nothing is stored. Neither call writes to hardware,
//! the driver or the registry.

use gt_core::GpuId;
use gt_engine::CeilingError;
use serde_json::{json, Value};

use super::{CliError, Direct};

/// A refusal of the engine's as the user is told it.
fn refused(error: &CeilingError) -> CliError {
    match error {
        CeilingError::UnknownGpu(_) => CliError::Data(error.to_string()),
        other => CliError::Image(format!("the firmware image was not taken: {other}")),
    }
}

impl Direct {
    /// The override's state on `gpu`, from a fresh read, as `get_override`
    /// answers: `{"state": ...}`.
    pub(super) fn override_state(&self, gpu: &GpuId) -> Result<Value, CliError> {
        let state = self.engine.override_state(gpu).map_err(|e| CliError::Data(e.to_string()))?;
        Ok(json!({ "state": state }))
    }

    /// Hands `image` to the engine for the GPU `gpu`, which builds the map
    /// from it and holds it in memory only, and returns the state.
    pub(super) fn take_image(&self, gpu: &str, image: &[u8]) -> Result<Value, CliError> {
        let state =
            self.engine.put_firmware_image(&GpuId::new(gpu), image).map_err(|e| refused(&e))?;
        Ok(json!(state))
    }
}
