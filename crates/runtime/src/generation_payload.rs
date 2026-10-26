use hull_core::AttemptId;
use hull_providers::RouteId;

pub(crate) fn route_plan_hash(routes: &[(AttemptId, RouteId)]) -> Vec<(String, String)> {
    routes
        .iter()
        .map(|(attempt, route)| (attempt.to_string(), route.as_str().to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_plan_hash_preserves_attempt_order_and_route_values() {
        let first_attempt = AttemptId::new();
        let second_attempt = AttemptId::new();
        let first_route = RouteId::from("first-route");
        let second_route = RouteId::from("second-route");
        let routes = vec![
            (first_attempt, first_route.clone()),
            (second_attempt, second_route.clone()),
        ];

        assert_eq!(
            route_plan_hash(&routes),
            vec![
                (first_attempt.to_string(), first_route.as_str().to_owned()),
                (second_attempt.to_string(), second_route.as_str().to_owned()),
            ]
        );
    }
}
