//! Golden replay: one recorded weekend, served by a mock server, must give the
//! same forecasts, trust labels and scores on every run. Re-record with
//! `wws backtest record-fixture --weekend <date> --symbols ...` and review the
//! snapshot diff (`cargo insta review`) when the method changes on purpose.

use std::time::Duration;

use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};
use wws_ingest::coingecko::CoinGecko;
use wws_ingest::massive::Massive;
use wws_ingest::RetryPolicy;
use wws_jobs::backtest::window_for;
use wws_jobs::engine::Params;
use wws_jobs::fixture::{self, Fixture};

#[tokio::test]
async fn replay_matches_snapshot() {
    let fx: Fixture = serde_json::from_str(include_str!("fixtures/replay.json")).unwrap();

    let cg_server = MockServer::start().await;
    let massive_server = MockServer::start().await;
    for r in &fx.responses {
        let server = if r.source == "coingecko" {
            &cg_server
        } else {
            &massive_server
        };
        let mut m = Mock::given(method("GET")).and(path(r.path.as_str()));
        for (k, v) in &r.params {
            m = m.and(query_param(k.as_str(), v.as_str().unwrap()));
        }
        m.respond_with(ResponseTemplate::new(r.status).set_body_json(&r.body))
            .expect(1)
            .mount(server)
            .await;
    }

    let retry = RetryPolicy {
        max_tries: 1,
        base_backoff: Duration::ZERO,
        max_backoff: Duration::ZERO,
    };
    let cg = CoinGecko::with_options(&cg_server.uri(), "k", Duration::ZERO, retry.clone()).unwrap();
    let massive = Massive::with_options(&massive_server.uri(), "k", Duration::ZERO, retry).unwrap();

    let p = Params::default();
    let w = window_for(fx.weekend, p.cutoff).unwrap();
    let outcomes = fixture::replay(&fx, &w, &p, &cg, &massive).await.unwrap();

    assert!(!outcomes.is_empty());
    insta::assert_json_snapshot!(outcomes);
}
