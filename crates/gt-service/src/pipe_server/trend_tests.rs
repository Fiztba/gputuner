//! `get_trend` over a real pipe, on a private pipe name per test: the points
//! are made by hand, and no GPU is asked for them.

use std::sync::Arc;

use gt_core::{GpuId, TelemetrySample};
use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::testing::{identity, Fake};
use gt_engine::Trends;
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::json;

use super::wire_tests::Server;
use crate::testing::{engine_with_gpus, standard_user};

/// Somebody who holds `read` and nothing more.
const READER: &str = "S-1-5-21-1-2-3-1004";
/// Far ahead of the clock of the fake GPU's own samples, which so change
/// nothing that is looked at here but the newest stamp.
const START: u64 = 9_000_000_000_000;

#[test]
fn a_client_that_may_only_read_gets_the_points_and_then_the_new_ones() {
    let gpu = GpuId::new("g0");
    let trends = Arc::new(Trends::default());
    // Twenty-five seconds with a reading and a few without, so that nothing
    // is left open for the engine's own samples, which hold none, to close.
    for second in 0..=30 {
        let sample = TelemetrySample {
            power_mw: (second < 25).then_some(100_000),
            ..TelemetrySample::empty(START + second * 1_000)
        };
        trends.saw(&gpu, &sample);
    }

    let mut engine = engine_with_gpus(vec![DiscoveredGpu {
        identity: identity("g0", 0x10de, "1.0"),
        backend: Guarded::new(Box::new(Fake::default())),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }]);
    engine.use_trends(Arc::clone(&trends));
    let server = Server::start("trend", Some(engine), standard_user(READER));
    let mut client = server.connect();
    let long = client.ok::<m::GetTrend>(json!({ "gpu": "g0", "span": "long" }));
    assert_eq!(long.step_ms, 10_000);
    assert_eq!(long.from_ms, [START, START + 10_000, START + 20_000]);
    let since = START + 20_000;
    let recent =
        client.ok::<m::GetTrend>(json!({ "gpu": "g0", "span": "recent", "since_ms": since }));
    assert_eq!(recent.from_ms, [21, 22, 23, 24].map(|second| START + second * 1_000));
    assert_eq!(recent.power_mw.avg, [Some(100_000); 4]);
    assert!(recent.held_by.is_empty() && recent.used == [0; 4]);

    let error = client.refused("get_trend", json!({ "gpu": "g9", "span": "long" }));
    assert_eq!(error.code, ErrorCode::NotFound);
    let error = client.refused("get_trend", json!({ "gpu": "g0", "span": "week" }));
    assert_eq!(error.code, ErrorCode::InvalidParams);
}
