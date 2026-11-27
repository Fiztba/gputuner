//! Why the service stopped by itself, as the exit code it reports to the
//! service control manager ("The service at run time" in
//! `docs/ARCHITECTURE.md`). A stop that was asked for always reports 0.

/// The service's own exit codes. The numbers are the contract's table and
/// never change meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceExit {
    /// The engine could not be started.
    EngineNotStarted = 1,
    /// The pipe name is held by another process. Only a console run ends
    /// with it ([`crate::serve::WithoutPipe::Stop`]); the installed service
    /// runs on without its pipe instead.
    PipeNameHeld = 2,
    /// A panic on the thread that runs the service.
    Panic = 3,
    /// Hardware discovery did not finish in time.
    DiscoveryTimedOut = 4,
    /// The sampler stalled.
    SamplerStalled = 5,
    /// A thread could not stop acting as a client.
    StillActingAsClient = 6,
    /// A pipe instance could not be created while running.
    PipeInstanceNotCreated = 7,
}

impl ServiceExit {
    /// Every exit code, in the order of the contract's table.
    pub const ALL: [Self; 7] = [
        Self::EngineNotStarted,
        Self::PipeNameHeld,
        Self::Panic,
        Self::DiscoveryTimedOut,
        Self::SamplerStalled,
        Self::StillActingAsClient,
        Self::PipeInstanceNotCreated,
    ];

    /// The number reported to the service control manager.
    pub fn code(self) -> u32 {
        self as u32
    }

    /// What the code means, in the words of the contract's table, for the
    /// log.
    pub fn name(self) -> &'static str {
        match self {
            Self::EngineNotStarted => "the engine could not be started",
            Self::PipeNameHeld => "the pipe name is held by another process",
            Self::Panic => "panic",
            Self::DiscoveryTimedOut => "hardware discovery did not finish in time",
            Self::SamplerStalled => "the sampler stalled",
            Self::StillActingAsClient => "could not stop acting as a client",
            Self::PipeInstanceNotCreated => "a pipe instance could not be created while running",
        }
    }
}

/// An exit code with its meaning, for the log: `0 (no error)` or
/// `5 (the sampler stalled)`.
pub fn describe(exit: Option<ServiceExit>) -> String {
    match exit {
        None => "0 (no error)".to_string(),
        Some(exit) => format!("{} ({})", exit.code(), exit.name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_codes_are_the_contracts_table() {
        let table = [
            (1, "the engine could not be started"),
            (2, "the pipe name is held by another process"),
            (3, "panic"),
            (4, "hardware discovery did not finish in time"),
            (5, "the sampler stalled"),
            (6, "could not stop acting as a client"),
            (7, "a pipe instance could not be created while running"),
        ];
        assert_eq!(ServiceExit::ALL.len(), table.len());
        for (exit, (code, name)) in ServiceExit::ALL.into_iter().zip(table) {
            assert_eq!(exit.code(), code, "{exit:?}");
            assert_eq!(exit.name(), name, "{exit:?}");
        }
    }

    #[test]
    fn no_code_is_zero_and_none_is_used_twice() {
        let mut seen = std::collections::HashSet::new();
        for exit in ServiceExit::ALL {
            assert_ne!(exit.code(), 0, "0 means a clean stop");
            assert!(seen.insert(exit.code()), "{exit:?}");
            assert!(!exit.name().is_empty());
        }
    }

    #[test]
    fn a_code_is_described_with_its_meaning() {
        assert_eq!(describe(None), "0 (no error)");
        assert_eq!(describe(Some(ServiceExit::SamplerStalled)), "5 (the sampler stalled)");
        assert_eq!(
            describe(Some(ServiceExit::PipeNameHeld)),
            "2 (the pipe name is held by another process)"
        );
    }
}
