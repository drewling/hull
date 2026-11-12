use super::{RuntimeError, SendMessageFailure};

#[test]
fn send_persistence_failure_distinguishes_pre_dispatch_from_unknown_outcome() {
    assert_eq!(
        SendMessageFailure::from_persistence(&RuntimeError::ShuttingDown),
        SendMessageFailure::BeforePersistence
    );
    assert_eq!(
        SendMessageFailure::from_persistence(&RuntimeError::StoreWorkerAdmissionFailed),
        SendMessageFailure::BeforePersistence
    );
    assert_eq!(
        SendMessageFailure::from_persistence(&RuntimeError::StoreWorkerFailed),
        SendMessageFailure::PersistenceUnknown
    );
}
