use super::*;
use futures_util::{StreamExt, stream};
use gpui::{Modifiers, Render, div};
use hull_core::{
    Actor, AttemptId, ContentBlock, ContentHash, DeliveryGuardState, DeliveryPolicy,
    HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason, Message, MessageId,
    ProjectRelativePath, QueueItemId, Role, RunId, RunState, Scope, SourceRevision,
    ViewAvailability,
};
use hull_runtime::Store;
use hull_runtime::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, RuntimeCommand, SeatMessageDelivery,
    SeatMessageExecution, ShutdownMode, SubmitHeldDeliveryInput,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::{cell::RefCell, rc::Rc};
use tempfile::TempDir;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

struct SeatViewFocusHarness {
    view: Entity<SeatView>,
}

impl Render for SeatViewFocusHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().flex_col().child(self.view.clone())
    }
}

#[path = "tests/control.rs"]
mod control;
#[path = "tests/drafts.rs"]
mod drafts;
#[path = "tests/send.rs"]
mod send;
