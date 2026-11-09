use super::*;

impl Provider for PromptCaptureProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let requests = self.requests.clone();
        let messages = request.messages().to_vec();
        Box::pin(async move {
            requests.lock().unwrap().push(messages);
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta("command accepted".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for StopContinuationProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        if invocation > 0 {
            self.saw_reason.store(
                request.messages().iter().any(|message| {
                    message.content().iter().any(|block| {
                        matches!(block, ContentBlock::Text { text } if text.contains("Finish the acceptance test."))
                    })
                }),
                Ordering::SeqCst,
            );
        }
        let text = if invocation == 0 {
            "Initial answer"
        } else {
            "Finished after the requested check"
        };
        Box::pin(async move {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta(text.into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for ScriptedProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let calls = self.calls.clone();
        Box::pin(async move {
            if let Some(calls) = calls {
                calls.fetch_add(1, Ordering::SeqCst);
            }
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta("durable ".to_owned())),
                Ok(ProviderEvent::TextDelta("answer".to_owned())),
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 4,
                    output: 2,
                    cache_read: Some(0),
                    cache_write: Some(0),
                    cache_write_details: None,
                })),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}
