use hull_core::{ArtifactRef, ContentBlock, Message, MessageId, Role, RunId};
use hull_providers::{ProviderError, ProviderId, Route, RouteId};
use hull_runtime::{
    HostProviderRouteSettings, ProviderRegistration, Runtime, RuntimeError, ShutdownMode,
    testing::{ScriptedProvider, Turn, text_turn},
};
use image::{DynamicImage, GenericImageView, ImageFormat};
use std::{io::Cursor, path::Path, sync::Arc};

/// A dark picture with one off-center white block, so a resized copy can be told from a blank one.
fn picture(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
    let image = DynamicImage::ImageRgb8(image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb(if x < width / 4 && y < height / 2 {
            [255; 3]
        } else {
            [20; 3]
        })
    }));
    let mut bytes = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut bytes), format)
        .unwrap();
    bytes
}

/// Opens a Runtime whose `claude` route has Claude's image limits and `other` does not.
async fn runtime(
    data: &Path,
    claude: Vec<Turn>,
    other: Vec<Turn>,
) -> (Runtime, Arc<ScriptedProvider>, Arc<ScriptedProvider>) {
    let claude = Arc::new(ScriptedProvider::new(claude).with_claude_image_limits());
    let other = Arc::new(ScriptedProvider::new(other));
    let names = ["claude", "other"];
    let routes = names.map(|name| {
        let provider = ProviderId::from(name);
        Route::new(
            RouteId::from(name),
            provider,
            "https://example.invalid",
            name,
            None,
        )
    });
    let providers = [("claude", claude.clone()), ("other", other.clone())];
    let providers = providers.map(|(name, adapter)| ProviderRegistration {
        id: ProviderId::from(name),
        name: name.into(),
        adapter,
    });
    let runtime = Runtime::open_with_providers(data, routes.to_vec(), providers.to_vec())
        .await
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("claude")),
            configured_routes: names.map(RouteId::from).to_vec(),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    (runtime, claude, other)
}

async fn send(
    runtime: &Runtime,
    route: &str,
    blocks: Vec<ContentBlock>,
) -> Result<(), RuntimeError> {
    let seat = runtime.hull_seat_id();
    let model = hull_core::SeatModelRoute::new(route).unwrap();
    runtime.request_seat_model_change(None, seat, model).await?;
    let mut input = crate::chat_input(seat, route, RunId::new(), "");
    input.message = Message::new(MessageId::new(), Role::User, blocks);
    runtime
        .send_to_seat_with_cancellation(input, tokio_util::sync::CancellationToken::new())
        .await?
        .wait_for_completion()
        .await
        .map(drop)
}

fn text(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text { text: text.into() }]
}

/// The bytes the provider's latest request carried for each artifact.
fn sent(provider: &ScriptedProvider, artifacts: &[ArtifactRef]) -> Vec<Arc<[u8]>> {
    provider.requests(|requests| {
        let images = &requests.last().unwrap().images;
        artifacts
            .iter()
            .map(|artifact| {
                let image = images.iter().find(|(sent, _)| sent == artifact);
                image.unwrap().1.clone()
            })
            .collect()
    })
}

