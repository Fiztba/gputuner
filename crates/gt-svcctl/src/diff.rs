//! Comparing a registration with what install writes. Pure: nothing here
//! asks Windows anything.

use crate::model::{
    is_local_system, quote_program_path, Desired, FailureAction, FailureActions, Registration,
    StartType, ERROR_CONTROL_NORMAL, LOCAL_SYSTEM_ACCOUNT, TYPE_OWN_PROCESS,
};

impl Registration {
    /// One plain sentence for every field of this registration that is not
    /// what install writes for `desired` (see [`Desired::registration`]):
    /// the program path (it must be exactly the quoted path, no arguments),
    /// the account, the service type, the start type, a delayed start, the
    /// error control, dependencies, the load-order group, triggers, the
    /// display name, the description, and a failure command or reboot
    /// message. A setting Windows would not report is listed too, because
    /// it could not be confirmed. An empty list means the registration is
    /// as install writes it.
    ///
    /// The failure actions themselves (which steps, the reset period,
    /// whether they apply to an error stop) are compared separately by
    /// [`FailureActions::differences`], because install sets them last.
    pub fn differences(&self, desired: &Desired) -> Vec<String> {
        let mut out = Vec::new();

        let wanted_path = quote_program_path(&desired.program);
        if self.binary_path != wanted_path {
            out.push(format!(
                "The program path is {}; install writes {}.",
                self.binary_path, wanted_path
            ));
        }

        if !is_local_system(&self.account) {
            let account = if self.account.is_empty() { "no account" } else { &self.account };
            out.push(format!(
                "The service runs as {account}; install writes {LOCAL_SYSTEM_ACCOUNT}."
            ));
        }

        if !self.own_process {
            out.push(format!(
                "The service does not run in a process of its own (type {:#x}); install \
                 writes an own-process service.",
                self.service_type
            ));
        } else if self.service_type != TYPE_OWN_PROCESS {
            out.push(format!(
                "The service type is {:#x}; install writes {TYPE_OWN_PROCESS:#x} (own \
                 process, not interactive).",
                self.service_type
            ));
        }

        if self.start_type != StartType::Automatic {
            out.push(format!(
                "The start type is {}; install writes automatic.",
                self.start_type
            ));
        }

        match self.delayed_start {
            Some(false) => {}
            Some(true) => out.push(
                "The automatic start is delayed; install writes a start that is not delayed."
                    .to_string(),
            ),
            None => out.push("Whether the automatic start is delayed could not be read.".into()),
        }

        if self.error_control != ERROR_CONTROL_NORMAL {
            out.push(format!(
                "The error control is {}; install writes {ERROR_CONTROL_NORMAL} (normal).",
                self.error_control
            ));
        }

        if !self.dependencies.is_empty() {
            out.push(format!(
                "The service depends on {}; install writes no dependencies.",
                self.dependencies.join(", ")
            ));
        }

        if !self.load_order_group.is_empty() {
            out.push(format!(
                "The load-order group is {}; install writes none.",
                self.load_order_group
            ));
        }

        match self.trigger_count {
            Some(0) => {}
            Some(1) => out.push("The service has 1 trigger; install writes none.".to_string()),
            Some(count) => {
                out.push(format!("The service has {count} triggers; install writes none."));
            }
            None => out.push("The service's triggers could not be read.".to_string()),
        }

        if self.display_name != desired.display_name {
            out.push(format!(
                "The display name is \"{}\"; install writes \"{}\".",
                self.display_name, desired.display_name
            ));
        }

        let description = self.description.as_deref().unwrap_or("");
        if description != desired.description {
            out.push(if description.is_empty() {
                "The service has no description; install writes one.".to_string()
            } else {
                format!("The description is \"{description}\"; install writes another.")
            });
        }

        match &self.failure_actions {
            Some(actions) => {
                if let Some(command) = &actions.command {
                    out.push(format!(
                        "A failure command is set ({command}); install deletes it."
                    ));
                }
                if let Some(message) = &actions.reboot_message {
                    out.push(format!(
                        "A reboot message is set ({message}); install deletes it."
                    ));
                }
            }
            None => out.push("The failure actions could not be read.".to_string()),
        }

        out
    }
}

impl FailureActions {
    /// One plain sentence for each way these failure actions differ from
    /// `wanted`: the steps, the reset period (compared only when either side
    /// has steps; without steps it means nothing) and whether they apply
    /// when the service stops itself with an error (compared only when
    /// `wanted` says which). A stored command or reboot message is not
    /// reported here; [`Registration::differences`] does that.
    pub fn differences(&self, wanted: &FailureActions) -> Vec<String> {
        let mut out = Vec::new();

        if self.actions != wanted.actions {
            out.push(format!(
                "The failure actions are: {}; install writes: {}.",
                describe(&self.actions),
                describe(&wanted.actions)
            ));
        }

        let any_steps = !self.actions.is_empty() || !wanted.actions.is_empty();
        if any_steps && self.reset_period_s != wanted.reset_period_s {
            out.push(format!(
                "The failure count starts again after {} s without a failure; install writes \
                 {} s.",
                self.reset_period_s, wanted.reset_period_s
            ));
        }

        if let Some(wanted_flag) = wanted.on_error_stop {
            match self.on_error_stop {
                Some(flag) if flag == wanted_flag => {}
                Some(true) => out.push(
                    "The failure actions also apply when the service stops itself with an \
                     error; install writes that they do not."
                        .to_string(),
                ),
                Some(false) => out.push(
                    "The failure actions do not apply when the service stops itself with an \
                     error; install writes that they do."
                        .to_string(),
                ),
                None => out.push(
                    "Whether the failure actions apply when the service stops itself with an \
                     error could not be read."
                        .to_string(),
                ),
            }
        }

        out
    }
}

/// The steps in words: "restart after 5 s, then restart after 30 s", or
/// "none".
fn describe(actions: &[FailureAction]) -> String {
    if actions.is_empty() {
        return "none".to_string();
    }
    let steps: Vec<String> = actions.iter().map(ToString::to_string).collect();
    steps.join(", then ")
}

#[cfg(test)]
mod tests;
