use std::{cell::Cell, future::Future, pin::Pin};

use futures_util::FutureExt as _;
use hull_runtime::{RouteId, RouteModelDiscovery};

use super::{DiscoveryStatus, discovery_status, list_routes_until};

type Listing = Pin<Box<dyn Future<Output = Result<RouteModelDiscovery, String>>>>;
type Budget = Pin<Box<dyn Future<Output = ()>>>;

fn route(id: &str) -> RouteId {
    RouteId::from(id)
}

fn models(list: &[&str]) -> Listing {
    let model_ids: Vec<String> = list.iter().map(|model| (*model).to_owned()).collect();
    Box::pin(async move { Ok(RouteModelDiscovery::Complete { model_ids }) })
}

fn incomplete_models(list: &[&str]) -> Listing {
    let model_ids: Vec<String> = list.iter().map(|model| (*model).to_owned()).collect();
    Box::pin(async move { Ok(RouteModelDiscovery::Incomplete { model_ids }) })
}

fn failed_models() -> Listing {
    Box::pin(async {
        Ok(RouteModelDiscovery::Failed {
            reason: "provider details must not reach the UI".to_owned(),
        })
    })
}

fn never() -> Listing {
    Box::pin(futures_util::future::pending())
}

fn budget_never() -> Budget {
    Box::pin(futures_util::future::pending())
}

fn budget_ready() -> Budget {
    Box::pin(futures_util::future::ready(()))
}

/// Runs the listing to completion with every future already decided, so no waiting is needed.
fn run(
    routes: &[RouteId],
    list: impl FnMut(RouteId) -> Listing,
    budget: impl FnMut() -> Budget,
    cancelled: bool,
) -> (Vec<(RouteId, String)>, Result<DiscoveryStatus, ()>) {
    list_routes_until(routes, list, budget, move || cancelled)
        .now_or_never()
        .expect("every route and budget is decided synchronously in these tests")
}

#[test]
fn completed_and_failed_routes_keep_successes_and_hide_failure_details() {
    let routes = [route("a"), route("b")];
    let (found, status) = run(
        &routes,
        |id| {
            if id.as_str() == "a" {
                models(&["m1", "m2"])
            } else {
                failed_models()
            }
        },
        budget_never,
        false,
    );
    assert_eq!(
        found,
        vec![(route("a"), "m1".to_owned()), (route("a"), "m2".to_owned())]
    );
    assert_eq!(status, Ok(DiscoveryStatus::Failed));
    assert_eq!(
        discovery_status(status),
        Some(super::super::MODEL_DISCOVERY_FAILED)
    );
}

#[test]
fn incomplete_route_keeps_returned_models_and_reports_missing_models() {
    let routes = [route("a")];
    let (found, status) = run(&routes, |_| incomplete_models(&["m1"]), budget_never, false);
    assert_eq!(found, vec![(route("a"), "m1".to_owned())]);
    assert_eq!(status, Ok(DiscoveryStatus::Incomplete));
    assert_eq!(
        discovery_status(status),
        Some(super::super::MODEL_DISCOVERY_INCOMPLETE)
    );
}

#[test]
fn runtime_errors_report_only_the_fixed_failure_status() {
    let routes = [route("a")];
    let (found, status) = run(
        &routes,
        |_| Box::pin(async { Err("private runtime details".to_owned()) }),
        budget_never,
        false,
    );
    assert!(found.is_empty());
    assert_eq!(status, Ok(DiscoveryStatus::Failed));
    assert_eq!(
        discovery_status(status),
        Some(super::super::MODEL_DISCOVERY_FAILED)
    );
}

#[test]
fn a_timeout_keeps_the_routes_that_finished_before_it() {
    let routes = [route("a"), route("b")];
    // The first route's wait is undecided and the second route's budget has already run out.
    let calls = Cell::new(0);
    let (found, status) = run(
        &routes,
        |id| {
            if id.as_str() == "a" {
                models(&["m1"])
            } else {
                never()
            }
        },
        || {
            let call = calls.get();
            calls.set(call + 1);
            if call == 0 {
                budget_never()
            } else {
                budget_ready()
            }
        },
        false,
    );
    assert_eq!(found, vec![(route("a"), "m1".to_owned())]);
    assert_eq!(status, Err(()));
}

#[test]
fn a_cancelled_listing_starts_no_route() {
    let routes = [route("a")];
    let (found, status) = run(&routes, |_| models(&["m1"]), budget_never, true);
    assert!(found.is_empty());
    assert_eq!(status, Ok(DiscoveryStatus::Complete));
}
