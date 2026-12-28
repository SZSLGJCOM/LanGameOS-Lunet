use super::{dispatch_release_pointer, native_input_route, NativeInputRoute, GUEST_HANDLE_BASE};

#[test]
fn guest_release_pointer_does_not_call_stream() {
    assert_eq!(
        native_input_route(GUEST_HANDLE_BASE as i64),
        NativeInputRoute::Guest
    );
    let mut stream = 0u32;
    dispatch_release_pointer(
        GUEST_HANDLE_BASE as i64,
        || Ok::<(), String>(()),
        || {
            stream += 1;
            Ok(())
        },
    )
    .expect("guest release");
    assert_eq!(stream, 0);
}

#[test]
fn stream_release_pointer_keeps_stream_path() {
    assert_eq!(native_input_route(1), NativeInputRoute::Stream);
    assert_eq!(native_input_route(0), NativeInputRoute::None);
    let mut stream = 0u32;
    dispatch_release_pointer(1, || Ok::<(), String>(()), || {
        stream += 1;
        Ok(())
    })
    .expect("stream ok");
    assert_eq!(stream, 1);
    let error = dispatch_release_pointer(1, || Ok::<(), String>(()), || {
        Err("Lunet input generation is closed".to_owned())
    })
    .expect_err("stream closed");
    assert_eq!(error, "Lunet input generation is closed");
    dispatch_release_pointer(0, || Ok::<(), String>(()), || {
        stream += 1;
        Ok(())
    })
    .expect("zero handle");
    assert_eq!(stream, 1);
}
