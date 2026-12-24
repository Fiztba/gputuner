//! The service's registration for Safe Mode in memory
//! ([`HandRegistration`]): it answers what the test says and records what
//! was asked. No registry key is read or written.

use std::sync::{Arc, Mutex, PoisonError};

use crate::safe_mode::Registration;

/// What was asked of a [`HandRegistration`], oldest first.
#[derive(Clone, Default)]
pub struct Asked(Arc<Mutex<Vec<&'static str>>>);

impl Asked {
    fn note(&self, what: &'static str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(what);
    }

    pub fn all(&self) -> Vec<&'static str> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// A registration that is, or is not, there, and can, or cannot, be made.
pub struct HandRegistration {
    pub registered: Result<bool, String>,
    pub register: Result<(), String>,
    pub asked: Asked,
}

impl Registration for HandRegistration {
    fn registered(&self) -> Result<bool, String> {
        self.asked.note("registered");
        self.registered.clone()
    }

    fn register(&self) -> Result<(), String> {
        self.asked.note("register");
        self.register.clone()
    }
}
