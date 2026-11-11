pub(crate) fn shutdown_and_join(host: &mut super::RuntimeHost) {
    if let Some(stop) = host.stop.take() {
        let _ = stop.send(());
    }
    if let Some(driver) = host.driver.take() {
        let _ = driver.join();
    }
}
