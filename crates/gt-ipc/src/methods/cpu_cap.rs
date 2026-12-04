//! The methods and the event of the cap on the processor's frequency.

use gt_core::cpu_cap::{CpuCapState, CpuLimit};
use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

/// Name of the event sent to subscribed clients at every change of the cap.
pub const CPU_CAP_EVENT: &str = "cpu_cap";

method_spec!(/** `get_cpu_cap`. */ GetCpuCap, "get_cpu_cap", GetCpuCapParams, GetCpuCapResult);
method_spec!(/** `set_cpu_cap`. */ SetCpuCap, "set_cpu_cap", SetCpuCapParams, SetCpuCapResult);
method_spec!(
    /** `clear_cpu_cap`. */
    ClearCpuCap,
    "clear_cpu_cap",
    ClearCpuCapParams,
    ClearCpuCapResult
);

/// Parameters of `get_cpu_cap` (none). Open to every client.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetCpuCapParams {}

/// Result of `get_cpu_cap`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetCpuCapResult {
    /// The cap as the service sees it now.
    pub state: CpuCapState,
}

/// Parameters of `set_cpu_cap`. Needs the `tune` level. Exactly one of the
/// two is given: both, or neither, is `invalid_params`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetCpuCapParams {
    /// The limit on mains, in megahertz, for every group of cores (the form
    /// an older client sends).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mhz: Option<u32>,
    /// A limit for each class named (`mhz` `null`: no limit for that
    /// class); a class not named is left as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<Vec<CpuLimit>>,
}

/// What a `set_cpu_cap` asks for, once its parameters are checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CpuCapAsk {
    /// One limit for every group.
    Every(u32),
    /// A limit, or none, for each class named.
    Limits(Vec<CpuLimit>),
}

impl SetCpuCapParams {
    /// What the request asks for; `Err` with the sentence of an
    /// `invalid_params` when it gives both forms, neither, an empty list or
    /// a class twice.
    pub fn ask(&self) -> Result<CpuCapAsk, String> {
        match (&self.mhz, &self.limits) {
            (Some(mhz), None) => Ok(CpuCapAsk::Every(*mhz)),
            (None, Some(limits)) => {
                if limits.is_empty() {
                    return Err("'limits' names no class".to_owned());
                }
                for (at, limit) in limits.iter().enumerate() {
                    if limits[..at].iter().any(|earlier| earlier.class == limit.class) {
                        return Err(format!("'limits' names class {} twice", limit.class));
                    }
                }
                Ok(CpuCapAsk::Limits(limits.clone()))
            }
            (Some(_), Some(_)) => Err("give 'mhz' or 'limits', not both".to_owned()),
            (None, None) => Err("give 'mhz' or 'limits'".to_owned()),
        }
    }
}

/// Result of `set_cpu_cap`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetCpuCapResult {
    /// The state, as `get_cpu_cap` gives it.
    pub state: CpuCapState,
}

/// Parameters of `clear_cpu_cap` (none). Needs the `tune` level.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearCpuCapParams {}

/// Result of `clear_cpu_cap`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearCpuCapResult {
    /// The state, as `get_cpu_cap` gives it.
    pub state: CpuCapState,
}

/// `data` of the [`CPU_CAP_EVENT`] event: the cap's new state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuCapEvent {
    /// The state, as `get_cpu_cap` gives it.
    pub state: CpuCapState,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(json: &str) -> SetCpuCapParams {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_request_gives_one_form_or_the_other() {
        assert_eq!(params(r#"{"mhz":3000}"#).ask(), Ok(CpuCapAsk::Every(3_000)));
        let limits = params(r#"{"limits":[{"class":1,"mhz":4500},{"class":0,"mhz":null}]}"#).ask();
        assert_eq!(
            limits,
            Ok(CpuCapAsk::Limits(vec![CpuLimit { class: 1, mhz: Some(4_500) }, CpuLimit { class: 0, mhz: None }]))
        );
        assert!(params(r#"{"mhz":3000,"limits":[{"class":1,"mhz":4500}]}"#).ask().is_err());
        assert!(params("{}").ask().is_err());
        assert!(params(r#"{"limits":[]}"#).ask().is_err());
        assert!(params(r#"{"limits":[{"class":1,"mhz":4500},{"class":1,"mhz":null}]}"#).ask().is_err());
        // An older client's single number is sent as it always was.
        let older = SetCpuCapParams { mhz: Some(3_000), limits: None };
        assert_eq!(serde_json::to_string(&older).unwrap(), r#"{"mhz":3000}"#);
    }
}