#[tokio::test]
async fn oversized_images_in_history_fit_claude_and_reach_other_providers_unchanged() {
    let data = tempfile::tempdir().unwrap();
    let (runtime, claude, other) = runtime(
        data.path(),
        vec![
            text_turn("few"),
            vec![Err(ProviderError::MaxTokens {
                max_output_tokens: 32,
            })],
            text_turn("many"),
            text_turn("large"),
        ],
        vec![text_turn("seen"), text_turn("original")],
    )
    .await;
    let originals = [
        (picture(3_200, 400, ImageFormat::Png), "image/png"),
        (picture(400, 3_200, ImageFormat::Jpeg), "image/jpeg"),
        (picture(40, 30, ImageFormat::Png), "image/png"),
    ];
    let mut artifacts = Vec::new();
    for (bytes, media_type) in &originals {
        let stored = runtime.write_image_attachment(bytes.clone(), (*media_type).into());
        artifacts.push(stored.await.unwrap());
    }
    let image = |index: usize| ContentBlock::Image {
        artifact: artifacts[index].clone(),
    };
    let originals = originals.map(|(bytes, _)| Arc::<[u8]>::from(bytes));

    // Twenty images or fewer may be up to 8000 px on a side. The oversized ones come last, so they
    // are the recent images later turns keep.
    let mut blocks: Vec<_> = (0..18).map(|_| image(2)).collect();
    blocks.extend([image(0), image(1)]);
    send(&runtime, "claude", blocks).await.unwrap();
    // Claude gets the same pictures, as WebP where that is smaller.
    for (copy, original) in sent(&claude, &artifacts).iter().zip(&originals) {
        let size = |bytes: &[u8]| image::load_from_memory(bytes).unwrap().dimensions();
        assert_eq!(size(copy), size(original));
        assert!(copy.len() <= original.len());
    }

    // One more image takes the thread past twenty, on a provider without the limit.
    send(&runtime, "other", vec![image(2)]).await.unwrap();
    assert!(sent(&other, &artifacts) == originals);

    // Past twenty in one turn Claude gets copies at most 3000 px on a side. An output stop must
    // not resend the images to the other provider.
    let many = || {
        let mut blocks: Vec<_> = (0..19).map(|_| image(2)).collect();
        blocks.extend([image(0), image(1)]);
        blocks
    };
    let stopped = send(&runtime, "claude", many()).await;
    assert!(matches!(
        stopped,
        Err(RuntimeError::Provider(ProviderError::MaxTokens { .. }))
    ));
    assert_eq!(other.request_count(), 1);
    let resized = sent(&claude, &artifacts);
    for attempt in 0..2 {
        if attempt == 1 {
            send(&runtime, "claude", many()).await.unwrap();
        }
        let copies = sent(&claude, &artifacts);
        // A later turn sends the same copy instead of resizing the file again.
        assert!(Arc::ptr_eq(&copies[0], &resized[0]) && Arc::ptr_eq(&copies[1], &resized[1]));
        let png = image::load_from_memory_with_format(&copies[0], ImageFormat::WebP).unwrap();
        assert_eq!(png.dimensions(), (3_000, 375));
        assert!(png.get_pixel(300, 100).0[0] > 245);
        assert!(png.get_pixel(2_000, 300).0[0] < 30);
        let jpeg = image::load_from_memory_with_format(&copies[1], ImageFormat::WebP).unwrap();
        assert_eq!(jpeg.dimensions(), (375, 3_000));
        assert!(sent(&other, &artifacts) == originals);
    }
    send(&runtime, "other", text("compare original"))
        .await
        .unwrap();
    assert!(sent(&other, &artifacts) == originals);
    assert_eq!((claude.request_count(), other.request_count()), (3, 2));

    // A full-resolution screenshot over 5 MiB is stored whole, and Claude gets a copy in its limit.
    let mut seed = 1_u32;
    let noise = image::RgbImage::from_fn(2_400, 1_600, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        image::Rgb(seed.to_be_bytes()[..3].try_into().unwrap())
    });
    let mut large = Vec::new();
    noise
        .write_to(&mut Cursor::new(&mut large), ImageFormat::Png)
        .unwrap();
    assert!(large.len() > 7_500_000, "{}", large.len());
    let large = runtime
        .write_image_attachment(large, "image/png".into())
        .await
        .unwrap();
    let block = vec![ContentBlock::Image {
        artifact: large.clone(),
    }];
    send(&runtime, "claude", block).await.unwrap();
    let copy = sent(&claude, &[large]).remove(0);
    assert!(copy.len() <= 7_500_000);
    image::load_from_memory_with_format(&copy, ImageFormat::WebP).unwrap();
    assert_eq!(claude.request_count(), 4);

    // An image Hull cannot prepare stops before the request, and another provider still answers.
    let broken = runtime
        .write_image_attachment(b"\x89PNG\r\n\x1a\nbroken".to_vec(), "image/png".into())
        .await
        .unwrap();
    let broken = vec![ContentBlock::Image { artifact: broken }];
    let error = send(&runtime, "claude", broken).await.unwrap_err();
    let message = error.to_string();
    assert!(message.contains("couldn't prepare an image"), "{message}");
    assert!(message.contains("Choose a model from another provider"));
    assert_eq!((claude.request_count(), other.request_count()), (4, 2));
    send(&runtime, "other", text("go on")).await.unwrap();

    let cited = artifacts.iter().cloned();
    let cited = cited
        .map(|artifact| ContentBlock::Image { artifact })
        .collect();
    let cited = Message::new(MessageId::new(), Role::User, cited);
    let stored = runtime.load_image_attachments(&[cited], &[]).await.unwrap();
    let stored: Vec<_> = stored.into_iter().map(|(_, bytes)| bytes).collect();
    assert!(stored == originals);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
