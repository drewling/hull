#![cfg(test)]

mod cli_acceptance;
mod hooks_cli_acceptance;
mod work_routing_acceptance;

fn eventually(timeout: std::time::Duration, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if ready() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        // External processes cannot notify this test when their Store lock changes.
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}
