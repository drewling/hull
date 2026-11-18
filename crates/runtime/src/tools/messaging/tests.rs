use super::{RuntimeError, SendMessageFailure};

#[test]
fn send_persistence_failure_distinguishes_pre_dispatch_from_unknown_outcome() {
    assert_eq!(
        SendMessageFailure::from_persistence(&RuntimeError::ShuttingDown, false),
        SendMessageFailure::BeforePersistence
    );
    assert_eq!(
        SendMessageFailure::from_persistence(&RuntimeError::StoreWorkerAdmissionFailed, false),
        SendMessageFailure::BeforePersistence
    );
    assert_eq!(
        SendMessageFailure::from_persistence(&RuntimeError::StoreWorkerFailed, false),
        SendMessageFailure::PersistenceUnknown
    );
    let missing = RuntimeError::Store(hull_store::StoreError::SeatNotFound);
    assert_eq!(
        SendMessageFailure::from_persistence(&missing, true),
        SendMessageFailure::BeforePersistence
    );
    assert_eq!(
        SendMessageFailure::from_persistence(&missing, false),
        SendMessageFailure::PersistenceUnknown
    );
    assert_eq!(
        SendMessageFailure::from_persistence(&RuntimeError::StoreWorkerFailed, true),
        SendMessageFailure::PersistenceUnknown
    );
}
